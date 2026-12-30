//! Live HTML pages in the chat: the element a page draws as — its place in the column when it
//! is live, the fallback card otherwise — where the frame measured each one, and the call that
//! puts the webviews where the state says. The webviews themselves are the platform's
//! (`live/mac.rs`, macOS); where there are none, every page is a card and the state runs the
//! same, so the real-event tests drive the decisions the window makes without a webview.
//!
//! Each frame: every page's canvas reports its bounds into `Frames`; the chat's last canvas
//! (`Sync::frame`) reads them with the chat's viewport, tells the reducer which blocks are in
//! the live window when that changed, and brings the webviews' hierarchy in line with what
//! `LiveState::visible` names (`livehtml::Slots::reconcile` decides; the native layer does it).
//! Nothing here clips a page: the live block is an empty place, and the webview is framed by
//! AppKit inside a host view the size of the chat's visible viewport (`mac.rs`). That viewport
//! is the chat list less what GPUI draws over its foot — the composer, and the "new messages"
//! pill while it shows (`livehtml::visible`) — so a page, always above GPUI's content, never
//! covers either; both report where they are in the frame (`Shell::chat_composer_h`,
//! `Shell::live_pill`), and the sync canvas is the chat's last child, drawn after them.
//!
//! That call needs the chat to be drawn, and under a task, file or knowledge tab (or with no
//! project left) it is not: so the root view's last canvas runs the sync for every frame in
//! which the chat's did not run (`Away`). Nothing is live then — the reducer says so (`live_sync`
//! clears the pages when the chat tab is not active) — and every webview the window kept is
//! dropped: the window's whole part is to apply that every frame, whichever tab is on screen.
//! Without this a page stayed in the host view, above whatever tab replaced the chat.
//!
//! A tooltip is GPUI content too, under a native page: the tooltip views (`parts::Tip`,
//! `kit::Tip`) say here when they show and when they are gone (`TipSink`), and the reducer
//! covers the pages meanwhile.
//!
//! Two things of the column's layout are fixed so that nothing the reader is looking at moves
//! when a page changes state: a page's block is as tall live (the page's place) as it is as a
//! card — a block goes live, and back to its card, as it enters or leaves the live window a
//! screen from the viewport, unseen, and the column below it must not jump by the difference.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::livehtml::{self, Block, LiveState, Rect};
use crate::state::Msg;
use crate::strings;
use crate::ui::app::Shell;
use crate::ui::parts::*;
use crate::ui::record;
use crate::ui::selection::{self, BlockCursor};
use crate::ui::theme::Theme;

/// The header strip over a page (its title and the open control), in pixels.
pub const HEADER: f32 = 28.;

/// Whether pages can be live in this build at all: macOS only. Elsewhere every page is a card.
pub const LIVE: bool = cfg!(target_os = "macos");

/// Whether this build attaches webviews. GPUI's test platform has no real window behind it
/// (its `window_handle` panics), so a `ui-tests` build runs the live state machine and draws
/// the pages' places without attaching anything; the production build attaches.
pub const WEBVIEWS: bool = cfg!(all(target_os = "macos", not(feature = "ui-tests")));

/// Where the frame measured each page: (key, bounds in window space), in document order.
pub type Frames = Rc<RefCell<Vec<(String, Bounds<Pixels>)>>>;

#[cfg(target_os = "macos")]
#[path = "live/mac.rs"]
pub mod mac;

/// The native layer of the window: the host view and its webviews (macOS), nothing elsewhere.
#[cfg(target_os = "macos")]
pub type Native = Rc<RefCell<Option<mac::Host>>>;
#[cfg(not(target_os = "macos"))]
pub type Native = Rc<RefCell<()>>;

pub fn new_native() -> Native {
    #[cfg(target_os = "macos")]
    {
        Rc::new(RefCell::new(None))
    }
    #[cfg(not(target_os = "macos"))]
    {
        Rc::new(RefCell::new(()))
    }
}

pub fn new_frames() -> Frames {
    Rc::new(RefCell::new(Vec::new()))
}

/// The webviews the window keeps, as the last frame left them (`Shell::live_slots`).
pub type Slots = Rc<RefCell<livehtml::Slots>>;

pub fn new_slots() -> Slots {
    Rc::new(RefCell::new(livehtml::Slots::default()))
}

/// Whether the chat's own sync ran in the frame being drawn (`Shell::render` clears it, the
/// chat's last canvas sets it). The root view's last canvas reads it: when it is still false
/// the chat was not drawn — another centre tab is on screen, or no project is — and that
/// canvas runs the sync in its place (`Away`).
pub type Ran = Rc<Cell<bool>>;

pub fn new_ran() -> Ran {
    Rc::new(Cell::new(false))
}

/// Where a tooltip says it is showing: the window's own message channel, kept as a GPUI global
/// because a tooltip view is built with nothing but `&mut App` in hand (`app::open` sets it).
pub struct TipSink(pub futures::channel::mpsc::UnboundedSender<Msg>);

impl Global for TipSink {}

/// The channel a tooltip view reports on, and the word that it is showing now.
pub fn tooltip_shown(cx: &App) -> Option<futures::channel::mpsc::UnboundedSender<Msg>> {
    let tx = cx.try_global::<TipSink>().map(|sink| sink.0.clone());
    if let Some(tx) = &tx {
        let _ = tx.unbounded_send(Msg::LiveTooltip(true));
    }
    tx
}

/// A tooltip view's last word: it is gone (GPUI drops the view when it hides the tooltip).
pub fn tooltip_gone(tx: &Option<futures::channel::mpsc::UnboundedSender<Msg>>) {
    if let Some(tx) = tx {
        let _ = tx.unbounded_send(Msg::LiveTooltip(false));
    }
}

/// What the chat and the markdown renderer need to draw a page: the transcript's pages by
/// key, the reducer's answer, and where the frame reports what it measured.
pub struct Drawing<'a> {
    pub blocks: &'a BTreeMap<String, Block>,
    pub state: &'a LiveState,
    pub frames: &'a Frames,
}

/// The key of page `n` among the live blocks of assistant item `item`, part `part`
/// (the same keys `livehtml::blocks` gives).
pub fn key(item: usize, part: usize, n: usize) -> String {
    format!("live-{item}-{part}-{n}")
}

/// Whether the ```html fence `n` of the part is a page of the transcript (`prefix` is the
/// part's key prefix, `live-{item}-{part}`): the page's key.
pub fn is_page(blocks: &BTreeMap<String, Block>, prefix: &str, n: usize) -> Option<String> {
    let key = format!("{prefix}-{n}");
    blocks.contains_key(&key).then_some(key)
}

/// The element a page draws as: live, its place (the native view draws over it, and the
/// card's text is gone); otherwise the card — the title, the first lines as text, and the
/// quiet open control. Either way the frame is told where its page area landed (`frames`:
/// the webview's frame, and the rect the live window is asked about), and the document keeps
/// its block: `text` is the block's text in `selection::document` (the HTML of a fence, the
/// path of a file message), `size` and `leading` its type.
///
/// The page area is one rect whichever is drawn: the card keeps its body as tall as the live
/// place (where pages can go live), and both report that body, not the whole block. So the
/// live window sees the same rect before and after a block goes live, and a block resting at
/// the window's edge stays what it is — reporting the whole card but only the place's body,
/// a block whose card reached into the window while its body did not (a header's depth under
/// the edge) went live, drew its place, left the window, drew its card and reached in again,
/// every frame, making and dropping a webview each time.
///
/// `frames` entries are the page areas in document order; the whole card is marked
/// (`live-card-{key}`) for the tests to measure, not reported.
#[allow(clippy::too_many_arguments)]
pub fn block(d: &Drawing, key: &str, text: &str, size: f32, leading: f32, cursor: &mut Option<&mut BlockCursor>, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let Some(block) = d.blocks.get(key) else { return selection::leaf(cursor, text.to_owned(), size, leading, div()).into_any_element() };
    let live = LIVE && d.state.is_live(key) && !d.state.failed.contains(key);
    let failed = d.state.failed.contains(key);
    let selector = if live { format!("live-{key}") } else { format!("live-card-{key}") };
    let header = div()
        .flex()
        .items_center()
        .gap_2()
        .pl_3()
        .pr_2()
        .h(px(HEADER))
        .flex_shrink_0()
        .border_b_1()
        .border_color(t.line)
        .children(live.then(|| run_dot(t.accent)))
        .child(mono(block.title.clone()).text_color(if live { t.text } else { t.muted }))
        .child(div().flex_1().min_w_0())
        .children(failed.then(|| label(strings::t("livehtml.failed"), px_size(11.), t.muted)))
        .child(open_control(key, t, cx));
    let body: AnyElement = if live {
        // The page's place: the webview (framed by AppKit, the same bounds) draws over it.
        let frames = d.frames.clone();
        let k = key.to_owned();
        div()
            .w_full()
            .min_w_0()
            .h(px(livehtml::BLOCK_HEIGHT))
            .child(canvas(
                move |bounds, _, _| {
                    frames.borrow_mut().push((k.clone(), bounds));
                    record::mark(format!("live-{k}"), bounds);
                },
                |_, _, _, _| (),
            )
            .size_full())
            .into_any_element()
    } else {
        let head: SharedString = block.head.clone().into();
        // The card's page area, reported as the live place reports its own: one rect to the
        // live window and the webview's frame, whichever of the two is drawn. The lines sit
        // in a padded child, so the canvas covers the body's whole box whatever the padding.
        let frames = d.frames.clone();
        let k = key.to_owned();
        div()
            .relative()
            .w_full()
            .min_w_0()
            // Where pages can go live, the card takes the page's height: a block goes live, and
            // back to its card, as it enters or leaves the live window — a screen from the
            // viewport, unseen — and the column's layout does not change when it does, so
            // nothing the reader is looking at moves. (Where nothing is ever live, the card is
            // only as tall as its lines.)
            .when(LIVE, |d| d.h(px(livehtml::BLOCK_HEIGHT)))
            .child(
                div()
                    .px_3()
                    .py_2()
                    .font_family("Menlo")
                    .text_size(px(12.))
                    .text_color(t.muted)
                    .whitespace_normal()
                    .line_clamp(livehtml::CARD_LINES)
                    .child(record::wrap(head.clone(), head)),
            )
            .child(canvas(
                move |bounds, _, _| frames.borrow_mut().push((k.clone(), bounds)),
                |_, _, _, _| (),
            )
            .absolute()
            .inset_0())
            .into_any_element()
    };
    let inner = div()
        .relative()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .rounded_lg()
        .border_1()
        .border_color(t.line)
        .bg(t.panel)
        .overflow_hidden()
        .debug_selector(move || selector.clone())
        .child(header)
        .child(body)
        // The card's own bounds, over its whole height: a mark for the tests to measure (the
        // live window hears the page area, as the live place reports it; see above).
        .children((!live).then(|| {
            let k = key.to_owned();
            canvas(
                move |bounds, _, _| record::mark(format!("live-card-{k}"), bounds),
                |_, _, _, _| (),
            )
            .absolute()
            .inset_0()
        }));
    selection::leaf(cursor, text.to_owned(), size, leading, inner)
}

/// "Open in browser": the system's `open` on the page's file (an inline block is written to a
/// file first). The press stops here, so the transcript's selection does not start under it.
fn open_control(key: &str, t: &Theme, cx: &mut Context<Shell>) -> Stateful<Div> {
    let k = key.to_owned();
    div()
        .id(ElementId::Name(format!("live-open-{key}").into()))
        .debug_selector({
            let k = k.clone();
            move || format!("live-open-{k}")
        })
        .flex()
        .items_center()
        .px_2()
        .py(px(2.))
        .rounded_md()
        .cursor_pointer()
        .hover(|s| s.bg(t.bg))
        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            this.dispatch(Msg::OpenLive(k.clone()), cx);
        }))
        .child(label(strings::t("livehtml.open"), px_size(11.), t.muted))
}

/// The pages of a transcript, as the window keeps them between frames: by key, and what they
/// may read. Rebuilt when the transcript (its fingerprint), the session, the project or the
/// project's workspace changed.
pub struct Kept {
    pub fp: u64,
    pub project: String,
    pub session: Option<String>,
    /// The workspace root the pages were resolved against and may read from. It is a field of
    /// the project row, which the window reloads on every tick, so it changes under the same
    /// project, session and transcript: it is part of the key, or the kept pages would go on
    /// naming the old root (a path message that is inside the new workspace stayed plain text,
    /// and the scheme went on serving the old root's files).
    pub workspace: std::path::PathBuf,
    pub blocks: BTreeMap<String, Block>,
    pub pages: Arc<livehtml::Pages>,
}

/// Where the window keeps them (`Shell::live_pages`).
pub type KeptPages = Rc<RefCell<Option<Arc<Kept>>>>;

pub fn new_kept() -> KeptPages {
    Rc::new(RefCell::new(None))
}

/// The transcript's pages: the kept ones while nothing changed (the transcript's fingerprint,
/// the project, the session and the project's workspace), rebuilt otherwise. `markdown` is the
/// transcript's parse cache: the rebuild walks every reply for its fences, and while an answer
/// streams that happens once a frame, so it takes the trees the frame already has (261204).
pub fn kept(kept: &KeptPages, fp: u64, project: &str, session: Option<String>, items: &[crate::state::ChatItem], workspace: &std::path::Path, markdown: &std::cell::RefCell<crate::markdown::Cache>) -> Arc<Kept> {
    {
        let current = kept.borrow();
        if let Some(k) = current.as_ref() {
            if k.fp == fp && k.project == project && k.session == session && k.workspace == workspace {
                return k.clone();
            }
        }
    }
    let blocks = livehtml::blocks_with(items, workspace, Some(markdown));
    let by_key: BTreeMap<String, Block> = blocks.iter().map(|b| (b.key.clone(), b.clone())).collect();
    let mut pages = livehtml::Pages::new(workspace.to_path_buf());
    for b in &blocks {
        pages.add(b);
    }
    let fresh = Arc::new(Kept { fp, project: project.to_owned(), session, workspace: workspace.to_path_buf(), blocks: by_key, pages: Arc::new(pages) });
    *kept.borrow_mut() = Some(fresh.clone());
    fresh
}

/// Whether this text part is a message that is only a page's path: the key of that page.
pub fn file_key(blocks: &BTreeMap<String, Block>, item: usize, part: usize, text: &str) -> Option<String> {
    livehtml::html_path(text)?;
    blocks.get(&key(item, part, 0)).map(|b| b.key.clone())
}

/// Everything the frame's one call needs, all owned: the canvases that report the pages'
/// bounds run before it in the same frame, so it reads the frames when it runs.
pub struct Sync {
    pub project: String,
    pub session: Option<String>,
    /// The reducer's last wanted set: a change is what is reported.
    pub wanted: Vec<String>,
    /// The reducer's live set, and the pages it shows now (`LiveState::visible`).
    pub live: Vec<String>,
    pub visible: Vec<String>,
    /// The webviews as the last frame left them: brought in line with the above.
    pub slots: Slots,
    pub frames: Frames,
    pub scroll: ScrollHandle,
    /// The composer's height as this frame laid it out (`Shell::chat_composer_h`): it lies over
    /// the transcript's foot, and no page may be drawn under it.
    pub foot: std::rc::Rc<std::cell::Cell<f32>>,
    /// The "new messages" pill's top in window space while it shows in this frame
    /// (`Shell::live_pill`): no page may be drawn under it either.
    pub pill: std::rc::Rc<std::cell::Cell<Option<f32>>>,
    pub native: Native,
    pub pages: Arc<livehtml::Pages>,
    pub tx: futures::channel::mpsc::UnboundedSender<Msg>,
    pub weak: WeakEntity<Shell>,
    /// Says, when this runs, that the chat was drawn in this frame (`Shell::live_ran`).
    pub ran: Ran,
}

impl Sync {
    /// From the chat's last canvas, every frame the chat is on screen (the frames it is not,
    /// `Away` runs from the root view instead): tell the reducer what is in the live window
    /// when that changed, and put the webviews where the state says. The viewport is the
    /// chat list's bounds this frame, less the composer over its foot and the "new messages"
    /// pill while it shows (`livehtml::visible`: a page is never drawn under either); the
    /// frames are the pages' bounds in window space, as laid out (scrolled) this frame. A visible page without a webview gets one (the native
    /// layer's to make; a failure is reported and that block draws the card); then
    /// `livehtml::Slots::reconcile` says what moves, and the native layer does it — the same
    /// decisions in a window without webviews, where nothing moves.
    pub fn frame(self, window: &mut Window, cx: &mut App) {
        self.ran.set(true);
        let frames = self.frames.borrow().clone();
        let list = self.scroll.bounds();
        let vp = livehtml::visible(Rect::new(f32::from(list.top()), f32::from(list.size.height)), f32::from(self.foot.get()), self.pill.get());
        let viewport = Bounds { origin: list.origin, size: size(list.size.width, px(vp.height)) };
        let rects: Vec<(String, Rect)> = frames.iter().map(|(k, b)| (k.clone(), Rect::new(f32::from(b.top()), f32::from(b.size.height)))).collect();
        let wanted = livehtml::select(&rects, vp, livehtml::MARGIN_SCREENS);
        if wanted != self.wanted {
            // The reducer owns which blocks are live; it runs once the frame is done (a view
            // cannot update itself while it is being drawn).
            let (project, session, blocks) = (self.project.clone(), self.session.clone(), rects.clone());
            window.defer(cx, move |_, cx| {
                self.weak.update(cx, |shell, cx| shell.dispatch(Msg::LiveLayout { project, session, viewport: vp, blocks }, cx)).ok();
            });
        }
        // The window's native layer, under the window's current view. Made anew when that view
        // changed (it does not in a running window; this only makes sure): every webview went
        // with the old one, so the record of them is dropped and each visible page is made again
        // below.
        #[cfg(target_os = "macos")]
        if WEBVIEWS && mac::ensure_host(window, &self.native, self.pages.clone()) {
            self.slots.borrow_mut().entries.clear();
        }
        let changes = {
            let mut slots = self.slots.borrow_mut();
            for key in &self.visible {
                if slots.has(key) {
                    continue;
                }
                if WEBVIEWS {
                    let Some(frame) = frames.iter().find(|(k, _)| k == key).map(|(_, b)| *b) else { continue };
                    #[cfg(target_os = "macos")]
                    match mac::open(&self.native, key, frame, viewport, self.tx.clone()) {
                        Ok(true) => {}
                        // No document yet (the kept pages are being replaced): nothing is made, the
                        // next frame asks again.
                        Ok(false) => continue,
                        Err(_) => {
                            let _ = self.tx.unbounded_send(Msg::LiveAttachFailed(key.clone()));
                            continue;
                        }
                    }
                    #[cfg(not(target_os = "macos"))]
                    let _ = (&*window, frame, viewport, &self.native);
                }
                slots.insert(key);
            }
            slots.reconcile(&self.live, &self.visible)
        };
        if !WEBVIEWS {
            return;
        }
        #[cfg(target_os = "macos")]
        mac::sync(&self.native, viewport, &frames, &changes, &self.pages);
        #[cfg(not(target_os = "macos"))]
        let _ = (&*window, viewport, frames, changes, &self.native);
    }
}

/// The frame's sync when the chat was not drawn: `Sync::frame` runs only from the chat's own
/// canvas, which under a task, file or knowledge tab, or with no project left, is not in the
/// tree — and the reducer's answer for that frame is already made (`live_sync` clears the
/// pages when the chat tab is not active). Nothing is measured, live or shown, so every
/// webview the window kept goes, shown or kept for a cover alike, with its page state
/// (`Slots::away`; the native layer does it), and nothing of a page stays above whatever the
/// centre shows now. Ran from the root view's last canvas (`app::Shell::render`) whenever the
/// chat's sync did not run in that frame, so applying the reducer's word never depends on the
/// chat being on screen.
pub struct Away {
    pub ran: Ran,
    pub slots: Slots,
    pub native: Native,
}

impl Away {
    pub fn frame(self) {
        viewer_settle(&self.native);
        if self.ran.get() {
            return;
        }
        let changes = self.slots.borrow_mut().away();
        #[cfg(target_os = "macos")]
        if WEBVIEWS {
            mac::rest(&self.native, &changes);
        }
        #[cfg(not(target_os = "macos"))]
        let _ = (&self.native, &changes);
    }
}

#[derive(Clone)]
pub struct ViewerFrame {
    pub target: crate::viewer::Target,
    pub theme: &'static str,
    pub covered: bool,
    pub bounds: Bounds<Pixels>,
}

thread_local! {
    static VIEWER_SHOWN: RefCell<Option<ViewerFrame>> = const { RefCell::new(None) };
}

pub fn viewer_last() -> Option<ViewerFrame> {
    VIEWER_SHOWN.with(|shown| shown.borrow().clone())
}

pub fn viewer_show(native: &Native, frame: ViewerFrame, tx: futures::channel::mpsc::UnboundedSender<Msg>) {
    VIEWER_SHOWN.with(|shown| *shown.borrow_mut() = Some(frame.clone()));
    #[cfg(target_os = "macos")]
    if WEBVIEWS {
        mac::viewer_show(native, &frame, tx);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (native, frame, tx);
}

pub fn viewer_settle(native: &Native) {
    #[cfg(target_os = "macos")]
    if WEBVIEWS {
        mac::viewer_settle(native);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = native;
}

pub fn viewer_script(native: &Native, path: &str, script: &str) {
    #[cfg(target_os = "macos")]
    if WEBVIEWS {
        mac::viewer_script(native, path, script);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (native, path, script);
}

/// A link inside the page that stays in the page under another URL: the webview loads it.
pub fn navigate(native: &Native, key: &str, url: &str) {
    #[cfg(target_os = "macos")]
    mac::navigate(native, key, url);
    #[cfg(not(target_os = "macos"))]
    let _ = (native, key, url);
}

/// A wheel delta the page could not take: the chat scrolls by it, the way its own wheel does
/// (the page's delta is turned over into GPUI's, clamped to the list, and told to the follow
/// logic so "new messages" stays right).
pub fn scroll_chat_by(shell: &mut Shell, dy: f32) {
    let scroll = shell.chat_scroll.clone();
    let max = f32::from(scroll.max_offset().height);
    let offset = scroll.offset();
    let (y, intent) = livehtml::chat_scroll(f32::from(offset.y), max, dy);
    scroll.set_offset(point(offset.x, px(y)));
    if intent != crate::scroll::ScrollIntent::None {
        let (_, below) = scroll.logical_scroll_bottom();
        shell.chat_follow.on_user_scroll(intent, f32::from(below).max(0.0), 22.0);
    }
}

fn px_size(v: f32) -> Pixels {
    px(v)
}
