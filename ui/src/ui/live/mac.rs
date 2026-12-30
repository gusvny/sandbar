//! The AppKit side of a live page (macOS). One host view per chat column — a plain `NSView`
//! subclass added under GPUI's own view, framed to the chat's viewport — and inside it a wry
//! `WKWebView` per live block, framed at the block's full height. Why each piece exists:
//!
//! - **Host view.** AppKit clips a view's subviews to its bounds, so a page taller than the
//!   viewport, or one partly scrolled out of it, is cut by the window server at the chat
//!   column's edge: never by a GPUI div, never over the sidebar, the rail or outside the
//!   window. Its frame follows the chat list's bounds every frame (a resize, a rail drag).
//! - **`hitTest:`.** The host answers nil outside the webviews' current frames, so clicks,
//!   hovers, text selection and the wheel over the rest of the chat reach GPUI exactly as
//!   before (the real-event tests are the proof); inside a frame the webview is the hit view.
//!   AppKit hands the point in the *superview's* coordinate system (GPUI's root view, not
//!   flipped, at the window's origin) while the frames are the host's own (flipped, at the chat
//!   viewport's origin): the point is converted before it is compared.
//! - **The keyboard follows the person (`watch`).** A click inside a page makes the webview
//!   the window's first responder (that is how the page's fields take typing), and from then
//!   on every key *and every mouse move* of the window goes to the first responder — GPUI's
//!   view does not take it back on a click, and would see neither the hover nor what is typed
//!   in the composer. So a local event monitor (`NSEvent`) sees each press and mouse move
//!   first: over a page the page keeps the keyboard; a press anywhere else hands it back at
//!   once; the pointer merely leaving the pages hands it back too, unless an editable element
//!   of the page is being typed in (`livehtml::hand_back`; the page says so over IPC). Escape
//!   hands it back from the page (`Ipc::Escape`).
//! - **Wheel bridge.** The page script (`assets/live/bridge.js`, injected by wry) scrolls the
//!   page to its edge and hands the rest of the delta to the chat over wry's IPC
//!   (`Msg::LiveWheel`); the page never bounces at its edge and nothing scrolls twice.
//! - **Hide on sheet, menu and tooltip.** A native view is always above GPUI's content, so
//!   while the reducer says the chat is covered every webview is taken out of the host view
//!   (kept, its page state intact) and put back when it clears — `livehtml::Slots::reconcile`
//!   decides, here it is done: a page hidden for a cover is *added again* on the sync that
//!   shows it; a page that held the keyboard hands it back when it is taken out. A page that
//!   leaves the live window is dropped (its webview and page state go).
//! - **Nothing over another tab.** Under a task, file or knowledge tab the chat is not drawn,
//!   so its sync cannot run; the root view's last canvas runs it instead (`livehtml::Away`):
//!   every page is dropped, and the host view, empty, is hidden until a page is live again.
//!   The reducer owns that state (`live_sync` clears the pages when the chat tab is not
//!   active); this is only applying it every frame, whichever tab is on screen.
//! - **Content and links.** Pages load through wry's `sandbar://` protocol, which
//!   `livehtml::respond` serves from the workspace under the path guard — from the kept pages as
//!   of each frame, so a changed transcript or a changed project workspace is what is served
//!   (`Content`); a page kept through the latter is loaded again under the new root
//!   (`Host::reload_changed`). A link out of the page
//!   goes to the system browser (`Msg::OpenExternal`) instead of the page — only while the
//!   person is at the page (`livehtml::followed`: a press just landed in it, or it holds the
//!   keyboard; the navigation handler hears the page's own iframes and redirects like a
//!   clicked link, and those open nothing). A file inside the workspace stays, served by the
//!   guard; everything else is refused (`livehtml::Navigation::Refuse`).
//!
//! Geometry: the host is flipped (y grows downwards, like GPUI), so a page's frame inside it
//! is `x = block_left - viewport_left`, `origin.y = block_top - viewport_top` (negative is
//! fine: AppKit clips), its size the block's. Scrolling the chat moves the webview; it never
//! reflows the page.

use std::cell::RefCell;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use block2::RcBlock;
use futures::channel::mpsc::UnboundedSender;
use gpui::{Bounds, Pixels};
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObjectProtocol};
use objc2::{ClassType, define_class, msg_send, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSEvent, NSEventMask, NSEventType, NSAutoresizingMaskOptions, NSResponder, NSView, NSWindow};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use raw_window_handle::{AppKitWindowHandle, HandleError, HasWindowHandle, RawWindowHandle, WindowHandle};
use wry::{NewWindowResponse, WebView, WebViewBuilder, WebViewExtMacOS};

use crate::livehtml::{self, Change};
use crate::state::Msg;

define_class!(
    // SAFETY: NSView's superclass requirements are met (it is an NSResponder, MainThreadOnly);
    // the class does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "SandbarLiveHostView"]
    struct HostView;

    impl HostView {
        /// Flipped: y grows downwards from the host's top-left, the way GPUI measures.
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> Bool {
            Bool::YES
        }

        /// Nil outside the pages' frames: the rest of the chat is GPUI's to hit. The pages are
        /// the host's own subviews (a webview taken out for a cover is gone from here, so it is
        /// not hit either); their frames are in the host's coordinates, so the point AppKit
        /// hands over — in the superview's — is converted first.
        #[unsafe(method_id(hitTest:))]
        #[unsafe(method_family = none)]
        fn hit_test(&self, point: NSPoint) -> Option<Retained<NSView>> {
            // SAFETY: the view is alive (it is `self`) and on the main thread (the class is MainThreadOnly).
            let local = unsafe { self.superview() }.map(|above| self.convertPoint_fromView(point, Some(&above)));
            // Inside the host (the chat's viewport) and inside a page's frame: a page scrolled past
            // the viewport's edge is clipped there, and the hit ends with it.
            let over_page = local.is_some_and(|local| page_at(self, local).is_some());
            // The webview (or its content view) under the point, as NSView would find it; never
            // this view itself.
            let found: Option<Retained<NSView>> = if over_page { unsafe { msg_send![super(self), hitTest: point] } } else { None };
            let me: *const NSView = &**self;
            match found {
                Some(view) if !std::ptr::eq(Retained::as_ptr(&view), me) => Some(view),
                _ => None,
            }
        }
    }

    unsafe impl NSObjectProtocol for HostView {}
);

impl HostView {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // The class declares no ivars of its own: the unit is what it initialises with.
        let this = Self::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(this), initWithFrame: NSRect::new(NSPoint::new(0., 0.), NSSize::new(0., 0.))] }
    }
}

/// The page under `local` (a point in the host view's own coordinates): the subview whose
/// frame holds it, and only inside the host's bounds — a page scrolled past the viewport's
/// edge is clipped there, and neither a hit nor the keyboard policy reaches it.
fn page_at(view: &NSView, local: NSPoint) -> Option<Retained<NSView>> {
    let bounds = view.bounds();
    if !(local.x >= 0. && local.y >= 0. && local.x < bounds.size.width && local.y < bounds.size.height) {
        return None;
    }
    let subviews = view.subviews();
    // The last added first, as `hitTest:` goes through them: the one on top.
    (0..subviews.count()).rev().map(|i| subviews.objectAtIndex(i)).find(|page| {
        let f = page.frame();
        local.x >= f.origin.x && local.x < f.origin.x + f.size.width && local.y >= f.origin.y && local.y < f.origin.y + f.size.height
    })
}

/// What the keyboard policy and the link policy can see without the host: the pages whose
/// webviews are in the window (one taken out for a cover is not), by key, and whether each
/// is being typed in. Kept in an `Rc` the event monitor and the pages' handlers hold.
#[derive(Default)]
struct Seen {
    pages: Vec<(Retained<NSView>, String, bool)>,
}

impl Seen {
    /// The page whose webview is `view` or a view inside it: the window's first responder may
    /// be the webview's own content view.
    fn holding(&self, responder: Option<&NSResponder>) -> Option<(String, bool)> {
        let mut view = responder
            .filter(|r| r.isKindOfClass(NSView::class()))
            .and_then(|r| unsafe { Retained::retain(r as *const NSResponder as *mut NSView) });
        while let Some(v) = view {
            if let Some(found) = self.pages.iter().find(|(page, _, _)| std::ptr::eq(Retained::as_ptr(page), Retained::as_ptr(&v))) {
                return Some((found.1.clone(), found.2));
            }
            // SAFETY: `v` is alive (we hold it) and the main thread.
            view = unsafe { v.superview() };
        }
        None
    }

    /// The page at `page` (a subview of the host).
    fn at(&self, page: &NSView) -> Option<(String, bool)> {
        self.pages.iter().find(|(w, _, _)| std::ptr::eq(Retained::as_ptr(w), page as *const NSView)).map(|(_, k, t)| (k.clone(), *t))
    }

    fn set_typing(&mut self, key: &str, typing: bool) {
        if let Some(page) = self.pages.iter_mut().find(|(_, k, _)| k == key) {
            page.2 = typing;
        }
    }
}

/// The last press that landed inside a page, and when: a link the page asks for is followed
/// only while the person is at it (`livehtml::followed`).
#[derive(Default)]
struct Engaged {
    last: RefCell<Option<(String, Instant)>>,
}

impl Engaged {
    fn pressed(&self, key: &str) {
        *self.last.borrow_mut() = Some((key.to_owned(), Instant::now()));
    }

    /// How long ago a press landed inside page `key`, in milliseconds.
    fn since(&self, key: &str) -> Option<f64> {
        self.last.borrow().as_ref().filter(|(k, _)| k == key).map(|(_, at)| at.elapsed().as_secs_f64() * 1000.)
    }
}

/// See every press and mouse move of the window before AppKit dispatches it, and keep the
/// keyboard where the person is (`livehtml::hand_back`): a press that lands in a page is
/// remembered for the link policy; while a page holds the keyboard, a press anywhere else or
/// the pointer leaving the pages hands it back to GPUI's view (unless a page field is being
/// typed in). The monitor token is returned; `NSEvent::removeMonitor` takes it off when the
/// host goes. What it does with an event is `decide`, apart from telling which window's it is.
fn watch(root: &Retained<NSView>, view: &Retained<HostView>, seen: Rc<RefCell<Seen>>, engaged: Rc<Engaged>) -> Option<Retained<objc2::runtime::AnyObject>> {
    let (root, view) = (root.clone(), view.clone());
    let block: RcBlock<dyn Fn(NonNull<NSEvent>) -> *mut NSEvent> = RcBlock::new(move |event: NonNull<NSEvent>| {
        let ptr = event.as_ptr();
        let Some(mtm) = MainThreadMarker::new() else { return ptr };
        // SAFETY: the event is alive for the call (AppKit owns it) and the monitor runs on the main thread.
        let event = unsafe { &*ptr };
        let down = matches!(event.r#type(), NSEventType::LeftMouseDown | NSEventType::RightMouseDown | NSEventType::OtherMouseDown);
        if !down && event.r#type() != NSEventType::MouseMoved {
            return ptr;
        }
        let (Some(window), Some(own)) = (event.window(mtm), root.window()) else { return ptr };
        if !std::ptr::eq(Retained::as_ptr(&window), Retained::as_ptr(&own)) {
            return ptr;
        }
        // The point in the host's own coordinates: an event's location is in the window's base
        // coordinate system (`hitTest:` gets its point in the superview's, which is the same
        // system for GPUI's view: it is the content view).
        let local = view.convertPoint_fromView(event.locationInWindow(), None);
        decide(&root, &view, &seen, &engaged, &window, down, local);
        ptr
    });
    let mask = NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown | NSEventMask::OtherMouseDown | NSEventMask::MouseMoved;
    // SAFETY: main thread; the block lives as long as the monitor (kept by `Host`).
    unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &block) }
}

/// What one press or mouse move of the window at `local` (the host's coordinates) does about
/// the keyboard: a press inside a page is remembered (the link policy follows a link only
/// while the person is at the page); while a page holds the keyboard, the policy says whether
/// it goes back to GPUI's view (`livehtml::hand_back`). Nothing of AppKit's is called while the
/// pages are borrowed (a responder change may come back here through a handler).
fn decide(root: &Retained<NSView>, view: &Retained<HostView>, seen: &Rc<RefCell<Seen>>, engaged: &Rc<Engaged>, window: &NSWindow, down: bool, local: NSPoint) {
    let (over, typing) = {
        let seen = seen.borrow();
        (page_at(view, local).and_then(|page| seen.at(&page)), seen.holding(window.firstResponder().as_deref()).map(|(_, typing)| typing))
    };
    if let Some((key, _)) = &over {
        if down {
            engaged.pressed(key);
        }
    }
    let Some(typing) = typing else { return };
    if livehtml::hand_back(down, over.is_some(), typing) {
        let back: &NSResponder = &**root;
        window.makeFirstResponder(Some(back));
    }
}

/// What the pages may read, as of the last sync. The custom protocol's handler runs on
/// WebKit's thread and lives as long as its webview, so it reads through this lock instead of
/// holding a snapshot that would go stale when the transcript or the project's workspace
/// changes.
#[derive(Clone, Default)]
struct Content(std::sync::Arc<std::sync::RwLock<Arc<livehtml::Pages>>>);

impl Content {
    fn set(&self, pages: Arc<livehtml::Pages>) {
        *self.0.write().unwrap_or_else(|e| e.into_inner()) = pages;
    }

    fn get(&self) -> Arc<livehtml::Pages> {
        self.0.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

struct Viewer {
    webview: WebView,
    target: crate::viewer::Target,
    theme: &'static str,
    shown: bool,
}

const VIEWER_KEY: &str = "viewer";

/// One webview, by page key.
struct Page {
    key: String,
    webview: WebView,
    /// The inline document it was made with (empty for a file page): when the transcript's
    /// copy changes, the page is loaded again.
    doc: String,
    /// The workspace root its document was resolved against, and whose files its relative
    /// assets were read from, when it was last loaded: a page kept through a change of the
    /// project's workspace (the same transcript, another root) is loaded again under the new
    /// one (`reload_changed`), so its document is not the old root's while the scheme — which
    /// reads the kept pages — already serves the new.
    workspace: std::path::PathBuf,
}

/// Why a page's webview could not be made.
#[derive(Debug)]
pub enum OpenError {
    /// The window has no native view to put the host under (never in a running window).
    NoWindow,
    /// WebKit could not make the view.
    WebKit(wry::Error),
}

/// The window's native layer: GPUI's root view (from its `HasWindowHandle`), the host view
/// under it, and the live pages' webviews.
pub struct Host {
    root: Retained<NSView>,
    view: Retained<HostView>,
    pages: Vec<Page>,
    viewer: Option<Viewer>,
    viewer_seen: bool,
    /// What the pages may read, as of the last sync (the custom protocol serves this).
    content: Content,
    /// The pages as the monitor and the handlers see them.
    seen: Rc<RefCell<Seen>>,
    engaged: Rc<Engaged>,
    monitor: Option<Retained<objc2::runtime::AnyObject>>,
}

impl Drop for Host {
    fn drop(&mut self) {
        if let Some(monitor) = &self.monitor {
            // SAFETY: main thread; the token is the one `watch` installed.
            unsafe { NSEvent::removeMonitor(monitor) };
        }
    }
}

/// GPUI's own view of `window`: the NSView its `HasWindowHandle` names (`None` where the
/// platform has none, as the test platform has not).
fn root_view(window: &gpui::Window) -> Option<Retained<NSView>> {
    // GPUI's own `HasWindowHandle for Window` (its inherent `window_handle` is something else).
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else { return None };
    // SAFETY: the view is GPUI's, alive as long as the window.
    unsafe { Retained::retain(appkit.ns_view.as_ptr().cast::<NSView>()) }
}

impl Host {
    /// Reach the window's NSView through GPUI's own window handle and put the host view under
    /// it. `None` when the window has no native view (never in a running window).
    fn attach(window: &gpui::Window, content_pages: Arc<livehtml::Pages>) -> Option<Host> {
        let root = root_view(window)?;
        let mtm = MainThreadMarker::new()?;
        let view = HostView::new(mtm);
        view.setWantsLayer(true);
        root.addSubview(&view);
        let seen = Rc::new(RefCell::new(Seen::default()));
        let engaged = Rc::new(Engaged::default());
        let monitor = watch(&root, &view, seen.clone(), engaged.clone());
        let content = Content::default();
        content.set(content_pages);
        Some(Host { root, view, pages: Vec::new(), viewer: None, viewer_seen: false, content, seen, engaged, monitor })
    }

    /// The host covers the chat's viewport: GPUI window space has its origin at the top-left
    /// of GPUI's view; GPUI's NSView is not flipped (AppKit's origin is the bottom-left), so
    /// the y is turned over against that view's height.
    fn place(&self, viewport: Bounds<Pixels>) {
        let height = self.root.bounds().size.height;
        let y = if self.root.isFlipped() { f64::from(viewport.top()) } else { height - f64::from(viewport.bottom()) };
        let frame = NSRect::new(NSPoint::new(f64::from(viewport.left()), y), NSSize::new(f64::from(viewport.size.width), f64::from(viewport.size.height)));
        self.view.setFrame(frame);
    }

    /// Where a page sits inside the host: the block's box relative to the viewport's top-left
    /// (the column's padding on the left included), the block's full height.
    fn page_frame(frame: Bounds<Pixels>, viewport: Bounds<Pixels>) -> NSRect {
        NSRect::new(
            NSPoint::new(f64::from(frame.left() - viewport.left()), f64::from(frame.top() - viewport.top())),
            NSSize::new(f64::from(frame.size.width), f64::from(frame.size.height)),
        )
    }

    fn page(&self, key: &str) -> Option<&Page> {
        self.pages.iter().find(|p| p.key == key)
    }

    /// What the monitor and the handlers see, from the pages: a page made is in it, a page
    /// dropped is out; what a page said about typing stays with it.
    fn refresh_seen(&mut self) {
        let mut seen = self.seen.borrow_mut();
        seen.pages = self
            .pages
            .iter()
            .map(|p| {
                let typing = seen.pages.iter().find(|(_, k, _)| k == &p.key).is_some_and(|(_, _, t)| *t);
                // The webview as the plain NSView the policy compares pointers with.
                let wry = p.webview.webview();
                let view = unsafe { Retained::retain(Retained::as_ptr(&wry) as *mut NSView) };
                (view.expect("live.webview_is_a_view"), p.key.clone(), typing)
            })
            .collect();
        if let Some(viewer) = &self.viewer {
            let wry = viewer.webview.webview();
            let view = unsafe { Retained::retain(Retained::as_ptr(&wry) as *mut NSView) };
            seen.pages.push((view.expect("live.webview_is_a_view"), VIEWER_KEY.to_owned(), false));
        }
    }

    fn open_viewer(&mut self, target: &crate::viewer::Target, theme: &'static str, tx: UnboundedSender<Msg>) -> Result<(), OpenError> {
        let parent = Parent(Retained::into_super(self.view.clone()));
        let frame = self.view.frame();
        let bounds = wry::Rect {
            position: wry::dpi::Position::Logical(wry::dpi::LogicalPosition::new(0., 0.)),
            size: wry::dpi::Size::Logical(wry::dpi::LogicalSize::new(frame.size.width, frame.size.height)),
        };
        let root = self.root.clone();
        let shown = target.clone();
        let webview = WebViewBuilder::new()
            .with_url(target.url(theme))
            .with_bounds(bounds)
            .with_transparent(true)
            .with_focused(false)
            .with_custom_protocol(livehtml::SCHEME.to_owned(), move |_id, request| {
                crate::viewer::serve::respond(&shown, &request.uri().to_string(), &|name| crate::ui::viewer::assets::bytes(name))
            })
            .with_initialization_script(include_str!("../../../assets/live/bridge.js"))
            .with_ipc_handler({
                let tx = tx.clone();
                let root = root.clone();
                let path = target.path.to_string_lossy().into_owned();
                move |request| match crate::viewer::ipc(request.body()) {
                    Some(crate::viewer::Ipc::Ready { pages, page }) => {
                        let _ = tx.unbounded_send(Msg::ViewerReady { path: path.clone(), pages, page });
                    }
                    Some(crate::viewer::Ipc::Page(page)) => {
                        let _ = tx.unbounded_send(Msg::ViewerPage { path: path.clone(), page });
                    }
                    Some(crate::viewer::Ipc::Rows { shown, total }) => {
                        let _ = tx.unbounded_send(Msg::ViewerRows { path: path.clone(), shown, total });
                    }
                    Some(crate::viewer::Ipc::Failed(why)) => {
                        let _ = tx.unbounded_send(Msg::ViewerFailed { path: path.clone(), why });
                    }
                    Some(crate::viewer::Ipc::Escape) => return_focus(&root),
                    Some(crate::viewer::Ipc::Typing(_)) | None => {}
                }
            })
            .with_navigation_handler(|uri: String| crate::viewer::serve::stays(&uri))
            .with_new_window_req_handler(|_uri: String, _features| NewWindowResponse::Deny)
            .build_as_child(&parent)
            .map_err(OpenError::WebKit)?;
        webview.webview().setAutoresizingMask(NSAutoresizingMaskOptions::empty());
        webview.webview().setFrame(frame);
        self.viewer = Some(Viewer { webview, target: target.clone(), theme, shown: true });
        self.refresh_seen();
        Ok(())
    }

    /// Make a page's webview: its document from the scheme, the bridge script, the IPC, and the
    /// link policy, at `frame` inside the host (wry adds it under the host view itself). `Ok(false)`
    /// when the page has no document yet (the kept pages are being replaced: nothing is made,
    /// the next frame asks again). `Err` when WebKit cannot make the view (the block then
    /// draws the card).
    fn open(&mut self, key: &str, frame: NSRect, tx: UnboundedSender<Msg>) -> Result<bool, OpenError> {
        let pages = self.content.get();
        let Some(url) = pages.url(key) else { return Ok(false) };
        let parent = Parent(Retained::into_super(self.view.clone()));
        // What the pages may read, read when it is asked for (the transcript may change).
        let served = self.content.clone();
        let content = self.content.clone();
        // The workspace as of each navigation: a link inside it stays, one outside is refused.
        let workspace = move || content.get().workspace.clone();
        let root = self.root.clone();
        let seen = self.seen.clone();
        let engaged = self.engaged.clone();
        let bounds = wry::Rect {
            position: wry::dpi::Position::Logical(wry::dpi::LogicalPosition::new(frame.origin.x, frame.origin.y)),
            size: wry::dpi::Size::Logical(wry::dpi::LogicalSize::new(frame.size.width, frame.size.height)),
        };
        let webview = WebViewBuilder::new()
            .with_url(url)
            .with_bounds(bounds)
            .with_transparent(true)
            // Never the window's focus (and never an app activation) for a page coming live.
            .with_focused(false)
            .with_custom_protocol(livehtml::SCHEME.to_owned(), move |_id, request| {
                // What the pages may read now, not when this webview was made.
                livehtml::respond(&served.get(), &request.uri().to_string())
            })
            .with_initialization_script(include_str!("../../../assets/live/bridge.js"))
            .with_ipc_handler({
                let tx = tx.clone();
                let seen = seen.clone();
                let root = root.clone();
                let key = key.to_owned();
                move |request| match livehtml::ipc(request.body()) {
                    Some(livehtml::Ipc::Wheel(dy)) => {
                        let _ = tx.unbounded_send(Msg::LiveWheel(dy));
                    }
                    Some(livehtml::Ipc::Escape) => {
                        return_focus(&root);
                        let _ = tx.unbounded_send(Msg::LiveEscape);
                    }
                    Some(livehtml::Ipc::Typing(typing)) => seen.borrow_mut().set_typing(&key, typing),
                    None => {}
                }
            })
            .with_navigation_handler({
                let tx = tx.clone();
                let key = key.to_owned();
                let workspace = workspace.clone();
                let follow = follows(key.clone(), tx.clone(), engaged.clone(), seen.clone(), root.clone());
                move |uri: String| match livehtml::navigation(&workspace(), &uri) {
                    livehtml::Navigation::Stay(url) => {
                        if url == uri {
                            true
                        } else {
                            let _ = tx.unbounded_send(Msg::LiveNavigate { key: key.to_owned(), url });
                            false
                        }
                    }
                    livehtml::Navigation::Leave => {
                        follow(uri);
                        false
                    }
                    livehtml::Navigation::Refuse => false,
                }
            })
            .with_new_window_req_handler({
                let tx = tx.clone();
                let key = key.to_owned();
                let workspace = workspace.clone();
                let follow = follows(key.clone(), tx.clone(), engaged.clone(), seen.clone(), root.clone());
                move |uri: String, _features| {
                    match livehtml::navigation(&workspace(), &uri) {
                        livehtml::Navigation::Stay(url) => {
                            let _ = tx.unbounded_send(Msg::LiveNavigate { key: key.clone(), url });
                        }
                        livehtml::Navigation::Leave => follow(uri),
                        livehtml::Navigation::Refuse => {}
                    }
                    NewWindowResponse::Deny
                }
            })
            .build_as_child(&parent)
            .map_err(OpenError::WebKit)?;
        // Positioned by the frame sync only: no autoresizing under a resizing host.
        webview.webview().setAutoresizingMask(NSAutoresizingMaskOptions::empty());
        webview.webview().setFrame(frame);
        let doc = pages.inline.get(key).map(String::as_str).unwrap_or_default().to_owned();
        let workspace = pages.workspace.clone();
        self.pages.push(Page { key: key.to_owned(), webview, doc, workspace });
        self.refresh_seen();
        Ok(true)
    }

    /// Put a page's webview back under the host view (after a cover); it was framed meanwhile.
    fn show(&self, key: &str) {
        if let Some(page) = self.page(key) {
            self.view.addSubview(&page.webview.webview());
        }
    }

    /// Take a page's webview out of the host view and keep it. A page that held the keyboard
    /// gives it back to GPUI's view.
    fn hide(&mut self, key: &str) {
        if let Some(page) = self.page(key) {
            self.resign_keyboard(key);
            page.webview.webview().removeFromSuperview();
        }
    }

    /// A page that left the live window: its webview goes (wry takes it out of the view), with
    /// its page state.
    fn drop_page(&mut self, key: &str) -> Option<WebView> {
        let i = self.pages.iter().position(|p| p.key == key)?;
        self.resign_keyboard(key);
        let page = self.pages.remove(i);
        self.refresh_seen();
        Some(page.webview)
    }

    fn drop_viewer(&mut self) {
        if let Some(viewer) = self.viewer.take() {
            self.resign_keyboard(VIEWER_KEY);
            viewer.webview.webview().removeFromSuperview();
            drop(viewer);
            self.refresh_seen();
        }
    }

    /// A page whose document is not what the kept pages say is loaded again: an inline page
    /// whose document the transcript changed since its webview was made (the message edited,
    /// regenerated), and any page kept through a change of the project's workspace — its
    /// document (a file page: the same relative path, another root's file) and its relative
    /// assets are the new root's from then on, as the scheme already serves it. (A file that
    /// changed on disk under the same root is not seen here.)
    fn reload_changed(&mut self, pages: &Arc<livehtml::Pages>) {
        for page in self.pages.iter_mut() {
            let doc = pages.inline.get(&page.key);
            let root_moved = page.workspace != pages.workspace;
            let doc_changed = doc.is_some_and(|html| *html != page.doc);
            if !root_moved && !doc_changed {
                continue;
            }
            if let Some(html) = doc {
                page.doc = html.clone();
            }
            page.workspace = pages.workspace.clone();
            if let Some(url) = pages.url(&page.key) {
                let _ = page.webview.load_url(url);
            }
        }
    }

    /// Do what `reconcile` decided: a page shown is put back under the host view, a page
    /// hidden is taken out and kept, a page dropped is gone with its page state.
    fn apply(&mut self, changes: &[Change]) {
        for change in changes {
            match change {
                Change::Show(key) => self.show(key),
                Change::Hide(key) => self.hide(key),
                Change::Drop(key) => drop(self.drop_page(key)),
            }
        }
    }

    /// The host view is shown while it holds a page (one taken out for a cover included: it
    /// comes back with the sheet) and hidden while it holds none, so an empty host never sits
    /// over whatever the centre shows instead of the chat.
    fn settle(&self) {
        self.view.setHidden(self.pages.is_empty() && self.viewer.is_none());
    }

    /// A page that holds the keyboard (its webview, or a view inside it, is the window's first
    /// responder) gives it back to GPUI's view.
    fn resign_keyboard(&self, key: &str) {
        let Some(window) = self.root.window() else { return };
        if self.seen.borrow().holding(window.firstResponder().as_deref()).is_some_and(|(k, _)| k == key) {
            let back: &NSResponder = &*self.root;
            window.makeFirstResponder(Some(back));
        }
    }
}

/// What a link out of page `key` does with its URL: the system browser, only while the
/// person is at the page (`livehtml::followed`: a press landed in it just now, or it holds the
/// keyboard). The page's own iframe or redirect at load opens nothing.
fn follows(key: String, tx: UnboundedSender<Msg>, engaged: Rc<Engaged>, seen: Rc<RefCell<Seen>>, root: Retained<NSView>) -> impl Fn(String) + 'static {
    move |uri: String| {
        let keyboard = root.window().is_some_and(|window| seen.borrow().holding(window.firstResponder().as_deref()).is_some_and(|(k, _)| k == key));
        if livehtml::followed(engaged.since(&key), keyboard) {
            let _ = tx.unbounded_send(Msg::OpenExternal(uri));
        }
    }
}

/// GPUI's keyboard back: its root view is the window's first responder again.
fn return_focus(root: &NSView) {
    if let Some(window) = root.window() {
        let view: &NSResponder = root;
        window.makeFirstResponder(Some(view));
    }
}

/// The parent wry builds a child view under: our host view, as a window handle.
struct Parent(Retained<NSView>);

impl HasWindowHandle for Parent {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        // SAFETY: the host view outlives the webview built under it (the host owns the pages).
        let ptr = NonNull::new(Retained::as_ptr(&self.0) as *mut std::ffi::c_void).expect("live.host_view");
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::AppKit(AppKitWindowHandle::new(ptr))) })
    }
}

/// The native layer as the window keeps it: made on the first frame that needs it.
pub type Native = Rc<RefCell<Option<Host>>>;

/// The window has a host under its current view: made now if it had none, made anew if the
/// window's view changed under it. `content` is what the pages may read from now on (`None`
/// keeps what the host has). Says whether the host was made anew.
fn ensure(window: &gpui::Window, native: &mut Option<Host>, content: Option<Arc<livehtml::Pages>>) -> Result<bool, OpenError> {
    let root = root_view(window);
    let same = match (native.as_ref(), root.as_ref()) {
        (Some(host), Some(root)) => std::ptr::eq(Retained::as_ptr(&host.root), Retained::as_ptr(root)),
        _ => false,
    };
    if same {
        if let Some(content) = content {
            native.as_mut().expect("live.host").content.set(content);
        }
        return Ok(false);
    }
    let Some(content) = content else { return Err(OpenError::NoWindow) };
    *native = Host::attach(window, content);
    if native.is_none() {
        return Err(OpenError::NoWindow);
    }
    Ok(true)
}

/// The window has its host: made now if it had none, under GPUI's own view, with `content`
/// as what its pages may read. Says whether it was made anew — the first time, or because the
/// window's view changed under it (a host under a view that left the window would keep every
/// page alive off-screen; GPUI does not swap its view today, this only makes sure) — in which
/// case every webview went with the old one, and the caller drops its record of them. False
/// where the window has no native view (the test platform): nothing is made, nothing changes.
pub fn ensure_host(window: &gpui::Window, native: &crate::ui::live::Native, content: Arc<livehtml::Pages>) -> bool {
    match ensure(window, &mut native.borrow_mut(), Some(content)) {
        Ok(rebuilt) => rebuilt,
        Err(_) => false,
    }
}

/// Make page `key`'s webview at `frame` (window space) inside the viewport of a window that
/// has its host (`ensure_host` ran first this frame). `Ok(false)` when the page has no
/// document yet (nothing is made); `Err` when there is no window to put it under or WebKit
/// cannot make the view: the block draws the card.
pub fn open(native: &crate::ui::live::Native, key: &str, frame: Bounds<Pixels>, viewport: Bounds<Pixels>, tx: UnboundedSender<Msg>) -> Result<bool, OpenError> {
    let mut native = native.borrow_mut();
    let host = native.as_mut().ok_or(OpenError::NoWindow)?;
    host.place(viewport);
    host.open(key, Host::page_frame(frame, viewport), tx)
}

/// Once a frame while the chat is on screen: the host takes the chat viewport's place; every
/// page's webview takes its frame (scrolled with the chat; a hidden one too, so it comes back
/// where its block is); then what `reconcile` decided is done — a page shown is put back under
/// the host view, a page hidden is taken out and kept, a page dropped is gone with its page
/// state. The host view itself is hidden while no page is left (`Host::settle`). A window
/// that has no host (nothing was ever live, or no native view) gets none here.
pub fn sync(native: &crate::ui::live::Native, viewport: Bounds<Pixels>, frames: &[(String, Bounds<Pixels>)], changes: &[Change], pages: &Arc<livehtml::Pages>) {
    let mut native = native.borrow_mut();
    let Some(host) = native.as_mut() else { return };
    host.place(viewport);
    for (key, frame) in frames {
        if let Some(page) = host.page(key) {
            page.webview.webview().setFrame(Host::page_frame(*frame, viewport));
        }
    }
    host.reload_changed(pages);
    host.apply(changes);
    host.settle();
}

/// The chat is not on screen this frame (`livehtml::Away`: another centre tab is, or no project
/// is left). Nothing is live, so the changes are drops and every page's webview goes from the
/// window, with its page state; then the host view, empty, is hidden until a page is live
/// again — a native view is always above GPUI's content, and nothing of it may stay over the
/// tab that replaced the chat. A window that never had a host (nothing was ever live) gets
/// none here.
pub fn rest(native: &crate::ui::live::Native, changes: &[Change]) {
    let mut native = native.borrow_mut();
    let Some(host) = native.as_mut() else { return };
    host.apply(changes);
    host.view.setHidden(host.viewer.is_none());
}

pub fn viewer_show(native: &crate::ui::live::Native, frame: &crate::ui::live::ViewerFrame, tx: UnboundedSender<Msg>) {
    let mut native = native.borrow_mut();
    let Some(host) = native.as_mut() else { return };
    host.viewer_seen = true;
    host.place(frame.bounds);
    let stale = host.viewer.as_ref().is_none_or(|v| v.target != frame.target || v.theme != frame.theme);
    if stale {
        host.drop_viewer();
        if let Err(e) = host.open_viewer(&frame.target, frame.theme, tx.clone()) {
            let _ = tx.unbounded_send(Msg::ViewerFailed { path: frame.target.path.to_string_lossy().into_owned(), why: format!("{e:?}") });
            return;
        }
    }
    host.view.setHidden(false);
    if let Some(viewer) = host.viewer.as_mut() {
        let size = host.view.frame().size;
        viewer.webview.webview().setFrame(NSRect::new(NSPoint::new(0., 0.), size));
        if frame.covered == viewer.shown {
            viewer.shown = !frame.covered;
            if frame.covered {
                viewer.webview.webview().removeFromSuperview();
            } else {
                host.view.addSubview(&viewer.webview.webview());
            }
        }
    }
}

pub fn viewer_settle(native: &crate::ui::live::Native) {
    let mut native = native.borrow_mut();
    let Some(host) = native.as_mut() else { return };
    if !host.viewer_seen {
        host.drop_viewer();
    }
    host.viewer_seen = false;
    host.settle();
}

pub fn viewer_script(native: &crate::ui::live::Native, path: &str, script: &str) {
    if let Some(host) = native.borrow().as_ref() {
        if let Some(viewer) = host.viewer.as_ref().filter(|v| v.target.path.to_string_lossy() == path) {
            let _ = viewer.webview.evaluate_script(script);
        }
    }
}

/// A link inside the page that stays in the page under another URL (a file of the workspace,
/// served by the guard): its webview loads it.
pub fn navigate(native: &crate::ui::live::Native, key: &str, url: &str) {
    if let Some(host) = native.borrow().as_ref() {
        if let Some(page) = host.page(key) {
            let _ = page.webview.load_url(url);
        }
    }
}
