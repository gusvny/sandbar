//! The real-event harness: the application's own root view in a GPUI test window, against a
//! fake control plane, with input a test can drive.
//!
//! Nothing here touches the host's screen. The window is GPUI's test window (no GPU, no real
//! window); `VisualTestContext` hands the platform input to it exactly as a real one would:
//! `simulate_input` types, `simulate_keystrokes` presses keys, `simulate_click` / the mouse
//! events click and drag, `ScrollWheelEvent` scrolls, `simulate_resize` resizes.
//!
//! Reading the rendered tree:
//! - `bounds(id)` is the element's window-space bounds, from its `.debug_selector(id)` (GPUI
//!   records it in the rendered frame; `ui` names the elements the tests click or measure).
//! - `painted()` draws exactly one frame and returns every piece of text it painted with its
//!   bounds, in paint order (`ui::record`; it records nothing unless a test turns it on).
//!   `texts`, `text_bounds`, `has_text` and `text_snapshot` read through it. Text a scroll or
//!   a clip put out of view is painted too, at bounds outside the box that holds it: a test
//!   that asks what a person sees compares those bounds with that box's.
//!
//! Events: the window's own start asks for the first poll of the event stream (the production
//! path: `Msg::Start` -> `Effect::PollEvents` -> `GET /v1/events`), and the harness then stops
//! watching so that the fake's at-once answers cannot spin the loop; a test asks for later
//! polls with `poll_events` (the same `perform` the window runs for `Effect::PollEvents`) or
//! feeds `Msg::Tick` itself, which is the path the poll feeds.

use std::ops::Deref;
use std::path::PathBuf;

use gpui::*;
use sandbar_ui_core::fixtures::{self, Fake};

use crate::model::UiConfig;
use crate::state::{perform, Effect, Msg, Wants};
use crate::ui::app::{self, Shell};
use crate::ui::record::{self, PaintedText};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Drawn {
    pub frames: u64,
    pub rows: u64,
}

const SETTLE_ROUNDS: usize = 64;

#[cfg(target_os = "macos")]
fn thread_cpu_ms() -> f64 {
    #[repr(C)]
    #[derive(Default)]
    struct TimeValue {
        seconds: i32,
        microseconds: i32,
    }
    #[repr(C)]
    struct BasicInfo {
        user: TimeValue,
        system: TimeValue,
        percent_cpu: i32,
        base_priority: i32,
        cur_priority: i32,
        run_state: i32,
        flags: i32,
        sleep_time: i32,
    }
    extern "C" {
        fn mach_thread_self() -> u32;
        fn thread_info(target: u32, flavor: i32, info: *mut i32, count: *mut u32) -> i32;
    }
    const THREAD_BASIC_INFO: i32 = 3;
    const THREAD_BASIC_INFO_COUNT: u32 = 10;
    thread_local! {
        static THREAD: u32 = unsafe { mach_thread_self() };
    }
    let mut info = BasicInfo { user: TimeValue::default(), system: TimeValue::default(), percent_cpu: 0, base_priority: 0, cur_priority: 0, run_state: 0, flags: 0, sleep_time: 0 };
    let mut count = THREAD_BASIC_INFO_COUNT;
    let rc = THREAD.with(|thread| unsafe { thread_info(*thread, THREAD_BASIC_INFO, &mut info as *mut BasicInfo as *mut i32, &mut count) });
    if rc != 0 {
        return 0.;
    }
    let us = |t: &TimeValue| f64::from(t.seconds) * 1e6 + f64::from(t.microseconds);
    (us(&info.user) + us(&info.system)) / 1e3
}

#[cfg(not(target_os = "macos"))]
fn thread_cpu_ms() -> f64 {
    0.
}

pub struct Harness {
    cx: &'static mut VisualTestContext,
    pub shell: Entity<Shell>,
    pub fake: Fake,
    cfg_path: PathBuf,
    /// The marks of the frame `painted` drew last (see `mark_bounds`).
    marks: Vec<record::Mark>,
}

impl Harness {
    /// Open the real window at `width` × `height`, against the fake control plane, and let
    /// the first load finish (projects, tasks, sessions, status, and the start's event poll).
    pub fn open(cx: &mut TestAppContext, name: &str, width: f32, height: f32) -> Harness {
        Self::open_with(cx, name, width, height, |_| {})
    }

    /// Open the window as `open` does, with start arguments (the `--project` and `--session`
    /// a screenshot launch gives): the project is selected and the session is on screen.
    pub fn open_with(cx: &mut TestAppContext, name: &str, width: f32, height: f32, args: impl FnOnce(&mut Wants)) -> Harness {
        let fake = Fake::start();
        Self::open_again(cx, name, width, height, fake, args)
    }

    pub fn reopen(cx: &mut TestAppContext, name: &str, width: f32, height: f32, fake: Fake, args: impl FnOnce(&mut Wants)) -> Harness {
        Self::open_again(cx, name, width, height, fake, args)
    }

    pub fn open_starting(cx: &mut TestAppContext, name: &str, width: f32, height: f32, fake: Fake, cli: PathBuf) -> Harness {
        Self::open_inner(cx, name, width, height, fake, |_| {}, Some(cli))
    }

    pub fn open_again(cx: &mut TestAppContext, name: &str, width: f32, height: f32, fake: Fake, args: impl FnOnce(&mut Wants)) -> Harness {
        Self::open_inner(cx, name, width, height, fake, args, None)
    }

    fn open_inner(cx: &mut TestAppContext, name: &str, width: f32, height: f32, fake: Fake, args: impl FnOnce(&mut Wants), start: Option<PathBuf>) -> Harness {
        fixtures::hold_now_ms(Some(chrono::Utc::now().timestamp_millis()));
        let cfg_path = std::env::temp_dir().join(format!("sandbar-ui-events-{name}.json"));
        let _ = std::fs::remove_file(&cfg_path);
        let cfg = UiConfig::default();
        cx.update(|cx| {
            app::bind_keys(cx);
            crate::ui::input::bind_keys(cx);
        });
        let mut wants = Wants { project: None, session: None, task: None, rail: None, say: None, draft: None, file: None, changed_only: false, menu: None, sheet: None, add_path: None, add_offer: None, rename: false, knowledge: None, paste: None, close: None };
        args(&mut wants);
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(width), px(height)));
        let (window, shell, rx) = cx.update(|cx| app::open(cx, fake.api(), cfg_path.clone(), &cfg, wants, None, false, bounds, true));
        let cx = VisualTestContext::from_window(*window.deref(), cx).into_mut();
        let mut harness = Harness { cx, shell, fake, cfg_path, marks: Vec::new() };
        let shell = harness.shell.clone();
        harness.cx.update(|_, cx| app::bind_quit(cx, shell.clone()));
        if let Some(cli) = start {
            harness.shell.update(harness.cx, |shell, cx| {
                shell.owns_stack(Some(cli), cx);
                shell.start_stack(false, cx);
            });
        }
        // Watching is on while the window starts, so its start asks for the first event poll
        // exactly as the running window does; then watching goes off before the executor runs
        // anything, so the one answer the fake gives cannot start an unending loop.
        harness.cx.update(|_, cx| app::wire(cx, shell, rx, false));
        harness.shell.update(harness.cx, |shell, _| shell.watch_events = false);
        harness.pump();
        harness
    }

    /// Run everything ready (effects, the channel, renders) and draw until nothing is left.
    pub fn pump(&mut self) {
        self.settle();
    }

    pub fn drain(&mut self) -> Drawn {
        self.settle()
    }

    fn settle(&mut self) -> Drawn {
        let mut drawn = Drawn::default();
        for _ in 0..SETTLE_ROUNDS {
            let mut ran = self.run_ready();
            let asked_before = self.shell.update(self.cx, |shell, _| shell.frame_requests.get());
            self.draw();
            drawn.frames += 1;
            drawn.rows += self.shell.update(self.cx, |shell, _| shell.rows_built.get());
            // A frame that asked the window for another one gets it, as the running window's
            // platform gives it: a row measured, a list that moved (261204-iS1F).
            let asked = self.shell.update(self.cx, |shell, _| shell.frame_requests.get()) > asked_before;
            ran |= self.run_ready();
            if !ran && !asked {
                break;
            }
        }
        drawn
    }

    fn run_ready(&mut self) -> bool {
        let mut ran = false;
        while self.cx.executor().tick() {
            ran = true;
        }
        ran
    }

    pub fn cpu_ms(&self) -> f64 {
        thread_cpu_ms()
    }

    fn frames_asked(&mut self) -> (u64, u64) {
        self.shell.update(self.cx, |shell, _| (shell.repaints.get(), shell.frame_requests.get()))
    }

    pub fn drain_asked(&mut self) -> Drawn {
        let seen = self.frames_asked();
        self.drain_from(seen)
    }

    fn drain_from(&mut self, mut seen: (u64, u64)) -> Drawn {
        let mut drawn = Drawn::default();
        for _ in 0..64 {
            self.cx.run_until_parked();
            let asked = self.shell.update(self.cx, |shell, _| (shell.repaints.get(), shell.frame_requests.get()));
            if asked == seen {
                break;
            }
            seen = asked;
            self.draw();
            drawn.frames += 1;
            drawn.rows += self.shell.update(self.cx, |shell, _| shell.rows_built.get());
        }
        drawn
    }

    pub fn dispatch_asked(&mut self, msg: Msg) -> Drawn {
        let seen = self.frames_asked();
        self.shell.update(self.cx, |shell, cx| shell.dispatch(msg, cx));
        self.drain_from(seen)
    }

    pub fn tick_asked(&mut self) -> Drawn {
        self.dispatch_asked(Msg::Tick)
    }

    pub fn advance_asked(&mut self, ms: u64) -> Drawn {
        let seen = self.frames_asked();
        self.pass_time(ms);
        self.drain_from(seen)
    }

    fn pass_time(&mut self, ms: u64) {
        let now = fixtures::held_now_ms().unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
        fixtures::hold_now_ms(Some(now + ms as i64));
        self.cx.executor().advance_clock(std::time::Duration::from_millis(ms));
    }

    /// Draw one frame. A draw is what a view needs before its bounds exist.
    pub fn draw(&mut self) {
        self.cx.update(|window, cx| {
            window.draw(cx).clear();
        });
    }

    /// The shell's state, as a test reads what the model kept.
    pub fn read<R>(&mut self, f: impl FnOnce(&Shell) -> R) -> R {
        self.shell.update(self.cx, |shell, _| f(shell))
    }

    pub fn with_window<R>(&mut self, f: impl FnOnce(&mut Window, &mut gpui::App) -> R) -> R {
        self.cx.update(|window, cx| f(window, cx))
    }

    pub fn dispatch(&mut self, msg: Msg) -> Drawn {
        self.shell.update(self.cx, |shell, cx| shell.dispatch(msg, cx));
        self.drain()
    }

    /// Give the window a message without drawing a frame after it: what a turn's stream does
    /// when its chunks arrive faster than frames (they are gathered by the window, 261204).
    pub fn send(&mut self, msg: Msg) {
        self.shell.update(self.cx, |shell, cx| shell.dispatch(msg, cx));
    }

    /// One refresh: what the window's timer sends every `REFRESH_EVERY` seconds.
    pub fn tick(&mut self) -> Drawn {
        self.dispatch(Msg::Tick)
    }

    pub fn advance(&mut self, ms: u64) -> Drawn {
        self.pass_time(ms);
        self.drain()
    }


    /// One event poll, run the way the window runs it: the same `perform` the window calls for
    /// `Effect::PollEvents` (its start asks for the first one), against the fake control plane,
    /// and then the message it returns goes through the window. The continuous loop stays off
    /// here (a fake that answers at once would spin it), so a test asks for the polls it wants.
    pub fn poll_events(&mut self) {
        let since = self.read(|s| s.state.since);
        self.perform_effect(Effect::PollEvents(since));
    }

    /// Run one effect the way the window runs it (the same `perform`, against the fake control
    /// plane) and hand its message to the view: how a test asks again for something the window
    /// asked for at start (the hand-over probe, a project's bots) after the fake changed.
    pub fn perform_effect(&mut self, effect: Effect) {
        let (client, cfg, cfg_path) = self.read(|s| (s.client.clone(), s.state.cfg.clone(), s.cfg_path.clone()));
        let mut sink = |_m: Msg| {};
        let msg = perform(&effect, &client, &cfg_path, &cfg, &mut sink);
        self.dispatch(msg);
    }

    /// The window size the view is laid out at.
    pub fn resize(&mut self, width: f32, height: f32) {
        self.cx.simulate_resize(size(px(width), px(height)));
        self.pump();
    }

    // ---- the rendered tree -------------------------------------------------

    /// The bounds of the element named by `.debug_selector(id)`. The selector must be
    /// `'static` to GPUI's own accessor; the harness leaks the name (once per lookup), which a
    /// test binary can afford.
    pub fn bounds(&mut self, id: &str) -> Bounds<Pixels> {
        self.bounds_or_none(id).unwrap_or_else(|| panic!("no element with id {id:?} was drawn"))
    }

    /// The bounds of the element named `id`, or `None` when the frame did not draw one: the
    /// way a test asks whether a pane is there without panicking.
    pub fn bounds_or_none(&mut self, id: &str) -> Option<Bounds<Pixels>> {
        let selector: &'static str = Box::leak(id.to_owned().into_boxed_str());
        self.cx.debug_bounds(selector)
    }

    /// Where the frame drew the mark `name` (`ui::record::mark`), or `None` when it did
    /// not: unlike a debug selector, a mark is only reported by a frame that drew it, so a
    /// view that draws something only sometimes can be asked both ways. Draws one frame.
    pub fn mark_bounds(&mut self, name: &str) -> Option<Bounds<Pixels>> {
        self.painted();
        self.marks.iter().find(|m| m.name == name).map(|m| m.bounds)
    }

    pub fn painted_marks(&mut self, name: &str) -> Vec<record::Mark> {
        self.painted();
        self.marks.iter().filter(|m| m.name == name).cloned().collect()
    }

    /// What the window last put on the clipboard (the test platform keeps it in memory).
    pub fn clipboard_text(&mut self) -> Option<String> {
        self.cx.update(|_, cx| cx.read_from_clipboard()).and_then(|item| item.text())
    }

    /// Every piece of text the next frame paints, with its bounds, in paint order. A column
    /// scrolled or clipped out of view is painted too, at bounds outside its box: compare
    /// with that box's bounds to tell what a person can see.
    pub fn painted(&mut self) -> Vec<PaintedText> {
        self.cx.update(|window, cx| {
            record::begin();
            window.draw(cx).clear();
            self.marks = record::take_marks();
            record::end()
        })
    }

    /// The painted text, trimmed, empty lines dropped.
    pub fn texts(&mut self) -> Vec<String> {
        self.painted().into_iter().filter_map(|p| {
            let t = p.text.trim().to_owned();
            (!t.is_empty()).then_some(t)
        }).collect()
    }

    /// The painted text inside the element named `id`, in paint order, trimmed, empty lines
    /// dropped. Reads one region: the task screen's actions are read here, never across the
    /// whole window where the rail's waiting rows repeat the task view's Continue/Approve.
    pub fn texts_within(&mut self, id: &str) -> Vec<String> {
        let area = self.bounds(id);
        self.painted().into_iter().filter_map(|p| {
            let inside = p.bounds.top() >= area.top() - px(1.) && p.bounds.bottom() <= area.bottom() + px(1.)
                && p.bounds.left() >= area.left() - px(1.) && p.bounds.right() <= area.right() + px(1.);
            let t = p.text.trim().to_owned();
            (inside && !t.is_empty()).then_some(t)
        }).collect()
    }

    /// The bounds of the first painted text that contains `needle`.
    pub fn text_bounds(&mut self, needle: &str) -> Option<Bounds<Pixels>> {
        self.painted().into_iter().find(|p| p.text.contains(needle)).map(|p| p.bounds)
    }

    /// The bounds of every painted text that contains `needle`, in paint order.
    pub fn text_bounds_all(&mut self, needle: &str) -> Vec<Bounds<Pixels>> {
        self.painted().into_iter().filter(|p| p.text.contains(needle)).map(|p| p.bounds).collect()
    }

    /// Whether the next frame paints text containing `needle`.
    pub fn has_text(&mut self, needle: &str) -> bool {
        self.painted().iter().any(|p| p.text.contains(needle))
    }

    /// A snapshot of what the frame painted: one line per piece, `x,y wxh: text`.
    pub fn text_snapshot(&mut self) -> String {
        self.painted().into_iter().map(|p| {
            format!("{:.0},{:.0} {:.0}x{:.0}: {}", p.bounds.origin.x, p.bounds.origin.y, p.bounds.size.width, p.bounds.size.height, p.text)
        }).collect::<Vec<_>>().join("\n")
    }

    // ---- input -------------------------------------------------------------

    /// Click the centre of the element named `id` (the click the host makes).
    pub fn click(&mut self, id: &str) {
        let b = self.bounds(id);
        self.click_at(b.center());
    }

    /// Click a window point with the left button and no modifiers.
    pub fn click_at(&mut self, at: Point<Pixels>) {
        self.cx.simulate_mouse_move(at, None, Modifiers::none());
        self.cx.simulate_click(at, Modifiers::none());
        self.pump();
    }

    pub fn double_click_at(&mut self, at: Point<Pixels>) {
        self.cx.simulate_mouse_move(at, None, Modifiers::none());
        self.cx.simulate_event(MouseDownEvent { position: at, modifiers: Modifiers::none(), button: MouseButton::Left, click_count: 1, first_mouse: false });
        self.cx.simulate_event(MouseUpEvent { position: at, modifiers: Modifiers::none(), button: MouseButton::Left, click_count: 1 });
        self.cx.simulate_event(MouseDownEvent { position: at, modifiers: Modifiers::none(), button: MouseButton::Left, click_count: 2, first_mouse: false });
        self.cx.simulate_event(MouseUpEvent { position: at, modifiers: Modifiers::none(), button: MouseButton::Left, click_count: 2 });
        self.pump();
    }

    /// Right-click the centre of the element named `id` (the menu a project tab opens).
    pub fn right_click(&mut self, id: &str) {
        let b = self.bounds(id);
        let at = b.center();
        self.cx.simulate_mouse_move(at, None, Modifiers::none());
        self.cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        self.cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
        self.pump();
    }

    /// Move the mouse to a window point.
    pub fn mouse_move(&mut self, at: Point<Pixels>) {
        self.cx.simulate_mouse_move(at, None, Modifiers::none());
        self.settle();
    }

    /// Press the left button at a window point and let the frame the press caused paint (a
    /// drag listener is registered while painting, so the press must see a frame before the
    /// moves and the release can reach it).
    pub fn mouse_down(&mut self, at: Point<Pixels>) {
        self.cx.simulate_mouse_move(at, None, Modifiers::none());
        self.cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        self.pump();
    }

    /// Release the left button at a window point.
    pub fn mouse_up(&mut self, at: Point<Pixels>) {
        self.cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        self.pump();
    }

    /// Drag from one window point to another with the left button: press, move (a few steps,
    /// as a mouse does), release.
    pub fn drag(&mut self, from: Point<Pixels>, to: Point<Pixels>) {
        self.mouse_down(from);
        for step in 1..=4 {
            let t = step as f32 / 4.0;
            let at = point(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
            self.cx.simulate_mouse_move(at, Some(MouseButton::Left), Modifiers::none());
            self.pump();
        }
        self.mouse_up(to);
    }

    /// `ticks` wheel ticks of `lines` lines each, downwards (the way the platform reports a
    /// wheel turned away from the person), with the mouse over `at`.
    pub fn wheel(&mut self, at: Point<Pixels>, ticks: usize, lines: f32) {
        self.cx.simulate_mouse_move(at, None, Modifiers::none());
        self.pump();
        for _ in 0..ticks {
            self.cx.simulate_event(ScrollWheelEvent { position: at, delta: ScrollDelta::Lines(point(0., -lines)), modifiers: Modifiers::none(), touch_phase: TouchPhase::Moved });
        }
        self.pump();
    }

    /// `ticks` wheel ticks of `lines` lines each, upwards (the way the platform reports a
    /// wheel turned towards the person), with the mouse over `at`.
    pub fn wheel_up(&mut self, at: Point<Pixels>, ticks: usize, lines: f32) {
        self.cx.simulate_mouse_move(at, None, Modifiers::none());
        self.pump();
        for _ in 0..ticks {
            self.cx.simulate_event(ScrollWheelEvent { position: at, delta: ScrollDelta::Lines(point(0., lines)), modifiers: Modifiers::none(), touch_phase: TouchPhase::Moved });
        }
        self.pump();
    }

    pub fn wheel_pixels(&mut self, at: Point<Pixels>, dy: f32) {
        self.cx.simulate_mouse_move(at, None, Modifiers::none());
        self.pump();
        self.cx.simulate_event(ScrollWheelEvent { position: at, delta: ScrollDelta::Pixels(point(px(0.), px(dy))), modifiers: Modifiers::none(), touch_phase: TouchPhase::Moved });
        self.pump();
    }

    /// `ticks` wheel ticks of `lines` lines each towards the right (the way the platform
    /// reports shift-wheel or a trackpad's sideways swipe), with the mouse over `at`.
    pub fn wheel_x(&mut self, at: Point<Pixels>, ticks: usize, lines: f32) {
        self.cx.simulate_mouse_move(at, None, Modifiers::none());
        self.pump();
        for _ in 0..ticks {
            self.cx.simulate_event(ScrollWheelEvent { position: at, delta: ScrollDelta::Lines(point(-lines, 0.)), modifiers: Modifiers::none(), touch_phase: TouchPhase::Moved });
        }
        self.pump();
    }

    /// Every effect the window ran, in order (a `ui-tests` build keeps them): what a click
    /// asked for that would leave the window (opening the browser, say) is asserted here.
    pub fn effects(&mut self) -> Vec<Effect> {
        self.cx.update(|_, cx| self.shell.read_with(cx, |shell, _| shell.effect_log.borrow().clone()))
    }

    /// The width of `text` set in the window's own face at `size` px: what a measure in
    /// characters means in pixels (the text system the window lays out with).
    pub fn text_width(&mut self, text: &str, size: f32) -> Pixels {
        self.cx.update(|window, _| {
            let font = font(".AppleSystemUIFont");
            let run = TextRun { len: text.len(), font, color: black(), background_color: None, underline: None, strikethrough: None };
            window.text_system().shape_line(text.to_owned().into(), px(size), &[run], None).width
        })
    }

    /// Type text into the focused field.
    pub fn type_text(&mut self, text: &str) {
        self.cx.simulate_input(text);
        self.pump();
    }

    /// Type into the focused field and draw exactly the one frame that shows it: the frame a
    /// keystroke costs, without the follow-up frames a settle may draw.
    pub fn type_one(&mut self, text: &str) {
        self.cx.simulate_input(text);
        self.draw();
    }

    /// The test platform's clock: the executor's `now`, the clock every timer in this window
    /// runs on (the measurement tests time a frame with it, 261204-iS1F).
    pub fn now(&mut self) -> std::time::Instant {
        self.cx.update(|_, cx| cx.background_executor().now())
    }

    /// Press keys, space separated as `simulate_keystrokes` takes them (`shift-enter`, `enter`).
    pub fn keys(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
        self.pump();
    }

    pub fn owns_stack(&mut self, cli: std::path::PathBuf) {
        self.shell.update(self.cx, |shell, cx| shell.owns_stack(Some(cli), cx));
        self.pump();
    }

    pub fn close_window(&mut self) -> bool {
        let closed = self.cx.simulate_close();
        self.pump();
        closed
    }

    pub fn quit_log(&mut self) -> Vec<String> {
        self.shell.update(self.cx, |shell, _| shell.quit_log.borrow().clone())
    }

    pub fn dispatch_app_action<A: gpui::Action>(&mut self, action: A) {
        self.cx.update(|_, cx| cx.dispatch_action(&action));
        self.pump();
    }

    pub fn bindings_for(&mut self, action: &dyn gpui::Action) -> Vec<gpui::KeybindingKeystroke> {
        self.cx.update(|_, cx| {
            let keymap = cx.key_bindings();
            let keymap = keymap.borrow();
            keymap.bindings_for_action(action).flat_map(|b| b.keystrokes().iter().cloned().collect::<Vec<_>>()).collect()
        })
    }

    // ---- the config the window writes --------------------------------------

    /// The config as the window last wrote it (the width a drag stored, say).
    pub fn cfg(&self) -> UiConfig {
        std::fs::read_to_string(&self.cfg_path).map(|t| UiConfig::parse(&t)).unwrap_or_default()
    }

    pub fn cfg_path(&self) -> &std::path::Path {
        &self.cfg_path
    }

    pub fn set_picture_budget(&mut self, cap: usize) {
        self.shell.update(self.cx, |shell, _| shell.pictures.set_cap(cap));
    }

    pub fn set_preview_home(&mut self, home: std::path::PathBuf) {
        self.shell.update(self.cx, |shell, _| shell.previews.home = home);
    }

    pub fn preview_runs(&mut self) -> u64 {
        self.read(|shell| shell.previews.runs)
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        fixtures::hold_now_ms(None);
        let _ = std::fs::remove_file(&self.cfg_path);
    }
}
