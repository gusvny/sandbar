//! The root view: heading, health notice, centre tabs, right rail, overlays. Views only
//! read state and dispatch actions; every word comes from the string table.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use futures::StreamExt;
use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::api::Client;
use crate::botlook;
use crate::copy::{Block, Source};
use crate::live;
use crate::models;
use crate::railgrip;
use crate::sessionlist::{self, SessionMenuItem};
use crate::model::*;
use crate::scroll::Follow;
use crate::tasklist;
use crate::state::*;
use crate::strings;
use crate::ui::input::{TextField, bind_keys as bind_field_keys};
use crate::ui::kit;
use crate::ui::parts::{self, *};
use crate::ui::record;
use crate::ui::theme::{Theme, fade, hex};
use crate::ui::{chat, knowledge, rail, sheets, sidebar, task_tab, viewer};

mod clipboard;
mod files;
pub mod pictures;
mod starting;
mod window;

pub use self::clipboard::{DocCache, select_text};
pub use self::window::{launch, menus};
pub(crate) use self::window::{bind_keys, bind_quit, open, quit, wire};
use self::clipboard::copy_now;

actions!(
    app,
    [CloseCentreTab, Escape, CopyText, SelectText, Select1, Select2, Select3, Select4, Select5, Select6, Select7, Select8, Select9, QuitApp, RailUp, RailDown, RailOpen, RailRight, RailLeft, SidebarUp, SidebarDown, SidebarOpen, ReaderUp, ReaderDown, ReaderPageUp, ReaderPageDown, ReaderHome, ReaderEnd, QueueUp, QueueDown, QueueDelete, QueueEdit, ChatPrevious, ChatNext]
);

const CHAT_PIN_FRAMES: u8 = 4;

#[derive(Clone)]
struct DragTab {
    id: String,
    name: String,
    colour: Hsla,
}

struct TabGhost {
    name: String,
    colour: Hsla,
}

impl Render for TabGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().px_2().py_1().rounded_md().bg(fade(self.colour, 0.9)).text_color(white()).text_size(px(13.)).child(record::wrap(self.name.clone(), SharedString::from(self.name.clone())))
    }
}

pub struct Shell {
    pub state: AppState,
    pub client: Client,
    pub cfg_path: PathBuf,
    pub tx: futures::channel::mpsc::UnboundedSender<Msg>,
    pub theme: Theme,
    pub chat_field: Entity<TextField>,
    pub sheet_title: Entity<TextField>,
    pub sheet_desc: Entity<TextField>,
    pub settings_threshold: Entity<TextField>,
    pub chat_scroll: ScrollHandle,
    /// Drag selection over the chat transcript (the model is in ui/core::selection).
    pub selection: crate::ui::selection::SelectionHandle,
    pub detail_selection: crate::ui::selection::SelectionHandle,
    pub md_selection: crate::ui::selection::SelectionHandle,
    pub rail_scroll: ScrollHandle,
    pub rail_focus: FocusHandle,
    /// The centre pane's own focus: a task tab takes the keyboard when it is what the
    /// person opened, so `⌘1`–`⌘4` reach the task's panes.
    pub centre_focus: FocusHandle,
    /// The centre tab the focus was last given to (a change focuses the new pane once, never
    /// on every frame: the sidebar and the rail keep the keyboard when they are clicked).
    pub centre_focused_for: Option<CentreTab>,
    pub rail_drag: Option<(f32, f32)>,
    /// The selected row's place among the rail list's children, for the keys' scrolling.
    pub rail_selected_index: Option<usize>,
    /// Frames left to keep scrolling the selected row into view (a file asked at start
    /// only has its row once its folders are listed).
    pub rail_scroll_pending: u8,
    /// The role chips of a new session are showing.
    pub picking_role: bool,
    /// Whether the chat list follows new content (it does while the reader is at the bottom).
    pub chat_follow: Follow,
    /// The content of the chat list as last rendered; a change is new content.
    pub chat_fp: u64,
    pub chat_live: bool,
    pub chat_pin: u8,
    /// The (project, session) the list showed last; a change starts at the bottom.
    pub chat_for: Option<(String, Option<String>)>,
    pub chat_field_draft: Option<(String, String)>,
    /// The composer's height as the last frame laid it out (a canvas in the composer writes
    /// it at prepaint): the transcript keeps it, plus air, as its bottom padding, so the
    /// newest message clears the composer that lies over the transcript's foot.
    pub chat_composer_h: std::rc::Rc<std::cell::Cell<f32>>,
    /// The transcript's viewport size and bottom padding as they were last rendered: a
    /// change means the pane moved (the composer grew, the window or the divider moved and
    /// the text re-wrapped), not the reader.
    pub chat_viewport: Size<Pixels>,
    pub chat_pad: f32,
    pub chat_hold: Option<crate::viewport::Anchor>,
    pub chat_air: f32,
    /// A running turn's stream deltas (its text and thinking), gathered until the coalescing
    /// window closes (`state::STREAM_COALESCE_MS`) or a frame or another action needs them
    /// (`Shell::flush_stream`): a long answer then costs one reduce and one notify per window
    /// instead of one per chunk (261204).
    pub stream_pending: Vec<Msg>,
    /// The coalescing window is open: a timer (`STREAM_COALESCE_MS`) will close it.
    pub stream_flush_scheduled: bool,
    /// How many frames this window has drawn, and how many of those the composer's own measure
    /// asked for. Kept for the tests, which assert the work not done with counts (261204).
    pub frames_drawn: std::rc::Rc<std::cell::Cell<u64>>,
    pub composer_frames: std::rc::Rc<std::cell::Cell<u64>>,
    /// The transcript's row heights, as its frames measured them, and how many rows the last
    /// frame built. Only the rows in view plus one screen are laid out; every other row is
    /// arithmetic in this table (261204-iS1F).
    pub chat_heights: std::collections::BTreeMap<String, std::rc::Rc<std::cell::RefCell<crate::viewport::Heights>>>,
    pub chat_headers: std::collections::BTreeMap<String, std::rc::Rc<std::cell::Cell<f32>>>,
    pub chat_header_placed: f32,
    pub chat_header_rows: usize,
    pub chat_header_init: bool,
    /// The height table the last chat frame placed its rows by: the table as that frame took
    /// it, before the heights it went on to measure. Those measurements moved the table after
    /// the reader's view of it, so they are the next frame's correction and not part of where
    /// the reader is read to be (261205-nODZ).
    pub chat_laid: crate::viewport::Heights,
    pub chat_keys: std::collections::BTreeMap<String, Vec<crate::viewport::ItemKey>>,
    /// A person-message jump waiting for its frame: its row's top comes from the next
    /// frame's height table, so even an unmeasured target is scrolled to correctly.
    pub chat_jump: Option<crate::viewport::Anchor>,
    pub rows_built: std::rc::Rc<std::cell::Cell<u64>>,
    /// The transcript's height and row count as the last frame left them: a frame where they
    /// moved (a row measured, a message arrived) follows the foot while following it.
    pub chat_total: f32,
    pub chat_rows: usize,
    /// How many times a frame has asked the window for another one (a measured row, a moved
    /// list, the composer's measure). The harness draws while this keeps moving, as the real
    /// window's platform does (261204-iS1F).
    pub frame_requests: std::rc::Rc<std::cell::Cell<u64>>,
    pub repaints: std::rc::Rc<std::cell::Cell<u64>>,
    /// The conversation as one document (selection and Copy's whole-transcript read), kept
    /// with the session and item count it was built for and the last item's identity: a tick
    /// re-reads it, and a frame where one item moved (a streaming reply) rebuilds that item
    /// alone (261204-iS1F).
    pub chat_doc: std::rc::Rc<std::cell::RefCell<Option<DocCache>>>,
    /// A field to focus once the sheet is on screen.
    pub focus_first_field: Option<FocusHandle>,
    /// The inline rename's field, focused on the next frame.
    pub rename_focus: Option<FocusHandle>,
    /// The chat block under the mouse (messages and tool rows report it).
    pub hover_block: Option<Block>,
    /// What was copied last, and when, so the Copy control says so for a moment.
    pub copied_flash: Option<(Source, i64)>,
    /// A stop to make by itself after a delay, with a message to send instead (screenshots).
    pub auto_stop: Option<(f64, Option<String>, i64)>,
    /// The single-line field of a session row's inline rename.
    pub session_field: Entity<TextField>,
    /// The focus-out listener of the open inline rename (saves when the field is left).
    pub rename_sub: Option<Subscription>,
    /// The sheet as last seen by dispatch: a change fills the fields.
    pub last_sheet: Option<Sheet>,
    /// The code block whose Copy control says "Copied", and when.
    pub code_copied: Option<(String, i64)>,
    /// The scroll handle of every table on screen, by its block key: made the first time the
    /// table is drawn and kept after, so a table keeps its place and the view can read how
    /// far it is scrolled (the shadow at its right edge). Interior mutability because the
    /// markdown is drawn from `&Shell`.
    pub table_scrolls: std::cell::RefCell<std::collections::BTreeMap<String, ScrollHandle>>,
    /// The session whose inline rename the field was filled for.
    pub rename_open_for: Option<String>,
    /// The session sidebar's focus, scroll, drag and selection bookkeeping.
    pub sidebar_focus: FocusHandle,
    pub sidebar_scroll: ScrollHandle,
    pub sidebar_drag: Option<(f32, f32)>,
    pub sidebar_scroll_pending: u8,
    /// The selected row's place among the sidebar list's children, for the keys' scrolling.
    pub sidebar_row_index: Option<usize>,
    /// The text filter of the Knowledge segment.
    pub knowledge_field: Entity<TextField>,
    /// The knowledge reader's scroll and focus: the middle pane takes the wheel and the
    /// keyboard while the reader is what the person is looking at.
    pub reader_scroll: ScrollHandle,
    pub reader_focus: FocusHandle,
    /// The search box's generation: a settle message from an older keystroke is ignored.
    pub knowledge_settle: u64,
    pub pictures: crate::ui::pictures::Pictures,
    pub previews: crate::ui::previews::Previews,
    pub file_data: std::collections::BTreeMap<(String, String), Vec<u8>>,
    pub copied_path: Option<(String, i64)>,
    /// Whether this window watches the event long poll. The window does (its start asks for
    /// the first poll); the real-event tests turn it off and ask for the polls they want, so a
    /// fake server that answers at once cannot spin the loop.
    pub watch_events: bool,
    /// The native layer of the chat's live pages (the host view and its webviews, macOS).
    pub live_native: crate::ui::live::Native,
    /// Where the live pages landed in the frame being drawn (each page's canvas reports).
    pub live_frames: crate::ui::live::Frames,
    /// The transcript's pages and what they may read, rebuilt when the transcript changes.
    pub live_pages: crate::ui::live::KeptPages,
    /// The pages' webviews as the last frame left them (in the host view or taken out for a
    /// cover): what `Sync::frame` brings in line with the reducer, natively where there are
    /// webviews and as the same decisions where there are none.
    pub live_slots: crate::ui::live::Slots,
    /// Whether the chat's live sync ran in the frame being drawn: cleared when the root view
    /// starts a frame, set by the chat's last canvas; when it is still clear at the root's last
    /// canvas the chat was not drawn, and that canvas takes every page off the window
    /// (`live::Away`) — otherwise a page stayed over the task, file or knowledge tab.
    pub live_ran: crate::ui::live::Ran,
    /// Where the "new messages" pill shows in the frame being drawn (its top in window
    /// space; cleared when the chat starts a frame, set by the pill's canvas): a live page,
    /// always above GPUI's content, is cut above it, as it is above the composer.
    pub live_pill: std::rc::Rc<std::cell::Cell<Option<f32>>>,
    /// The steering tray's keyboard focus: a press on a queued row takes it, so Alt+↑/↓,
    /// ⌫ and ↵ are the tray's while it is there.
    pub queue_focus: FocusHandle,
    /// The field a queued message is edited in (the one row that is being edited), filled
    /// and focused when the row opens.
    pub queue_field: Entity<TextField>,
    /// The queued id the edit field was filled for (`None`: no row is open).
    pub queue_edit_open: Option<u64>,
    /// The edit field to focus on the next frame.
    pub queue_edit_focus: Option<FocusHandle>,
    /// The window's height as the last frame saw it: the model and permission menus open
    /// upward from the composer's footer, so they are placed from the window's foot.
    pub viewport_h: f32,
    pub viewport_w: f32,
    pub menu_scroll: ScrollHandle,
    pub menu_shown: Option<TabMenu>,
    pub menu_scroll_pending: u8,
    /// Every effect the window ran, for the real-event tests to assert on (a `ui-tests` build).
    #[cfg(feature = "ui-tests")]
    pub effect_log: std::cell::RefCell<Vec<Effect>>,
    pub stack: Option<PathBuf>,
    pub starting: Option<starting::Starting>,
    pub quitting: bool,
    #[cfg(feature = "ui-tests")]
    pub quit_log: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
}

/// How far above the click a menu of the composer's footer ends: the chips are about 26 px
/// tall and the click lands in their middle, so the menu's foot sits just above the chip.
const MENU_ABOVE: f32 = 16.;
const MENU_TOP: f32 = 12.;
const MENU_SCROLL_FRAMES: u8 = 3;

impl Shell {
    /// Take one action. A running turn's stream deltas (its text and its thinking) are gathered
    /// first and reduced in one go (`flush_stream`), so a long answer costs a frame's worth of
    /// work and at most one notify per `STREAM_COALESCE_MS` rather than one redraw of the whole
    /// window per chunk; everything else — a tool starting or ending, a done, a steer, a person's
    /// keystroke — is reduced at once, after what was gathered before it, so the turn's order is
    /// kept (261204).
    pub fn dispatch(&mut self, action: Msg, cx: &mut Context<Self>) {
        if starting::waits_for_the_stack(self, &action) {
            return;
        }
        if crate::state::is_stream_delta(&action) {
            self.stream_pending.push(action);
            if !self.stream_flush_scheduled {
                // One timer per window, not per chunk: it closes the window when the window is
                // over, which is what tells the window to draw the text that gathered up after
                // the last frame it drew.
                self.stream_flush_scheduled = true;
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_millis(crate::state::STREAM_COALESCE_MS)).await;
                    this.update(cx, |app, cx| {
                        if app.flush_stream(cx) {
                            app.repaints.set(app.repaints.get() + 1);
                            cx.notify();
                        }
                    })
                    .ok();
                })
                .detach();
            }
            return;
        }
        // Anything else may depend on what the deltas said: they go in first (no notify of their
        // own; the action below asks for the one frame).
        self.flush_stream(cx);
        self.reduce_one(action, true, cx);
    }

    /// Reduce the stream deltas gathered so far, in order, without asking for a frame: whether
    /// there were any (the caller decides whether a frame is due — the coalescing timer does
    /// when the turn goes quiet, a frame that is being drawn already does not need to ask).
    pub fn flush_stream(&mut self, cx: &mut Context<Self>) -> bool {
        self.stream_flush_scheduled = false;
        if self.stream_pending.is_empty() {
            return false;
        }
        for delta in std::mem::take(&mut self.stream_pending) {
            self.reduce_one(delta, false, cx);
        }
        true
    }

    /// Reduce one action and run the effects it asks for, each off the window thread. `notify`
    /// is false when the caller asks for the frame itself (the deltas of one coalescing window,
    /// and a frame that is being drawn).
    fn reduce_one(&mut self, action: Msg, notify: bool, cx: &mut Context<Self>) {
        self.hooks(&action, cx);
        match &action {
            Msg::ToggleUsage(..) | Msg::ToggleEarlierSteps(..) | Msg::ToggleToolGroup(..) => self.chat_pin = CHAT_PIN_FRAMES,
            _ => {}
        }
        // Escape drops a text selection before it means anything else (a stop, a sheet).
        if matches!(action, Msg::Escape) {
            self.selection.borrow_mut().clear();
            self.detail_selection.borrow_mut().clear();
            self.md_selection.borrow_mut().clear();
        }
        // What a live page asked of the window and needs the view for: the chat scrolls by the
        // wheel the page could not take; a link that stays in the page is loaded there.
        match &action {
            Msg::LiveWheel(dy) => crate::ui::live::scroll_chat_by(self, *dy),
            Msg::LiveNavigate { key, url } => crate::ui::live::navigate(&self.live_native, key, url),
            _ => {}
        }
        let sync_threshold = matches!(&action, Msg::SettingsSection(SettingsSection::Bots) | Msg::SettingsLoaded(Ok(_)) | Msg::SettingsKept(Ok(_)) | Msg::ReopenAtSet);
        starting::first_load_answered(self, &action);
        for effect in reduce(&mut self.state, action) {
            #[cfg(feature = "ui-tests")]
            self.effect_log.borrow_mut().push(effect.clone());
            if let Some((path, script)) = crate::ui::viewer::script_for(&effect) {
                crate::ui::live::viewer_script(&self.live_native, &path, &script);
                continue;
            }
            if matches!(effect, Effect::PollEvents(_)) && !self.watch_events {
                continue;
            }
            // Every upload that goes out gets its thumbnail under its name (whatever route
            // asked for it: a paste, or the start arguments once the session is on screen).
            if self.after_effect(&effect, cx) {
                continue;
            }
            // The config as it is after this reduction: a save writes what just changed.
            let cfg = self.state.cfg.clone();
            let client = self.client.clone();
            let cfg_path = self.cfg_path.clone();
            let tx = self.tx.clone();
            cx.spawn(async move |this, cx| {
                let action = cx.background_executor().spawn(async move {
                    let mut sink = |a: Msg| {
                        let _ = tx.unbounded_send(a);
                    };
                    perform(&effect, &client, &cfg_path, &cfg, &mut sink)
                }).await;
                this.update(cx, |app, cx| app.dispatch(action, cx)).ok();
            }).detach();
        }
        if sync_threshold {
            cx.spawn(async move |this, cx| this.update(cx, |app, cx| app.sync_threshold_field(cx)).ok()).detach();
        }
        if self.state.quit == crate::state::Quit::Go {
            self.quit_now(cx);
        }
        starting::show_shell_once_loaded(self, cx);
        // A sheet that just opened (clicked, or from the start arguments) fills its fields.
        // A keystroke into one of them, or an offer added to the sheet already open, is the
        // same sheet: it must not fill them again (that would move the caret and, while the
        // field is the one being typed into, borrow it twice).
        let opened = self.last_sheet.as_ref().map(Sheet::key) != self.state.sheet.as_ref().map(Sheet::key);
        if opened && self.state.sheet.is_some() {
            self.prefill_sheet_fields(cx);
        }
        self.last_sheet = self.state.sheet.clone();
        if notify && !self.state.unchanged {
            self.repaints.set(self.repaints.get() + 1);
            cx.notify();
        }
    }

    pub(crate) fn send(&mut self, action: Msg, cx: &mut Context<Self>) {
        self.dispatch(action, cx);
    }

    pub fn selected_id(&self) -> String {
        self.state.selected_id().unwrap_or_default()
    }

    pub fn owns_stack(&mut self, cli: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.stack != cli {
            self.stack = cli;
            cx.notify();
        }
    }

    pub fn quit_requested(&mut self, cx: &mut Context<Self>) {
        if self.stack.is_none() {
            self.quit_now(cx);
            return;
        }
        self.send(Msg::QuitRequested, cx);
    }

    fn quit_now(&mut self, cx: &mut Context<Self>) {
        if self.quitting {
            return;
        }
        self.quitting = true;
        self.state.sheet = None;
        self.stop_starting();
        cx.notify();
        let cli = self.stack.clone();
        #[cfg(feature = "ui-tests")]
        let log = self.quit_log.clone();
        cx.spawn(async move |this, cx| {
            if let Some(cli) = cli {
                #[cfg(not(feature = "ui-tests"))]
                {
                    let program = cli.clone();
                    cx.background_executor().spawn(async move { crate::ui::stack::down(&program) }).await;
                }
                #[cfg(feature = "ui-tests")]
                {
                    let mut entry = String::from("down");
                    entry.push(' ');
                    entry.push_str(&cli.to_string_lossy());
                    log.borrow_mut().push(entry);
                }
            }
            #[cfg(feature = "ui-tests")]
            log.borrow_mut().push("quit".to_owned());
            this.update(cx, |_, cx| quit(cx)).ok();
        })
        .detach();
    }

    pub fn heights_for(&mut self, key: &str) -> std::rc::Rc<std::cell::RefCell<crate::viewport::Heights>> {
        self.chat_heights.entry(key.to_owned()).or_default().clone()
    }

    pub fn keys_for(&mut self, key: &str) -> &mut Vec<crate::viewport::ItemKey> {
        self.chat_keys.entry(key.to_owned()).or_default()
    }

    pub fn header_for(&mut self, key: &str) -> std::rc::Rc<std::cell::Cell<f32>> {
        self.chat_headers.entry(key.to_owned()).or_default().clone()
    }

    pub fn open_heights(&self) -> std::rc::Rc<std::cell::RefCell<crate::viewport::Heights>> {
        let key = self.state.chat_key(&self.state.selected_id().unwrap_or_default());
        key.and_then(|k| self.chat_heights.get(&k).cloned()).unwrap_or_default()
    }

    // ---- knowledge ---------------------------------------------------------------

    /// The search box changed: the list follows `knowledge::SETTLE_MS` after the last
    /// keystroke, not on every one (a later keystroke makes this one's timer a no-op).
    pub fn knowledge_typed(&mut self, text: String, cx: &mut Context<Self>) {
        self.dispatch(Msg::KnowledgeText(text.clone()), cx);
        self.knowledge_settle = self.knowledge_settle.wrapping_add(1);
        let settle = self.knowledge_settle;
        let wait = Duration::from_millis(crate::knowledge::SETTLE_MS);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |shell, cx| {
                if shell.knowledge_settle == settle {
                    shell.dispatch(Msg::KnowledgeTextSettled(text), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// A key in the knowledge reader: the scroll offset moves by a line, a page, or to an
    /// end, and stops at the top and the last line.
    pub fn reader_key(&mut self, key: crate::scroll::ReaderKey, cx: &mut Context<Self>) {
        let scroll = self.reader_scroll.clone();
        let offset = f32::from(scroll.offset().y);
        let max = f32::from(scroll.max_offset().height);
        let page = f32::from(scroll.bounds().size.height);
        let next = crate::scroll::reader_offset(offset, max, page, key);
        scroll.set_offset(point(px(0.), px(next)));
        cx.notify();
    }

    // ---- heading -------------------------------------------------------------

    fn render_heading(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let (visible, hidden) = self.state.visible_tabs();
        let selected = self.state.selected_id();
        let mut row = div().flex().items_center().h(px(40.)).flex_shrink_0().child(
            // The mark before the word.
            div().flex().items_center().gap_2().pl(px(14.)).pr(px(14.)).font_weight(FontWeight::BOLD).text_size(px(13.5)).text_color(t.text).child(img(crate::ui::assets::mark_image()).size(px(18.))).child(label(strings::t("app.name"), px_size(13.5), t.text)),
        );
        for p in &visible {
            let colour = hex(colour_hex(&self.state.cfg, &p.id));
            let on = selected.as_deref() == Some(p.id.as_str());
            let badge = self.state.needs_you(&p.id);
            let mark = self.state.tab_mark(&p.id);
            let id = p.id.clone();
            let name = p.name.clone();
            let drag = DragTab { id: id.clone(), name: name.clone(), colour };
            let id3 = p.id.clone();
            let id_for_probe = p.id.clone();
            let panel = t.panel;
            row = row.child(
                div()
                    .id(ElementId::Name(format!("tab-{}", p.id).into()))
                    .debug_selector(move || format!("ptab-{id_for_probe}"))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px(px(13.))
                    .border_b_2()
                    .border_color(if on { colour.into() } else { gpui::transparent_black() })
                    .text_color(if on { t.text } else { t.muted })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.send(Msg::SelectProject(id3.clone()), cx)))
                    .on_mouse_down(MouseButton::Right, {
                        let id1 = p.id.clone();
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| this.send(Msg::OpenMenu(TabMenu::Tab { project: id1.clone(), x: e.position.x.into(), y: e.position.y.into() }), cx))
                    })
                    .on_drag(drag, |drag: &DragTab, _, _, cx| cx.new(|_| TabGhost { name: drag.name.clone(), colour: drag.colour }))
                    .drag_over::<DragTab>(move |style, _, _, _| style.bg(fade(panel, 0.7)))
                    .on_drop(cx.listener(move |this, drag: &DragTab, _, cx| this.send(Msg::ReorderTab { from: drag.id.clone(), to: id.clone() }, cx)))
                    .hover(|s| s.bg(t.panel))
                    .child(div().size(px(8.)).rounded_sm().bg(colour))
                    .child(label(name, px_size(13.5), if on { t.text } else { t.muted }))
                    // One steady mark: muted while work runs, the accent while the project waits for
                    // the user. Neither changes between frames.
                    .children(match mark {
                        TabMark::Quiet => None,
                        TabMark::Working => Some(run_dot(t.muted)),
                        TabMark::Waiting => Some(run_dot(t.accent)),
                    })
                    .children(needs_badge(badge, &t)),
            );
        }
        if !hidden.is_empty() {
            let sum = self.state.hidden_badge_sum();
            row = row.child(
                div()
                    .id("more-tabs")
                    .flex()
                    .items_center()
                    .gap_1()
                    .px(px(13.))
                    .text_color(t.muted)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        let x: f32 = window.mouse_position().x.into();
                        let y: f32 = window.mouse_position().y.into();
                        this.send(Msg::OpenMenu(TabMenu::More { x, y }), cx)
                    }))
                    .child(label(strings::t("tab.more"), px_size(13.), t.muted))
                    .child(label("▾", px_size(10.), t.muted))
                    .children(needs_badge(sum, &t)),
            );
        }
        row = row.child(
            div()
                .id("add-tab")
                .flex()
                .items_center()
                .justify_center()
                // Wide enough for the plus; with the words, as wide as they are.
                .when(self.state.projects.is_empty(), |d| d.px_3())
                .when(!self.state.projects.is_empty(), |d| d.w(px(32.)))
                .h_full()
                .text_color(t.muted)
                .cursor_pointer()
                .hover(|s| s.bg(t.panel))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.send(Msg::OpenSheet(Sheet::AddProject { path: String::new(), error: None, offer: None }), cx)))
                .tooltip(|_, cx| parts::tip(strings::t("tab.add"), cx))
                // With no project yet the affordance says its name; later it is a plus.
                .child(if self.state.projects.is_empty() {
                    label(strings::t("tab.add"), px_size(13.), t.accent).into_any_element()
                } else {
                    label("+", px_size(16.), t.muted).into_any_element()
                }),
        );
        row = row.children(self.state.auto_approve_mark().then(|| {
            let mark = parts::tag(strings::t("settings.auto_approve_mark"), t.warn, &t).debug_selector(|| "auto-approve-mark".to_owned());
            div().flex_1().flex().justify_end().items_center().pr(px(14.)).child(mark)
        }));
        let height = px(40.);
        div().flex_shrink_0().border_b_1().border_color(t.line).child(row).h(height)
    }

    // ---- centre ----------------------------------------------------------------

    fn render_centre_tabs(&self, project: &str, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        // The chat is not a tab any more: it shows when no task or file tab is open (or
        // when a session is picked in the sidebar). The strip is drawn only when there is
        // a closable tab; otherwise the chat starts at the top of the centre pane.
        let tabs: Vec<CentreTab> = self.state.tabs_of(project).into_iter().skip(1).collect();
        if tabs.is_empty() {
            return div().into_any_element();
        }
        let active = self.state.active_of(project).key();
        let mut row = div().flex().items_center().h(px(32.)).px_2().gap_1().border_b_1().border_color(t.line).flex_shrink_0();
        for tab in tabs {
            let key = tab.key();
            let on = key == active;
            let title = match &tab {
                CentreTab::Chat => unreachable!(), /* the chat is skipped above */
                CentreTab::Task(id) => self.state.task(id).map(|x| x.title.clone()).unwrap_or_else(|| id.clone()),
                CentreTab::File { path, .. } | CentreTab::Viewer { path } => path.rsplit('/').next().unwrap_or(path).to_owned(),
                CentreTab::Knowledge { title, .. } => title.clone(),
            };
            // GPUI 0.2.2 cuts a clipped label without an ellipsis: the title is cut here, with one.
            let title = crate::sidebar::fit_title(&title, 308.);
            let p = project.to_owned();
            let p2 = project.to_owned();
            let k2 = key.clone();
            let k3 = key.clone();
            let key_for_probe = key.clone();
            let cell = div()
                .id(ElementId::Name(format!("ctab-{}", key).into()))
                .debug_selector(move || format!("ctab-{key_for_probe}"))
                .flex()
                .items_center()
                .gap_1()
                .px(px(10.))
                .py_1()
                .rounded_md()
                .bg(if on { t.panel } else { t.bg })
                .cursor_pointer()
                .max_w(px(260.))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| click_tab(this, &p, &k2, window, cx)))
                .text_ellipsis()
                .child(label(title, px(12.5), if on { t.text } else { t.muted }));
            // The close control stops the click: the same click would otherwise reach the
            // cell's own on_click, which opens the tab again right after it was closed.
            let cell = cell.child(
                div()
                    .id(ElementId::Name(format!("close-{}", key).into()))
                    .debug_selector(move || format!("close-{}", key))
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(18.))
                    .h(px(18.))
                    .flex_shrink_0()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_color(t.muted)
                    .hover(|s| s.bg(t.panel))
                    .tooltip(|_, cx| parts::tip(strings::t("centre.close_tab"), cx))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.send(Msg::CloseTab(p2.clone(), k3.clone()), cx)
                    }))
                    .child(label("×", px(13.), t.muted)),
            );
            row = row.child(cell);
        }
        row.into_any_element()
    }

    fn render_centre(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let project = self.selected_id();
        let active = self.state.active_of(&project);
        // First run: no project is registered, so no chat. The pane explains and offers the folder.
        if self.state.projects.is_empty() {
            return div().flex_1().min_w_0().flex().flex_col().child(self.render_centre_tabs(&project, cx)).child(first_run(self, cx)).into_any_element();
        }
        div().flex_1().min_w_0().flex().flex_col().child(self.render_centre_tabs(&project, cx)).child(match active {
            CentreTab::Chat => chat::render(self, &project, window, cx).into_any_element(),
            CentreTab::Task(id) => {
                // The task screen takes the keyboard when it is opened (or when another task
                // tab is): its four panes are `⌘1`–`⌘4`. A click elsewhere keeps the focus
                // elsewhere until the person comes back to another tab.
                let key = CentreTab::Task(id.clone());
                if self.centre_focused_for.as_ref() != Some(&key) {
                    self.centre_focused_for = Some(key);
                    window.focus(&self.centre_focus);
                }
                let focus = self.centre_focus.clone();
                div()
                    .size_full()
                    .track_focus(&focus)
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, window, _| window.focus(&this.centre_focus)))
                    .child(task_tab::render(self, &project, &id, window, cx))
                    .into_any_element()
            }
            CentreTab::File { repo, path } => rail::render_file_tab(self, &project, &repo, &path, window, cx).into_any_element(),
            CentreTab::Viewer { path } => viewer::render_tab(self, &path, window, cx),
            CentreTab::Knowledge { repo, path, title } => knowledge::render_tab(self, &project, &repo, &path, &title, window, cx).into_any_element(),
        }).into_any_element()
    }

    // ---- session sidebar -------------------------------------------------------

    /// The sidebar on the left of the chat pane, between the heading and the chat, with
    /// the edge that sets its width. With no project the pane explains itself instead of
    /// the chat, and the sidebar still shows (New session says why it is off).
    fn render_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let w = self.state.sidebar_width();
        let project = self.selected_id();
        div()
            .debug_selector(|| "session-sidebar".to_owned())
            .flex()
            .flex_shrink_0()
            .h_full()
            .border_r_1()
            .border_color(t.line)
            .child(div().w(px(w)).flex_shrink_0().h_full().overflow_hidden().child(sidebar::render(self, &project, cx)))
            .child(sidebar::grip(self, window, cx))
            .into_any_element()
    }

    /// While dragging the sidebar's edge: the width follows the mouse, clamped by the reducer.
    pub(crate) fn sidebar_move(&mut self, x: f32, window_w: f32, cx: &mut Context<Self>) {
        if let Some((x0, w0)) = self.sidebar_drag {
            let w = crate::sidebar::dragged_width(x0, w0, x);
            if (w - self.state.sidebar_width()).abs() >= 0.5 {
                self.dispatch(Msg::SidebarResize(w, window_w), cx);
            }
        }
    }

    /// A key in the sidebar: reduce it; the row now selected is scrolled into view.
    pub fn sidebar_key(&mut self, key: SidebarKey, cx: &mut Context<Self>) {
        self.dispatch(Msg::SidebarKey(key), cx);
        self.sidebar_scroll_pending = self.sidebar_scroll_pending.max(1);
    }

    // ---- overlays --------------------------------------------------------------

    fn render_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(menu) = self.menu_ref() else {
            self.menu_shown = None;
            self.menu_scroll_pending = 0;
            return None;
        };
        if self.menu_shown.as_ref() != Some(&menu) {
            self.menu_shown = Some(menu.clone());
            self.menu_scroll_pending = MENU_SCROLL_FRAMES;
        }
        let into_view = self.menu_scroll_pending > 0;
        if into_view {
            self.menu_scroll_pending -= 1;
            self.frame_requests.set(self.frame_requests.get() + 1);
            window.request_animation_frame();
        }
        let t = self.theme;
        let (project, x, y) = match menu {
            TabMenu::Tab { project, x, y } => (project, x, y),
            TabMenu::More { x, y } => return Some(self.render_more_menu(x, y, cx).into_any_element()),
            TabMenu::Session { project, id, x, y } => return Some(self.render_session_menu(&project, &id, x, y, cx).into_any_element()),
            TabMenu::Task { project, id, x, y } => return Some(self.render_task_menu(&project, &id, x, y, cx).into_any_element()),
            TabMenu::Model { x, y } => return Some(self.render_model_menu(x, y, into_view, cx).into_any_element()),
            TabMenu::Permission { x, y } => return Some(self.render_permission_menu(x, y, into_view, cx).into_any_element()),
            TabMenu::SessionList { project, x, y } => return Some(self.render_session_list(&project, x, y, cx).into_any_element()),
        };
        let p = self.state.project(&project)?;
        let file = p.project.get("file").and_then(|v| v.as_str()).map(str::to_owned).unwrap_or_else(|| p.name.clone());
        let repos = p.repositories();
        let repos_line = if repos.is_empty() { strings::t("tab.menu.repositories_none").to_owned() } else { repos.join(" · ") };
        let pid = project.clone();
        let pid2 = project.clone();
        let pid3 = project.clone();
        // The project file as the files API names it: relative to the repository it lives in.
        let file_abs = p.project.get("file").and_then(|v| v.as_str()).map(str::to_owned).unwrap_or_default();
        let file_path = p.repositories().iter().find_map(|r| {
            let in_repo = format!("{}/{}", p.workspace.trim_end_matches('/'), r);
            file_abs.strip_prefix(&in_repo).map(|x| x.trim_start_matches('/').to_owned()).map(|x| (r.clone(), x))
        });
        Some(deferred(
            // One deferred layer holds the backdrop and the popup: a deferred inside a
            // deferred trips GPUI's "cannot call defer_draw during deferred drawing".
            div().absolute().inset_0().on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.send(Msg::CloseMenu, cx))).on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| this.send(Msg::CloseMenu, cx))).child(
                    div()
                        .absolute()
                        .left(px(x))
                        .top(px(y + 4.))
                        .min_w(px(260.))
                        .p_1()
                        .rounded_lg()
                        .border_1()
                        .border_color(t.line)
                        .bg(t.bg)
                        .shadow_lg()
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .flex()
                        .flex_col()
                        .child(menu_item(strings::t("tab.menu.project_file"), Some(file.clone()), &t, cx, move |this, _: &ClickEvent, _, cx| {
                            this.send(Msg::CloseMenu, cx);
                            if let Some((repo, path)) = file_path.clone() {
                                this.send(Msg::OpenTab(pid.clone(), CentreTab::File { repo, path }), cx)
                            }
                        }))
                        .child(menu_item(strings::t("tab.menu.repositories"), Some(repos_line), &t, cx, move |this, _: &ClickEvent, _, cx| {
                            this.send(Msg::CloseMenu, cx);
                            this.send(Msg::SelectProject(pid2.clone()), cx);
                            this.send(Msg::ShowRail(RailTab::Files), cx);
                        }))
                        .child(
                            menu_row(strings::t("tab.menu.remove_project").to_owned(), &t, cx, move |this, _: &ClickEvent, _, cx| {
                                this.send(Msg::CloseMenu, cx);
                                this.send(Msg::OpenSheet(Sheet::RemoveProject { project: pid3.clone(), force: false, error: None }), cx);
                            })
                            .debug_selector(|| "tab-menu-remove".to_owned()),
                        ),
            ),
        ).into_any_element())
    }

    fn menu_ref(&self) -> Option<TabMenu> {
        self.state.menu.clone()
    }

    /// The hidden projects, each one line with its badge.
    fn render_more_menu(&self, x: f32, y: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let (_, hidden) = self.state.visible_tabs();
        let items: Vec<Project> = hidden;
        let mut popup = div().absolute().left(px(x)).top(px(y + 4.)).min_w(px(220.)).p_1().rounded_lg().border_1().border_color(t.line).bg(t.bg).shadow_lg().occlude().flex().flex_col().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for p in items {
            let badge = self.state.needs_you(&p.id);
            let colour = hex(colour_hex(&self.state.cfg, &p.id));
            let id = p.id.clone();
            popup = popup.child(
                menu_row(p.name.clone(), &t, cx, move |this, _: &ClickEvent, _, cx| {
                    this.send(Msg::CloseMenu, cx);
                    this.send(Msg::SelectProject(id.clone()), cx);
                })
                .child(div().size(px(8.)).rounded_sm().bg(colour))
                .children(needs_badge(badge, &t)),
            );
        }
        // One deferred layer holds the backdrop and the popup (see render_menu).
        deferred(div().absolute().inset_0().on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.send(Msg::CloseMenu, cx))).child(popup))
    }

    /// The model dropdown: the models the open session may use, the current one marked; a
    /// click sets it from the next turn. It belongs to the composer's footer now, so it opens
    /// upward from its chip: its foot sits just above the chip, inside the window.
    fn render_model_menu(&self, x: f32, y: f32, into_view: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let project = self.selected_id();
        let chat = self.state.chat(&project);
        let choices = models::choices(&chat.models_available, &self.state.models, chat.model.as_deref());
        let current = chat.model.clone();
        let mut list = div().flex().flex_col();
        let empty = choices.is_empty();
        let mut chosen = None;
        let mut rows = 0usize;
        for m in choices {
            let on = current.as_deref() == Some(m.id.as_str());
            if on {
                chosen = Some(rows);
            }
            rows += 1;
            let id2 = m.id.clone();
            // A model that sees images carries a small mark after its name.
            list = list.child(menu_row(m.id.clone(), &t, cx, move |this, _: &ClickEvent, _, cx| {
                this.send(Msg::CloseMenu, cx);
                let sid = this.state.chat(&this.selected_id()).session_id.unwrap_or_default();
                this.send(Msg::SetModel(sid, id2.clone()), cx);
            }).children(m.vision.then(|| vision_mark(&t))).child(div().ml_auto()).children(on.then(|| label("✓", px(12.), t.accent))));
        }
        let list = if empty { list.child(div().px_3().py_2().child(muted(strings::t("model.unavailable"), &t))) } else { list };
        // One deferred layer: the backdrop and the popup are both positioned in it (a
        // deferred inside a deferred trips GPUI's "defer_draw during deferred drawing").
        deferred(
            div().absolute().inset_0().on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.send(Msg::CloseMenu, cx))).child(
                self.upward_popup("model-popup", x, y, 220., chosen, into_view, list),
            ),
        )
    }

    /// The permission dropdown of the composer's footer: the session's three permissions,
    /// the current one marked; a click sets it from the next turn. Full access asks first,
    /// the first time in a session (the state opens the sheet instead of calling). It opens
    /// upward from its chip, as the model menu does.
    fn render_permission_menu(&self, x: f32, y: f32, into_view: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let project = self.selected_id();
        let chat = self.state.chat(&project);
        let current = chat.permission.clone();
        let mut list = div().flex().flex_col();
        let mut chosen_row = None;
        let mut rows = 0usize;
        for permission in crate::permission::SESSION_PERMISSIONS {
            let on = current.as_deref() == Some(*permission);
            if on {
                chosen_row = Some(rows);
            }
            rows += 1;
            let full = *permission == crate::permission::FULL_ACCESS;
            let chosen = permission.to_string();
            let selector = format!("permission-option-{permission}");
            list = list.child(
                menu_row(crate::permission::word(permission).to_owned(), &t, cx, move |this, _: &ClickEvent, _, cx| {
                    this.send(Msg::CloseMenu, cx);
                    let sid = this.state.chat(&this.selected_id()).session_id.unwrap_or_default();
                    this.send(Msg::SetPermission(sid, chosen.clone()), cx);
                })
                .debug_selector(move || selector.clone())
                .children(full.then(|| label(format!("· {}", strings::t("permission.detail.full-access")), px(11.), t.warn)))
                .child(div().ml_auto()).children(on.then(|| label("✓", px(12.), t.accent))),
            );
        }
        // One deferred layer: the backdrop and the popup are both positioned in it (a
        // deferred inside a deferred trips GPUI's "defer_draw during deferred drawing").
        deferred(
            div().absolute().inset_0().on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.send(Msg::CloseMenu, cx))).child(
                self.upward_popup("permission-popup", x, y, 200., chosen_row, into_view, list),
            ),
        )
    }

    fn upward_popup(&self, selector: &'static str, x: f32, y: f32, min_w: f32, chosen: Option<usize>, into_view: bool, list: Div) -> Div {
        let t = self.theme;
        let room = (y - MENU_ABOVE - MENU_TOP).max(0.);
        if into_view {
            if let Some(i) = chosen {
                self.menu_scroll.scroll_to_item(i);
            }
        }
        let list = list
            .id(ElementId::Name(SharedString::from(format!("{selector}-list"))))
            .debug_selector(move || format!("{selector}-list"))
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.menu_scroll);
        div()
            .debug_selector(move || selector.to_owned())
            .absolute()
            .left(px(x))
            .bottom(px((self.viewport_h - y + MENU_ABOVE).max(0.)))
            .min_w(px(min_w))
            .max_h(px(room))
            .flex()
            .flex_col()
            .p_1()
            .rounded_lg()
            .border_1()
            .border_color(t.line)
            .bg(t.bg)
            .shadow_lg()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(list)
    }

    /// The sessions dropdown of the chat header: the project's sessions as rows (a click
    /// opens, a double-click renames inline), New session at the bottom of the list and
    /// End session, quiet, at the very bottom (asks first).
    fn render_session_list(&mut self, project: &str, x: f32, y: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let chat = self.state.chat(project);
        let rows = crate::ui::sessions::rows_of(self, project, &chat);
        let p = project.to_owned();
        let p2 = project.to_owned();
        let mut popup = div().absolute().left(px(x)).top(px(y + 4.)).min_w(px(320.)).max_w(px(420.)).p_1().rounded_lg().border_1().border_color(t.line).bg(t.bg).shadow_lg().occlude().flex().flex_col().gap(px(1.)).on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for r in &rows {
            popup = popup.child(crate::ui::sessions::row(self, project, r, &chat, &t, cx, true));
        }
        popup = popup
            .child(div().h(px(1.)).bg(t.line).my_1())
            .child(menu_row(strings::t("chat.new_session").to_owned(), &t, cx, move |this, _: &ClickEvent, _, cx| {
                this.send(Msg::CloseMenu, cx);
                let p = this.selected_id();
                crate::ui::sessions::new_session(this, &p, cx);
            }));
        if chat.session_id.is_some() {
            let sid = chat.session_id.clone().unwrap_or_default();
            popup = popup.child(
                div().id("menu-end-session").flex().items_center().gap_2().px_3().py_2().rounded_md().cursor_pointer().text_color(t.muted).hover(|s| s.bg(t.panel))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.send(Msg::CloseMenu, cx);
                        this.send(Msg::OpenSheet(Sheet::ConfirmEnd { id: sid.clone() }), cx);
                    }))
                    .child(label(strings::t("chat.end_session"), px(13.), t.muted)),
            );
        }
        let _ = p2;
        // One deferred layer holds the backdrop and the popup (see render_menu). While a
        // title is being renamed the backdrop does not close the list.
        deferred(
            div().absolute().inset_0().on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                if this.state.editing_of(&p).is_none() {
                    this.send(Msg::CloseMenu, cx);
                }
            })).child(popup),
        )
    }

    fn render_session_menu(&self, project: &str, id: &str, x: f32, y: f32, cx: &mut Context<Shell>) -> impl IntoElement {
        let t = self.theme;
        let (p, i) = (project.to_owned(), id.to_owned());
        let ended = self.state.sessions.get(project).is_some_and(|ss| ss.iter().any(|s| s.id == id && s.ended));
        let mut list = div().flex().flex_col();
        for item in crate::sessionlist::menu_items(ended) {
            let (p, i) = (p.clone(), i.clone());
            list = list.child(match item {
                SessionMenuItem::Rename => menu_row(strings::t("session.rename").to_owned(), &t, cx, move |this, _: &ClickEvent, window, cx| {
                    this.send(Msg::CloseMenu, cx);
                    this.start_rename(&p, &i, window, cx);
                }),
                SessionMenuItem::End => menu_row(strings::t("chat.end_session").to_owned(), &t, cx, move |this, _: &ClickEvent, _, cx| {
                    this.send(Msg::CloseMenu, cx);
                    this.send(Msg::OpenSheet(Sheet::ConfirmEnd { id: i.clone() }), cx);
                }),
                SessionMenuItem::Delete => menu_row(strings::t("session.delete").to_owned(), &t, cx, move |this, _: &ClickEvent, _, cx| {
                    this.send(Msg::CloseMenu, cx);
                    this.send(Msg::OpenSheet(Sheet::ConfirmDelete { id: i.clone() }), cx);
                }),
            });
        }
        let chat = self.state.chat(project);
        let busy = |s: &crate::model::Session| s.busy || self.state.reopening.contains(id) || (self.state.chat_open.get(project).is_some_and(|open| open == id) && chat.streaming);
        if self.state.sessions.get(project).and_then(|ss| ss.iter().find(|s| s.id == id)).and_then(crate::bot::goal_to_clear).is_some() {
            let (p, i) = (p.clone(), i.clone());
            list = list.child(menu_row(strings::t("bot.clear_goal").to_owned(), &t, cx, move |this, _: &ClickEvent, _, cx| {
                this.send(Msg::CloseMenu, cx);
                this.send(Msg::ClearGoal(p.clone(), i.clone()), cx);
            }));
        }
        if let Some(r) = self.state.sessions.get(project).and_then(|ss| ss.iter().find(|s| s.id == id)).and_then(|s| crate::settings::reopen(crate::bot::name_of(s).is_some(), s.ended, busy(s))) {
            let word = if self.state.reopening.contains(id) { strings::t("bot.reopening") } else { strings::t("bot.reopen") };
            list = list.child(if r.enabled {
                menu_row(word.to_owned(), &t, cx, move |this, _: &ClickEvent, _, cx| {
                    this.send(Msg::CloseMenu, cx);
                    this.send(Msg::ReopenSession(i.clone()), cx);
                })
            } else {
                div().id("menu-Reopen").flex().items_center().gap_2().px_3().py_2().rounded_md().opacity(0.5).child(label(word, px(13.), t.muted))
            });
        }
        deferred(
            div().absolute().inset_0().on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.send(Msg::CloseMenu, cx))).child(
                div().absolute().left(px(x)).top(px(y + 4.)).min_w(px(180.)).p_1().rounded_lg().border_1().border_color(t.line).bg(t.bg).shadow_lg().occlude().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(list),
            ),
        )
    }

    /// The task page's menu: whose task it is, which bot may take it, and the way back. It
    /// lists the project's bots and nothing else; a person's task has no Take back.
    fn render_task_menu(&self, project: &str, id: &str, x: f32, y: f32, cx: &mut Context<Shell>) -> impl IntoElement {
        let t = self.theme;
        let task = self.state.task(id);
        let owner = task.as_ref().and_then(crate::bot::owner).map(str::to_owned);
        let bots = self.state.bots_of(project).to_vec();
        let looks = self.state.bot_looks(project);
        let mut list = div().flex().flex_col();
        if self.state.owner_change == Some(false) {
            list = list.child(div().px_3().py_2().child(muted(strings::t("bot.owner_unsupported"), &t)));
        } else {
            if bots.is_empty() {
                list = list.child(div().px_3().py_2().child(muted(strings::t("bot.no_bots"), &t)));
            } else {
                list = list.child(div().px_3().py_1().child(label(strings::t("bot.hand_to"), px(12.), t.muted)));
                for b in bots {
                    let name = b.name.clone();
                    let chosen = name.clone();
                    let task_id = id.to_owned();
                    let selector = format!("task-hand-{name}");
                    let look = looks.get(&name).copied().unwrap_or_else(|| botlook::of_name(&name));
                    list = list.child(
                        menu_content(format!("menu-{name}"), kit::bot_named(look, strings::tf("bot.mark_name", &[("name", &name)]), kit::TYPE_BODY, &t), &t, cx, move |this, _: &ClickEvent, _, cx| {
                            this.send(Msg::CloseMenu, cx);
                            this.send(Msg::AssignTask(task_id.clone(), Some(chosen.clone())), cx);
                        })
                        .debug_selector(move || selector.clone()),
                    );
                }
            }
            if owner.is_some() {
                let task_id = id.to_owned();
                list = list.child(
                    menu_row(strings::t("bot.take_back").to_owned(), &t, cx, move |this, _: &ClickEvent, _, cx| {
                        this.send(Msg::CloseMenu, cx);
                        this.send(Msg::AssignTask(task_id.clone(), None), cx);
                    })
                    .debug_selector(|| "task-take-back".to_owned()),
                );
            }
        }
        deferred(
            div().absolute().inset_0().on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.send(Msg::CloseMenu, cx))).child(
                div().absolute().left(px(x)).top(px(y + 4.)).min_w(px(220.)).p_1().rounded_lg().border_1().border_color(t.line).bg(t.bg).shadow_lg().occlude().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(list),
            ),
        )
    }

    fn render_notice(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let t = self.theme;
        let n = self.state.notice.clone()?;
        Some(deferred(div().absolute().bottom(px(24.)).left_0().right_0().flex().justify_center().px_6().child(
            div().debug_selector(|| "app-notice".to_owned()).flex().items_center().gap_3().px_4().py_2().max_w(px(720.)).min_w_0().rounded_lg().border_1().border_color(t.line).bg(t.panel).text_color(t.text).text_size(px(13.)).shadow_lg().child(label(n.text, px_size(13.), t.text).min_w_0().flex_1().whitespace_normal()).child(
                div().id("notice-dismiss").debug_selector(|| "notice-dismiss".to_owned()).flex_shrink_0().cursor_pointer().on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.send(Msg::DismissNotice, cx))).child(label(strings::t("notice.dismiss"), px_size(12.), t.muted)),
            ),
        )))
    }

    /// The divider between the centre and the rail: a 12 px hit area with a hairline in its
    /// middle, highlighted on hover and while dragged; the width changes live and is stored
    /// when the drag ends; a double-click resets it.
    ///
    /// The move and up listeners are registered *while painting*, whenever a drag is on.
    /// `Window::on_mouse_event` adds to the next frame's listener list, and that list is
    /// cleared at the next paint (`window.rs:3421`, "the listener will be cleared when the
    /// next frame is rendered"), so a listener added from inside the mouse-down handler lived
    /// for at most one frame and never saw the moves or the mouse-up: the drag did nothing
    /// and the highlight stuck. Registered at paint they are in place before every event.
    fn render_rail_grip(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let dragging = self.rail_drag.is_some();
        // The window-level move and up listeners belong to the paint phase (`Window` says so
        // and debug builds enforce it); a canvas under the grip is where a view can reach it.
        // They are in place for every frame a drag is on, so the moves and the release arrive
        // even when the pointer has left the 12 px grip.
        let weak = cx.weak_entity();
        let weak_up = cx.weak_entity();
        div()
            .id("rail-grip")
            .debug_selector(|| "rail-grip".to_owned())
            .w(px(12.))
            .flex_shrink_0()
            .h_full()
            .flex()
            .justify_center()
            .group("rail-grip")
            .cursor(CursorStyle::ResizeLeftRight)
            .tooltip(|_, cx| parts::tip(strings::t("rail.grip"), cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if e.click_count >= 2 {
                        this.rail_drag = None;
                        this.send(Msg::RailReset, cx);
                        return;
                    }
                    this.rail_drag = Some((e.position.x.into(), this.state.rail_width()));
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(1.))
                    .h_full()
                    .bg(if dragging { t.accent } else { t.line })
                    .group_hover("rail-grip", |s| s.bg(t.accent)),
            )
            .child(canvas(
                |_, _, _| (),
                move |_, _, window, _cx| {
                    if !dragging {
                        return;
                    }
                    window.set_window_cursor_style(CursorStyle::ResizeLeftRight);
                    let weak = weak.clone();
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture {
                            weak.update(cx, |this, cx| this.rail_move(ev.position.x.into(), f32::from(window.viewport_size().width), cx)).ok();
                        }
                    });
                    let weak = weak_up.clone();
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, _window, cx| {
                        if phase == DispatchPhase::Capture {
                            weak.update(cx, |this, cx| {
                                if this.rail_drag.take().is_some() {
                                    this.send(Msg::RailDragEnd, cx);
                                }
                                cx.notify();
                            }).ok();
                        }
                    });
                },
            ))
            .into_any_element()
    }
}

impl Shell {
    /// While dragging: the width follows the mouse, clamped by the reducer.
    fn rail_move(&mut self, x: f32, window_w: f32, cx: &mut Context<Self>) {
        if let Some((x0, w0)) = self.rail_drag {
            let w = railgrip::dragged_width(x0, w0, x);
            if (w - self.state.rail_width()).abs() >= 0.5 {
                self.dispatch(Msg::RailResize(w, window_w), cx);
            }
        }
    }
}

fn px_size(v: f32) -> Pixels {
    px(v)
}

/// The first-run pane: what a project is, and the way to choose one.
fn first_run(app: &mut Shell, cx: &mut Context<Shell>) -> AnyElement {
    let t = app.theme;
    div().flex_1().min_h_0().flex().flex_col().items_center().justify_center().gap_3().px_8()
        .child(label(strings::t("first.title"), px_size(16.), t.text).font_weight(FontWeight::SEMIBOLD))
        .child(label(strings::t("first.what"), px_size(13.), t.muted).whitespace_normal().text_center())
        .child(label(strings::t("first.hint"), px_size(12.5), t.muted))
        .child(primary(strings::t("add.choose"), &t).mt_2().on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.send(Msg::OpenSheet(Sheet::AddProject { path: String::new(), error: None, offer: None }), cx))))
        .into_any_element()
}

impl Shell {
    /// Open the inline rename on a session row: the current name in the field, the field
    /// focused, and a focus-out listener that saves when the field is left.
    pub fn start_rename(&mut self, project: &str, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.row_title(project, id);
        self.state.chat_session_mut(id).editing = Some((id.to_owned(), name.clone()));
        self.session_field.update(cx, |f, cx| f.set_text(&name, cx));
        let handle = self.session_field.read(cx).focus_handle.clone();
        let i = id.to_owned();
        self.rename_sub = Some(cx.on_focus_out(&handle, window, move |this, _, _, cx| {
            let editing = this.state.editing_any().cloned();
            if let Some((eid, _)) = editing.filter(|(eid, _)| *eid == i) {
                let text = this.session_field.read(cx).text();
                if text.trim().is_empty() {
                    this.send(Msg::EditSession(None, None), cx);
                } else {
                    this.send(Msg::RenameSession(eid, text), cx);
                }
            }
        }));
        self.rename_focus = Some(handle);
        cx.notify();
    }

    /// A session row's title as drawn.
    fn row_title(&self, project: &str, id: &str) -> String {
        let roles = self.state.selected_project().map(|p| p.roles()).unwrap_or_default();
        let sessions = self.state.sessions.get(project).cloned().unwrap_or_default();
        let chat = self.state.chat(project);
        sessionlist::rows(&sessions, chat.session_id.as_deref(), None, &self.state.cfg, &roles).into_iter().find(|r| r.id == id).map(|r| r.title).unwrap_or_default()
    }

    /// Enter in the inline rename: save the text.
    pub fn rename_submit(&mut self, project: &str, id: &str, text: &str, cx: &mut Context<Self>) {
        let _ = project;
        self.send(Msg::RenameSession(id.to_owned(), text.to_owned()), cx);
    }

    /// Escape in the inline rename: cancel.
    pub fn rename_cancel(&mut self, project: &str, _id: &str, cx: &mut Context<Self>) {
        self.send(Msg::EditSession(None, None), cx);
        let _ = project;
    }
}

/// The mark of a model that sees images, with the words as its tooltip.
pub fn vision_mark(t: &Theme) -> Stateful<Div> {
    div().id("vision-mark").ml_2().px_1().rounded_md().bg(t.tint(t.ok, 0.14)).text_size(px(10.5)).font_weight(FontWeight::MEDIUM).text_color(t.ok).tooltip(|_, cx| parts::tip(strings::t("model.sees_images"), cx)).child(label(strings::t("model.vision_short"), px(10.5), t.ok))
}

/// One row of a menu: the caller adds the click and any trailing marks.
pub fn menu_row(title: String, t: &Theme, cx: &mut Context<Shell>, on_click: impl Fn(&mut Shell, &ClickEvent, &mut Window, &mut Context<Shell>) + 'static) -> Stateful<Div> {
    menu_content(format!("menu-{title}"), label(title, px(13.), t.text), t, cx, on_click)
}

pub fn menu_content(selector: String, content: impl IntoElement, t: &Theme, cx: &mut Context<Shell>, on_click: impl Fn(&mut Shell, &ClickEvent, &mut Window, &mut Context<Shell>) + 'static) -> Stateful<Div> {
    div().id(ElementId::Name(SharedString::from(selector.clone()))).debug_selector(move || selector.clone()).flex().items_center().gap_2().px_3().py_2().rounded_md().cursor_pointer().hover(move |s| s.bg(t.panel)).on_click(cx.listener(on_click)).child(content)
}

fn menu_item(title: &str, detail: Option<String>, t: &Theme, cx: &mut Context<Shell>, on_click: impl Fn(&mut Shell, &ClickEvent, &mut Window, &mut Context<Shell>) + 'static) -> Stateful<Div> {
    menu_row(title.to_owned(), t, cx, on_click).children(detail.map(|d| mono(d).text_color(t.muted)))
}

/// The tab a centre strip's key names, when it is a knowledge reader.
pub fn tab_of_key(key: &str) -> Option<CentreTab> {
    let (repo, path) = tab_key_knowledge(key)?;
    Some(CentreTab::Knowledge { repo, path, title: String::new() })
}

fn click_tab(this: &mut Shell, p: &str, key: &str, window: &mut Window, cx: &mut Context<Shell>) {
    if let Some(tab) = tab_of_key(key) {
        let reader = matches!(tab, CentreTab::Knowledge { .. });
        this.send(Msg::OpenTab(p.to_owned(), tab), cx);
        if reader {
            // The reader is what the person is looking at now: the keys scroll it.
            window.focus(&this.reader_focus);
        }
        return;
    }
    let tab = key.strip_prefix("task:").map(|id| CentreTab::Task(id.to_owned())).or_else(|| crate::ui::viewer::tab_of_key(key)).unwrap_or_else(|| match key.strip_prefix("file:") {
        Some(rest) => CentreTab::File { repo: rest.split_once(':').map(|(r, _)| r).unwrap_or(rest).to_owned(), path: rest.split_once(':').map(|(_, p)| p).unwrap_or_default().to_owned() },
        None => CentreTab::Chat,
    });
    this.send(Msg::OpenTab(p.to_owned(), tab), cx);
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A frame is being drawn: the stream deltas gathered since the last one go in now, so the
        // text on screen is as new as the window knows, and the frame that was asked for anyway
        // does not have to be asked for again (`flush_stream`; the coalescing timer asks for the
        // frame when the turn goes quiet).
        self.flush_stream(cx);
        self.frames_drawn.set(self.frames_drawn.get() + 1);
        self.rows_built.set(0);
        // Follow the system (every frame) unless the person chose an appearance in Settings;
        // the one palette paints the whole window, sheets included.
        self.pictures.set_scale(window.scale_factor());
        let system_dark = matches!(cx.window_appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark);
        let choice = self.state.cfg.appearance_override.unwrap_or(self.state.cfg.appearance);
        self.theme = if crate::model::dark_appearance(choice, system_dark) { Theme::dark() } else { Theme::light() };
        // An inline rename opened without a click (the start arguments): fill and focus its field.
        if let Some((id, mut text)) = self.state.editing_of(&self.selected_id()).cloned() {
            if self.rename_open_for.as_deref() != Some(id.as_str()) {
                // Opened without a click: the row's current name goes in.
                if text.is_empty() {
                    text = self.row_title(&self.selected_id(), &id);
                    self.state.chat_session_mut(&id).editing = Some((id.clone(), text.clone()));
                }
                self.rename_open_for = Some(id);
                self.session_field.update(cx, |f, cx| f.set_text(&text, cx));
                self.rename_focus = Some(self.session_field.read(cx).focus_handle.clone());
            }
        } else {
            self.rename_open_for = None;
        }
        if let Some(handle) = self.rename_focus.take() {
            window.focus(&handle);
        }
        // A new frame: whether the chat draws its live sync in it is what its own canvas says.
        self.live_ran.set(false);
        // Esc in a live page: the composer takes the focus back (the native side gave the
        // keyboard to GPUI's view when the page said so).
        if self.state.live.focus_composer {
            self.state.live.focus_composer = false;
            let handle = self.chat_field.read(cx).focus_handle.clone();
            window.focus(&handle);
        }
        let t = self.theme;
        let rail_w = self.state.rail_width();
        let project = self.selected_id();
        // The menus of the composer's footer open upward: they are placed from the window's
        // foot, so the frame records how tall the window is.
        self.viewport_h = f32::from(window.viewport_size().height);
        self.viewport_w = f32::from(window.viewport_size().width);
        div()
            .key_context("Shell")
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .text_color(t.text)
            .font_family(".AppleSystemUIFont")
            .text_size(px(14.))
            .on_action(cx.listener(|this, _: &CloseCentreTab, _, cx| this.send(Msg::CloseActiveTab, cx)))
            .on_action(cx.listener(|this, _: &Escape, _, cx| this.send(Msg::Escape, cx)))
            .on_action(cx.listener(|this, _: &CopyText, _, cx| copy_now(this, cx)))
            .on_action(cx.listener(|this, _: &SelectText, _, cx| {
                select_text(this, cx);
            }))
            .on_action(cx.listener(|this, _: &Select1, _, cx| select_n(this, 0, cx)))
            .on_action(cx.listener(|this, _: &Select2, _, cx| select_n(this, 1, cx)))
            .on_action(cx.listener(|this, _: &Select3, _, cx| select_n(this, 2, cx)))
            .on_action(cx.listener(|this, _: &Select4, _, cx| select_n(this, 3, cx)))
            .on_action(cx.listener(|this, _: &Select5, _, cx| select_n(this, 4, cx)))
            .on_action(cx.listener(|this, _: &Select6, _, cx| select_n(this, 5, cx)))
            .on_action(cx.listener(|this, _: &Select7, _, cx| select_n(this, 6, cx)))
            .on_action(cx.listener(|this, _: &Select8, _, cx| select_n(this, 7, cx)))
            .on_action(cx.listener(|this, _: &Select9, _, cx| select_n(this, 8, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                if this.state.menu.take().is_some() {
                    cx.notify();
                }
            }))
            .child(self.render_heading(cx))
            // Before the first project: only the centre, with the one thing to do. The session
            // sidebar and the rail would be three empty panels around it.
            .child(if starting::shown(self) {
                starting::body(self, cx)
            } else if project.is_empty() {
                div().flex_1().min_h_0().flex().child(self.render_centre(window, cx)).into_any_element()
            } else {
                div().flex_1().min_h_0().flex().child(self.render_sidebar(window, cx)).child(div().flex_1().min_w_0().flex().child(self.render_centre(window, cx)).child(self.render_rail_grip(window, cx))).child(div().w(px(rail_w)).flex_shrink_0().h_full().border_l_1().border_color(t.line).overflow_hidden().child(rail::render(self, &project, window, cx))).into_any_element()
            })
            .children(self.render_menu(window, cx))
            .children(sheets::render(self, cx))
            .children(self.render_notice(cx))
            // The frame's last word on the live pages: when the chat was not drawn in this frame
            // (another centre tab, no project), its sync did not run, so every page's webview is
            // taken off the window here — the same decision the chat's sync makes for a page that
            // is no longer live. Nothing native may stay above whatever the centre shows now.
            .child({
                let away = crate::ui::live::Away { ran: self.live_ran.clone(), slots: self.live_slots.clone(), native: self.live_native.clone() };
                canvas(|_, _, _| (), move |_, _, _, _| away.frame()).absolute().size_0()
            })
            .child(self.pictures_release(cx))
    }
}

fn select_n(this: &mut Shell, n: usize, cx: &mut Context<Shell>) {
    // A task tab on screen gives `⌘1`–`⌘4` to its four panes; every other screen keeps them
    // for the project tabs, as before.
    if let CentreTab::Task(id) = this.state.active_of(&this.selected_id()) {
        if let Some(pane) = crate::taskpane::TaskPane::from_index(n) {
            this.send(Msg::SelectTaskTab(id, pane), cx);
            return;
        }
    }
    let (visible, hidden) = this.state.visible_tabs();
    let id = visible.get(n).or_else(|| hidden.get(n.saturating_sub(visible.len()))).map(|p| p.id.clone());
    if let Some(id) = id {
        this.send(Msg::SelectProject(id), cx);
    }
}

