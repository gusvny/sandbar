//! The Chat tab: a plain session with a role of the project. Stored messages, live text
//! deltas, tool rows, Stop, and landing the session's changes as a task.

use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::ui::record;
use crate::composer::{self, ChatMode};
use crate::models;
use crate::copy::{Block, Source, ToolPart};
use crate::model::{Project, StreamEvent};
use crate::scroll::{Follow, ListMove, MessageJump, ScrollIntent, person_message, scroll_intent};
use crate::state::*;
use crate::strings;
use crate::ui::sessions;
use crate::tasklist;
use crate::toolrow::{is_job_row, is_open_row, opened_task, row_object, tool_groups, group_rows, turn_status, OpenedTask, ToolGroup, ToolPhase};
use crate::turn::{Phase, last_turn_was_stopped};
use crate::ui::app::{Shell, select_text, QueueUp, QueueDown, QueueDelete, QueueEdit, ChatPrevious, ChatNext};
use std::rc::Rc;
use std::sync::atomic::*;
use crate::ui::input::Submit;
use crate::ui::parts::*;
use crate::ui::markdown::PROSE_MEASURE;
use crate::ui::theme::Theme;
use crate::ui::kit::{self, SPACE_1, SPACE_2, SPACE_3, TYPE_SMALL};
use crate::viewport::Anchor;

pub mod attachments;
mod transcript;

use self::transcript::items;

pub fn render(app: &mut Shell, project: &str, window: &mut Window, cx: &mut Context<Shell>) -> AnyElement {
    let t = app.theme;
    let chat = app.state.chat(project);
    let p = app.state.selected_project().cloned();
    let _ = StreamEvent::Session(String::new());
    let body = match composer::chat_mode(&chat) {
        // No session open: one sentence and a New session button, no conversation, no composer.
        ChatMode::Empty => empty_state(app, project, &p, &t, cx).into_any_element(),
        // Ended: the pane is the empty state again (the host's word, 261203); nothing to send to.
        ChatMode::Ended => empty_state(app, project, &p, &t, cx),
        // A conversation: the transcript fills the pane above the composer band; the band is
        // a surface of its own below the scroll area, so no message is ever behind it.
        ChatMode::Conversation => items(app, project, &chat, &t, window, cx),
    };
    // The chat pane is as wide as the middle pane (what the sidebar and the rail leave); the
    // column in it starts after the sidebar's gutter and grows with the pane up to a maximum.
    div().debug_selector(|| "chat-pane".to_owned()).size_full().flex().flex_col().min_h_0().child(top_bar(app, project, &chat, &p, &t, cx)).child(body).into_any_element()
}

/// The gutter between the sidebar and the chat column: the column starts here, at the
/// pane's left, however wide the pane is (it used to be centred, which left a huge empty
/// margin on the left of a wide window).
pub const GUTTER_LEFT: f32 = 32.;
/// The gutter on the pane's right: at least the room a block's Copy control takes to the
/// right of its text when the column is narrower than the measure, so it is never clipped.
pub const GUTTER_RIGHT: f32 = 64.;
pub const WHEN_COL: Pixels = px(190.);
/// The strip of the right gutter the transcript keeps for a scrollbar, whatever its content
/// does. It is reserved inside `GUTTER_RIGHT` (which no text reaches: the column ends before
/// it), so the column is exactly as wide as it was and the reservation costs nothing a person
/// sees. Reserving it always is the point: the layout used to give the content its whole
/// width, so a scrollbar appearing or going (the content growing, or no longer overflowing)
/// took or gave back that width, the prose re-wrapped, the composer's field re-wrapped with it
/// and the composer's own measure changed — which asked for another frame (261204). A width
/// that never depends on the scrollbar cannot feed that loop.
pub const SCROLLBAR_GUTTER: f32 = 8.;
/// The widest the column grows, however wide the pane is: code, tables and tool rows span
/// it, and what remains on the right is empty.
pub const COLUMN_MAX: f32 = 1400.;
/// The air kept between the newest message and the foot of the transcript's scroll area, so
/// the last line never touches the composer band below it.
pub const BOTTOM_AIR: f32 = 24.;
const HEADER_LINE: f32 = crate::viewport::ROW_GAP + 24.;
const HEADER_PAD: f32 = 14.;
/// The user's bubble: its horizontal padding, and the widest it grows.
const BUBBLE_PAD_X: f32 = 13.;
const BUBBLE_MAX: f32 = 560.;
pub const DETAIL_LINE_H: f32 = 18.;
pub const DETAIL_BODY_MAX: f32 = 72.;

/// The column's box: as wide as the pane's gutters leave, never past the maximum.
fn column_box() -> Div {
    div().w_full().max_w(px(COLUMN_MAX)).min_w_0()
}

/// The transcript's bottom padding: the air only, now that the composer band is a surface of
/// its own below the scroll area (it used to lie over the transcript's foot).
pub fn bottom_padding(_composer_h: f32) -> f32 {
    BOTTOM_AIR
}

/// The empty state: one sentence and a primary New session button (the role chips follow
/// when the project has more than one role).
fn empty_state(app: &mut Shell, project: &str, p: &Option<Project>, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let roles = p.as_ref().map(|p| p.roles()).unwrap_or_default();
    // No project: the sentence points at Add project and there is no New session.
    let Some(project_row) = p else {
        return div().id("chat-empty").flex_1().min_h_0().flex().flex_col().items_center().justify_center().gap_4().px_8()
            .child(label(strings::t("first.what"), px_size(13.), t.muted).whitespace_normal().text_center())
            .child(button(strings::t("tab.add"), t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dispatch(Msg::OpenSheet(Sheet::AddProject { path: String::new(), error: None, offer: None }), cx))))
            .into_any_element();
    };
    let _ = project_row;
    div().id("chat-empty").flex_1().min_h_0().flex().flex_col().items_center().justify_center().gap_4().px_8()
        .child(label(strings::t("chat.empty_title"), px_size(14.), t.muted))
        .child(primary(strings::t("chat.new_session"), t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| new_session(this, cx))))
        .children(app.picking_role.then(|| {
            div().flex().items_center().gap_2().children(roles.into_iter().map(|role| {
                let project2 = project.to_owned();
                let role_label = role.clone();
                div()
                    .id(ElementId::Name(format!("empty-role-{}", role).into()))
                    .px_2()
                    .py_1()
                    .rounded_full()
                    .border_1()
                    .border_color(t.accent)
                    .text_color(t.accent)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.picking_role = false;
                        this.dispatch(Msg::NewSession(project2.clone(), role.clone()), cx)
                    }))
                    .child(label(role_label, px_size(12.), t.accent))
            }))
        }))
        .into_any_element()
}

/// New session: the project's only role at once, else the role chips.
fn new_session(this: &mut Shell, cx: &mut Context<Shell>) {
    let p = this.selected_id();
    sessions::new_session(this, &p, cx);
}

/// The chat header: one control only, "who am I talking to". The open session's name with a
/// chevron ("Orca ▾", "No session ▾" when none is open); a click opens the dropdown of the
/// project's sessions. Everything about the turn that is about to run (the role, the model,
/// the permission, the context the conversation takes) lives in the composer's footer, where
/// the message is written.
fn top_bar(app: &mut Shell, project: &str, chat: &ChatState, p: &Option<Project>, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let rows = sessions::rows_of(app, project, chat);
    let current = rows.iter().find(|r| r.on);
    let name: SharedString = match (&chat.editing, current) {
        (Some((id, text)), _) => rows.iter().find(|r| r.id == *id).map(|_| text.clone()).unwrap_or_default().into(),
        (_, Some(r)) if !r.title.is_empty() => r.title.clone().into(),
        _ => strings::t("session.none").into(),
    };
    let open = matches!(app.state.menu, Some(TabMenu::SessionList { .. }));
    let project2 = project.to_owned();
    let mut row = div().debug_selector(|| "chat-header".to_owned()).flex().items_center().gap_2().child(
        div()
            .id("session-picker")
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py(px(3.))
            .rounded_md()
            .border_1()
            .border_color(if open { t.accent } else { t.line })
            .text_color(t.text)
            .cursor_pointer()
            .hover(|s| s.bg(t.panel))
            .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.dispatch(Msg::OpenMenu(TabMenu::SessionList { project: project2.clone(), x: e.position().x.into(), y: e.position().y.into() }), cx)
            }))
            .child(label(name, px_size(13.), t.text))
            .child(label("▾", px_size(12.), t.muted)),
    );
    // The role chips of a new session (a project with several roles), while choosing.
    if app.picking_role {
        let roles = p.as_ref().map(|p| p.roles()).unwrap_or_default();
        for role in &roles {
            let project2 = project.to_owned();
            let role2 = role.clone();
            row = row.child(
                div()
                    .id(ElementId::Name(format!("role-{}", role).into()))
                    .px_2()
                    .py_1()
                    .rounded_full()
                    .border_1()
                    .border_color(t.accent)
                    .text_color(t.accent)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.picking_role = false;
                        this.dispatch(Msg::NewSession(project2.clone(), role2.clone()), cx)
                    }))
                    .child(label(role.clone(), px_size(12.), t.accent)),
            );
        }
    }
    let open = app.state.bot_block_open();
    let is_bot = app.state.bot_header(project).is_some();
    let summary: Option<SharedString> = app.state.wake_summary(project).map(Into::into);
    let row = if is_bot {
        div()
            .id("bot-block-row")
            .debug_selector(|| "bot-block-row".to_owned())
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dispatch(Msg::ToggleBotBlock, cx)))
            .child(row)
            .child(div().id("bot-block-chevron").debug_selector(|| "bot-block-chevron".to_owned()).flex_shrink_0().w(px(12.)).flex().justify_center().child(svg().path("icons/chevron.svg").size(px(10.)).text_color(t.muted).with_animation("bot-block-chevron", Animation::new(std::time::Duration::from_millis(120)).with_easing(|delta| 1.0 - (1.0 - delta).powi(3)), move |svg, delta| svg.with_transformation(Transformation::rotate(radians(std::f32::consts::FRAC_PI_2 * if open { delta } else { 1.0 - delta }))))))
            .child(div().flex_1())
            .children(summary.map(|line| div().debug_selector(|| "bot-block-summary".to_owned()).min_w_0().overflow_hidden().child(label(line, px(12.), t.muted).line_height(px(16.)).whitespace_nowrap())))
            .into_any_element()
    } else {
        row.into_any_element()
    };
    let bot_block = app.state.bot_header(project).filter(|_| open).map(|header| bot_block(app, project, &header, &t, cx));
    div()
        .flex()
        .flex_col()
        .px(px(HEADER_PAD))
        .py_1()
        .border_b_1()
        .border_color(t.line)
        .flex_shrink_0()
        .text_size(px(12.5))
        .child(row)
        .children(bot_block.map(|block| div().debug_selector(|| "bot-block".to_owned()).w_full().min_w_0().pl(px(GUTTER_LEFT - HEADER_PAD)).pr(px(GUTTER_RIGHT)).pt(SPACE_2).pb(SPACE_1).child(block)))
        .into_any_element()
}

fn bot_block(app: &mut Shell, project: &str, header: &crate::bot::BotHeader, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let goal = (!header.goal.is_empty()).then(|| kit::body(header.goal.clone(), t.text).whitespace_normal().max_w(PROSE_MEASURE).debug_selector(|| "bot-goal".to_owned()));
    let n = header.landings.map(|n| n.to_string());
    let branch = match n.as_deref() {
        Some(n) => strings::tf("bot.header_branch_landings", &[("branch", &header.branch), ("n", n)]),
        None => strings::tf("bot.header_branch", &[("branch", &header.branch)]),
    };
    let wakes = app.state.wake_groups(project);
    let round = app.state.round_wake_line(project);
    let mut groups: Vec<AnyElement> = Vec::new();
    if let Some(line) = round {
        groups.push(kit::small(line, t.muted).max_w(PROSE_MEASURE).into_any_element());
    }
    for (i, group) in wakes.iter().enumerate() {
        let mut col: Vec<AnyElement> = Vec::new();
        if let Some(heading) = &group.heading {
            col.push(
                div().debug_selector(move || format!("bot-wake-group-{i}")).flex().items_center().gap(SPACE_1).pt(SPACE_1).child(kit::small(heading.clone(), t.muted).font_weight(FontWeight::SEMIBOLD)).child(kit::small(group.count().to_string(), t.muted)).into_any_element(),
            );
        }
        for (j, r) in group.rows.iter().enumerate() {
            if !r.active {
                col.push(kit::small(r.line(), t.muted).max_w(PROSE_MEASURE).into_any_element());
                continue;
            }
            let when = r.when.clone();
            col.push(
                div()
                    .id(ElementId::Name(format!("bot-wake-{i}-{j}").into()))
                    .debug_selector(move || format!("bot-wake-{i}-{j}"))
                    .w_full()
                    .min_w_0()
                    .max_w(PROSE_MEASURE)
                    .flex()
                    .items_start()
                    .gap(SPACE_2)
                    .child(kit::body(r.condition.clone(), t.text).flex_basis(px(0.)).flex_grow().min_w_0().whitespace_normal())
                    .child(div().debug_selector(move || format!("bot-wake-when-{i}-{j}")).w(WHEN_COL).flex_shrink_0().flex().items_start().child(kit::small(when, t.muted).truncate()))
                    .into_any_element(),
            );
        }
        groups.push(div().w_full().min_w_0().flex().flex_col().children(col).into_any_element());
    }
    let bot_name = app.state.chat(project).bot_name.clone().unwrap_or_default();
    let mode_now = header.delivery_mode.as_str();
    let mut switch = div().id("bot-delivery-switch").flex().items_center().gap(SPACE_1).child(kit::small(strings::t("bot.delivery_mode"), t.muted));
    for mode in ["off", "task-pr", "merge-pr"] {
        let active = mode_now == mode;
        let (p, b, m) = (project.to_owned(), bot_name.clone(), mode.to_owned());
        let mut btn = div().id(SharedString::from(format!("bot-delivery-{mode}"))).cursor_pointer().px_2().py(px(2.)).rounded_md().border_1().border_color(if active { t.muted } else { t.line }).child(label(mode.to_owned(), px(11.5), t.muted));
        if !active {
            btn = btn.opacity(0.6);
        }
        switch = switch.child(btn.on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| this.send(Msg::SetBotDelivery(p.clone(), b.clone(), m.clone()), cx))));
    }
    column_box()
        .flex()
        .flex_col()
        .gap(SPACE_3)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_1)
                .child(div().flex().items_center().gap(SPACE_2).child(kit::small(strings::t("bot.goal_heading"), t.muted).font_weight(FontWeight::SEMIBOLD)).child(div().flex_1()).children(reopen_control(app, project, t, cx)))
                .children(goal)
                .child(kit::mono(branch, TYPE_SMALL, t.muted))
                .child(switch),
        )
        .children((!groups.is_empty()).then(|| div().debug_selector(|| "bot-wakes".to_owned()).flex().flex_col().gap(SPACE_1).child(kit::small(strings::t("bot.wake.heading"), t.muted).font_weight(FontWeight::SEMIBOLD)).children(groups)))
        .into_any_element()
}

fn reopen_control(app: &Shell, project: &str, t: &Theme, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let (id, action) = app.state.reopen_action(project)?;
    let word = if app.state.reopening.contains(&id) { strings::t("bot.reopening") } else { strings::t("bot.reopen") };
    let row = div().id("bot-reopen").debug_selector(|| "bot-reopen".to_owned()).flex_shrink_0().px_2().py(px(3.)).rounded_md().border_1().border_color(t.line);
    if !action.enabled {
        return Some(row.opacity(0.5).child(label(word, px(12.), t.muted)).into_any_element());
    }
    Some(row.cursor_pointer().hover(|s| s.bg(t.panel)).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::ReopenSession(id.clone()), cx))).child(label(word, px(12.), t.text)).into_any_element())
}

/// The tool that is running now, if any, in the last assistant message.
fn running_tool(chat: &ChatState) -> Option<ToolRow> {
    let ChatItem::Assistant { parts, live: true, .. } = chat.items.last()? else { return None };
    // the last tool that has not ended: `filter` is not double-ended, so take the last match
    assistant_tools(parts).filter(|t| !t.ended()).last().cloned()
}

fn error_close(id: String, selector: String, size: f32, project: &str, t: &Theme, cx: &mut Context<Shell>) -> Stateful<Div> {
    let p = project.to_owned();
    div()
        .id(ElementId::Name(id.into()))
        .debug_selector(move || selector.clone())
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded_sm()
        .cursor_pointer()
        .text_color(t.bad)
        .hover(|s| s.bg(t.tint(t.bad, 0.18)))
        .tooltip(|_, cx| crate::ui::parts::tip(strings::t("chat.error.close"), cx))
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            this.send(Msg::DismissTurnError(p.clone()), cx)
        }))
        .child(label("×", px(13.), t.bad))
}

fn turn_error_status(project: &str, line: &str, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    div()
        .debug_selector(|| "turn-error-status".to_owned())
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .gap_2()
        .child(label("✗", px_size(12.), t.bad))
        .child(label(strings::tf("chat.failed_line", &[("error", line)]), px_size(12.), t.bad).min_w_0().flex_1().whitespace_nowrap().overflow_hidden().text_ellipsis())
        .child(error_close("turn-error-dismiss".to_owned(), "turn-error-dismiss".to_owned(), 16., project, t, cx))
        .into_any_element()
}

fn wrap_label(s: impl Into<SharedString>, size: Pixels, color: Hsla) -> Div {
    let s: SharedString = s.into();
    div().w_full().min_w_0().whitespace_normal().text_size(size).text_color(color).child(record::wrap(s.clone(), s))
}

/// How long a Copy control says so after a copy (ms).
pub const FLASH_MS: i64 = 1500;

/// Set by `--copy-shown`: the Copy controls are drawn even without a hover (screenshots).
pub static COPY_SHOWN: AtomicBool = AtomicBool::new(false);

/// Where a block's Copy control goes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CopyPlace {
    /// To the right of the block's measure, at its top: the control is positioned against
    /// the measure box's right edge, `COPY_GAP` pixels past it (the pane's right gutter when
    /// the column is narrower than the measure), so it is never over text. The block's own
    /// box extends over that room past the column's right edge (a stretched item's negative
    /// right margin widens it), so the mouse over the control still hovers the block; `inner`
    /// gives the room back on its own right, and the measure box hands the control its place.
    Aside,
    /// Inside the block, at its top right, in room the block keeps on its right: for a block
    /// inside a box that clips (a tool row's body).
    Inside,
    /// No control (a tool row's head is copied through the shortcut only).
    None,
}

/// A text block that can be copied: it reports itself while hovered and shows a small Copy
/// control to the right of its text, at its top, never over text. `text` is what the control
/// copies (`None` on the tool row, whose head is copied through the shortcut only); the
/// tool's own argument and result have their controls in the expanded body. With `Aside`,
/// `inner` receives the control and positions it against the block's measure box (the
/// markdown's first block does, the bubble's band does); the block's own box extends over
/// the room, so the mouse over the control still hovers the block.
fn copyable(app: &Shell, weak: &WeakEntity<Shell>, block: Block, text: Option<&str>, selected: Option<Block>, place: CopyPlace, inner: impl FnOnce(Option<AnyElement>) -> AnyElement) -> AnyElement {
    let selected_block = chat_selected_for(selected, block);
    let flash = app.copied_flash.is_some_and(|(s, at)| matches!(s, Source::Block(b) if b == block) && now_ms() - at < FLASH_MS);
    let group: SharedString = format!("blk-{:?}", block).into();
    let source = Source::Block(block);
    let word = strings::t(if flash { "copy.copied" } else { "copy.copy" });
    let has_text = text.is_some_and(|s| !s.is_empty());
    let t = app.theme;
    let room = px(crate::ui::markdown::COPY_ROOM);
    // The control, pinned to a box's top right corner: `Aside` past the measure box's right
    // edge (a fixed width, so "Copied" does not move it), `Inside` at the block's own right
    // edge. It keeps a hitbox of its own however transparent, and the block's hover reaches it
    // because the block's box covers the room it sits in.
    let control = |pin: Option<Pixels>| {
        let weak = weak.clone();
        div()
            .id(ElementId::Name(format!("copy-{:?}", block).into()))
            .debug_selector(move || format!("copy-{:?}", block))
            .absolute()
            .top(px(0.))
            .right(pin.unwrap_or(px(0.)))
            .when(pin.is_some(), |d| d.w(room - px(crate::ui::markdown::COPY_GAP)))
            .opacity(if COPY_SHOWN.load(Ordering::Relaxed) { 1.0 } else { 0. })
            .group_hover(group.clone(), |s| s.opacity(1.))
            .px_2()
            .py(px(2.))
            .rounded_md()
            .border_1()
            .border_color(t.line)
            .bg(t.bg)
            .text_size(px(12.))
            .text_color(t.muted)
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _: &mut Window, cx: &mut App| {
                cx.stop_propagation();
                weak.update(cx, |this, cx| this.write_clipboard(Some(source), cx)).ok();
            })
            .child(label(word, px_size(12.), t.muted))
    };
    let hover_weak = weak.clone();
    let base = div()
        .id(ElementId::Name(format!("blk-{:?}", block).into()))
        .relative()
        .group(group.clone())
        .rounded(px(6.))
        .when(selected_block, |d| d.bg(t.tint(t.accent, 0.12)))
        .on_hover(move |h: &bool, _: &mut Window, cx: &mut App| {
            // The block under the mouse, for the copy shortcut. Leaving a block clears it only
            // while it is still the one under the mouse: the mouse going straight from one
            // block to the next reports the leave after the enter (listeners run in reverse
            // paint order), and must not undo the enter.
            hover_weak.update(cx, |this, _| {
                if *h {
                    this.hover_block = Some(block);
                } else if this.hover_block == Some(block) {
                    this.hover_block = None;
                }
            }).ok();
        });
    match place {
        // The block's box takes the room past the column's right edge (a stretched item's
        // negative right margin widens it), so the control is inside the box, and the mouse
        // over it still hovers the block.
        CopyPlace::Aside if has_text => base.mr(-room).child(inner(Some(control(Some(-room)).into_any_element()))).into_any_element(),
        CopyPlace::Aside => base.child(inner(None)).into_any_element(),
        CopyPlace::Inside if has_text => base.pr(room).child(inner(None)).children(Some(control(Some(px(0.))))).into_any_element(),
        CopyPlace::Inside | CopyPlace::None => base.child(inner(None)).into_any_element(),
    }
}

/// A tool row is highlighted when any of its parts is the chosen block.
fn chat_selected_for(selected: Option<Block>, block: Block) -> bool {
    match (selected, block) {
        (Some(a), b) if a == b => true,
        (Some(Block::Tool { msg: m1, tool: t1, .. }), Block::Tool { msg: m2, tool: t2, .. }) => m1 == m2 && t1 == t2,
        _ => false,
    }
}

fn compose(app: &mut Shell, project: &str, chat: &ChatState, t: &Theme, window: &mut Window, cx: &mut Context<Shell>) -> AnyElement {
    let weak = cx.weak_entity();
    let weak2 = cx.weak_entity();
    let weak3 = cx.weak_entity();
    let project_paste = project.to_owned();
    app.chat_field.update(cx, |f, _| {
        f.on_submit = None;
        f.on_copy_empty = Some(Rc::new(move |_, cx| {
            weak.update(cx, |this, cx| this.write_clipboard(None, cx)).ok();
        }));
        f.on_select_all = Some(Rc::new(move |_, cx| {
            weak2.update(cx, |this, cx| select_text(this, cx)).unwrap_or(false)
        }));
        // An image pasted into the composer is uploaded and shown as a chip above the text.
        f.on_paste_image = Some(Rc::new(move |image, _, cx| {
            let image = image.clone();
            weak3.update(cx, |this, cx| this.paste_image(&project_paste, image, cx)).ok();
        }));
    });
    let key = chat.session_id.clone().unwrap_or_else(|| project.to_owned());
    let shown = app.chat_field.read(cx).text();
    let mut want = chat.draft.clone();
    match app.chat_field_draft.take() {
        Some((held, text)) if held == key => {
            if shown != text {
                want = shown.clone();
                if shown != chat.draft {
                    app.dispatch(Msg::SetDraft(project.to_owned(), shown.clone()), cx);
                }
            }
        }
        Some((held, _)) => {
            if let Some(c) = app.state.chat.get_mut(&held) {
                c.draft = shown.clone();
            }
        }
        None => {}
    }
    if shown != want {
        app.chat_field.update(cx, |f, cx| f.set_text(&want, cx));
    }
    app.chat_field_draft = Some((key, want));
    let busy = chat.streaming;
    let project3 = project.to_owned();
    let running = running_tool(chat);
    let tool_count = chat.items.last().map(|it| match it { ChatItem::Assistant { parts, .. } => assistant_tool_count(parts), ChatItem::User { .. } | ChatItem::Reminder { .. } | ChatItem::Gap { .. } => 0 }).unwrap_or(0);
    let stopping = chat.turn.phase == Phase::Stopping;
    // While a turn runs the composer queues instead of opening one: the placeholder and the
    // key hint say which of the two Enter does now.
    let steering = chat.turn.is_running() || busy;
    let placeholder: SharedString = if steering { strings::t("chat.placeholder_steer") } else { strings::t("chat.placeholder") }.into();
    app.chat_field.update(cx, |f, _| {
        if f.placeholder != placeholder {
            f.placeholder = placeholder.clone();
        }
    });
    // The edit field of one queued row: filled with its text and focused when the row opens.
    let editing = chat.queue_edit.and_then(|id| chat.queue.iter().find(|q| q.id == id).map(|q| (id, q.text.clone())));
    if let Some((id, text)) = editing.clone() {
        if app.queue_edit_open != Some(id) {
            app.queue_field.update(cx, |f, cx| f.set_text(&text, cx));
            app.queue_edit_open = Some(id);
            app.queue_edit_focus = Some(app.queue_field.read(cx).focus_handle.clone());
        }
    } else {
        app.queue_edit_open = None;
    }
    if let Some(handle) = app.queue_edit_focus.take() {
        window.focus(&handle);
    }
    {
        let project_edit = project.to_owned();
        let project_cancel = project.to_owned();
        app.queue_field.update(cx, |f, _| {
            f.on_submit = Some(Rc::new(move |text, window, cx| {
                let text = text.to_owned();
                if let Some(Some(shell)) = window.root::<Shell>() {
                    shell.update(cx, |this, cx| this.dispatch(Msg::QueueSaveEdit(project_edit.clone(), text.clone()), cx));
                }
            }));
            f.on_escape = Some(Rc::new(move |window, cx| {
                if let Some(Some(shell)) = window.root::<Shell>() {
                    shell.update(cx, |this, cx| this.dispatch(Msg::QueueCancelEdit(project_cancel.clone()), cx));
                }
            }));
        });
    }
    let status = turn_status(
        busy && !stopping,
        running.as_ref(),
        chat.turn_started_ms,
        tool_count,
        now_ms(),
        chat.model.as_deref(),
        chat.context.as_ref().filter(|c| c.known()).map(|c| c.used_tokens),
    );
    // After a stop the line says so and that the next message continues the conversation.
    let stopped = !busy && last_turn_was_stopped(&chat.items);
    // The line above the composer shows only while something happens (working, stopping) or
    // right after a stop; an idle session has none.
    let status_line = div().flex().flex_col().gap(px(2.)).text_size(px(12.))
        .children(stopping.then(|| {
            div().flex().items_center().gap_2()
                .child(run_dot(t.warn))
                .child(label(strings::t("chat.status.stopping"), px_size(12.), t.muted))
        }))
        .children(status.filter(|_| !stopping).map(|status| {
            div().flex().items_center().gap_2()
                .child(run_dot(t.warn))
                .child(label(status.text, px_size(12.), t.muted))
                .children(status.tool_count.map(|c| label(c, px_size(12.), t.muted)))
        }))
        .children(stopped.then(|| label(strings::t("chat.stopped_line"), px_size(12.), t.muted)))
        .children(stopped.then(|| label(strings::t("chat.stopped_kept"), px_size(12.), t.muted)))
        .children(chat.turn_error.as_ref().map(|_| turn_error_status(project, &chat.turn_error_line().filter(|l| !l.is_empty()).unwrap_or_else(|| strings::t("chat.failed").to_owned()), t, cx)))
        .children((chat.stream_dropped && chat.streaming).then(|| label(strings::t("chat.stream_dropped"), px_size(12.), t.muted).debug_selector(|| "turn-stream-dropped".to_owned())));
    // The composer is its own surface: a band in the panel's colour under the transcript,
    // with a hairline on top and a 24 px fade above it, so the transcript's last line never
    // touches the line. It does not scroll: the scroll area ends above it.
    // A canvas over the band reports its height at prepaint, so the frame that follows a
    // change (the tray, a stop's lines, an image's chip) is asked for at once.
    let composer_h = app.chat_composer_h.clone();
    let composer_frames = app.composer_frames.clone();
    let composer_asked = app.frame_requests.clone();
    let card = div()
        .debug_selector(|| "composer-card".to_owned())
        .w_full()
        .min_w_0()
        .rounded_lg()
        .border_1()
        .border_color(t.line)
        .bg(t.bg)
        .shadow_sm()
        .px(px(8.))
        .pt(px(6.))
        .pb(px(4.))
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .items_end()
                .gap_2()
                .on_action(cx.listener(move |this, _: &Submit, _, cx| send_from_field(this, &project3, cx)))
                .child(div().id("chat-box").debug_selector(|| "chat-box".to_owned()).flex_1().min_w_0().child(app.chat_field.clone())),
        )
        .child(footer_row(app, project, chat, steering, t, cx));
    div()
        .debug_selector(|| "chat-composer".to_owned())
        .relative()
        .flex_shrink_0()
        .w_full()
        .bg(t.panel)
        .border_t_1()
        .border_color(t.line)
        .occlude()
        .child(
            // The fade: the transcript's last line passes under a panel-coloured gradient
            // before it reaches the band's hairline.
            div().absolute().left_0().right_0().top(px(-24.)).h(px(24.)).bg(linear_gradient(
                180.,
                linear_color_stop(t.panel.opacity(0.), 0.),
                linear_color_stop(t.panel, 1.),
            )),
        )
        .child(
            canvas(
                move |bounds, window, _| {
                    // A change of at least 1 px asks for the frame that lays the transcript out with
                    // the new padding; a sub-pixel difference does not, since a frame that answers
                    // one is a frame spent on a height no one can see. The measure no longer feeds
                    // itself either: the transcript reserves the scrollbar's gutter whatever its
                    // content does (`SCROLLBAR_GUTTER`), so a scrollbar cannot change the pane's
                    // width, the field's wrapping and so the height measured here.
                    let height = f32::from(bounds.size.height);
                    let before = composer_h.get();
                    if height > 0. && (before <= 0. || (height - before).abs() >= 1.) {
                        composer_h.set(height);
                        composer_frames.set(composer_frames.get() + 1);
                        composer_asked.set(composer_asked.get() + 1);
                        window.request_animation_frame();
                    }
                },
                |_, (), _, _| (),
            )
            .absolute()
            .inset_0(),
        )
        .child(
            div()
                .w_full()
                .min_w_0()
                .pl(px(GUTTER_LEFT))
                .pr(px(GUTTER_RIGHT))
                .pt(px(10.))
                .pb(px(12.))
                .child(
                    column_box()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .children(queue_tray(app, project, chat, t, cx))
                        .child(status_line)
                        .children(chat.trim_line().map(|line| wrap_label(line, px_size(12.), t.muted)))
                        .children(attachment_chips(app, project, chat, &t, cx))
                        .child(card),
                ),
        )
        .into_any_element()
}

/// The composer's footer: who runs this turn and on what — the role, the model (its menu
/// opens upward), the permission (full access in the warning colour), the context the
/// conversation takes (a 28 × 4 meter and the words) — and on the right the key hint and the
/// send control. They answer "what will this sentence run on", so they sit where the sentence
/// is written, not in the chat's header.
fn footer_row(app: &mut Shell, project: &str, chat: &ChatState, steering: bool, t: &Theme, cx: &mut Context<Shell>) -> Div {
    let mut row = div().debug_selector(|| "composer-footer".to_owned()).w_full().min_w_0().flex().flex_wrap().items_center().gap_2().px_1().pt(px(4.));
    let Some(sid) = chat.session_id.clone() else {
        return row;
    };
    let role = app.state.sessions.get(project).and_then(|ss| ss.iter().find(|s| s.id == sid)).map(|s| s.role.clone()).filter(|r| !r.is_empty()).unwrap_or_default();
    if !role.is_empty() {
        row = row.child(
            div().debug_selector(|| "composer-role".to_owned()).flex_shrink_0().px(px(8.)).py(px(2.)).rounded_full().border_1().border_color(t.line)
                .child(label(role, px(12.), t.muted).whitespace_nowrap()),
        );
    }
    let model: String = if chat.model_changing { strings::t("model.changing").to_owned() } else { chat.model.clone().filter(|m| !m.is_empty()).unwrap_or_else(|| strings::t("model.none").to_owned()) };
    let sees = models::sees_images(&chat.models_available, chat.model.as_deref());
    let open = matches!(app.state.menu, Some(TabMenu::Model { .. }));
    row = row.child(
        div()
            .id("model-menu")
            .debug_selector(|| "model-menu".to_owned())
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_1()
            .px(px(8.))
            .py(px(2.))
            .rounded_full()
            .border_1()
            .border_color(if open { t.accent } else { t.line })
            .text_color(t.text)
            .cursor_pointer()
            .hover(|s| s.bg(t.panel))
            .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.dispatch(Msg::OpenMenu(TabMenu::Model { x: e.position().x.into(), y: e.position().y.into() }), cx)
            }))
            .child(label(model, px_size(12.), t.text).font_family("Menlo").whitespace_nowrap())
            .children(sees.then(|| crate::ui::app::vision_mark(&t)))
            .child(label("▾", px_size(12.), t.muted)),
    );
    // The permission the next turn runs under: full access shows as the warning-coloured
    // badge (the commands run with no sandbox), the others quietly.
    if let Some(permission) = chat.permission.as_deref().filter(|p| crate::permission::is_permission(p)) {
        let full = permission == crate::permission::FULL_ACCESS;
        let word = crate::permission::word(permission);
        let open = matches!(app.state.menu, Some(TabMenu::Permission { .. }));
        let colour = if full { t.warn } else { t.muted };
        row = row.child(
            div()
                .id("permission-menu")
                .debug_selector(|| "permission-menu".to_owned())
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap_1()
                .px(px(8.))
                .py(px(2.))
                .rounded_full()
                .border_1()
                .border_color(if open { t.accent } else if full { t.warn } else { t.line })
                .bg(if full { t.tint(t.warn, 0.12) } else { t.bg })
                .cursor_pointer()
                .hover(|s| s.bg(t.panel))
                .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.dispatch(Msg::OpenMenu(TabMenu::Permission { x: e.position().x.into(), y: e.position().y.into() }), cx)
                }))
                .child(label(word, px(12.), colour).font_weight(if full { FontWeight::SEMIBOLD } else { FontWeight::NORMAL }).whitespace_nowrap())
                .child(label("▾", px(12.), t.muted)),
        );
    }
    // "ctx 36% · 46k of 128k": how much of the model's window the conversation uses, as a
    // 28 × 4 meter and its words. Amber above 70%, red above 90%; nothing until the server
    // has said.
    if let Some(context) = chat.context.filter(|c| c.known()) {
        let colour = match context.band() {
            crate::context::Band::Amber => t.warn,
            crate::context::Band::Red => t.bad,
            crate::context::Band::Calm => t.muted,
        };
        let filled = (28.0 * context.percent() as f32 / 100.0).max(1.0);
        row = row.child(
            div().debug_selector(|| "context-usage".to_owned()).flex_shrink_0().flex().items_center().gap_1()
                .child(
                    div().w(px(28.)).h(px(4.)).rounded_full().bg(t.line).overflow_hidden()
                        .child(div().h_full().w(px(filled)).rounded_full().bg(colour)),
                )
                .child(label(context.words(), px(12.), colour).font_family("Menlo").whitespace_nowrap()),
        );
    }
    // The rest of the footer's right end: Land when it applies, Stop while a turn runs, the
    // key hint, and the send control at the band's corner. They stay at the right however
    // the chips wrap.
    let hint: SharedString = if steering { strings::t("chat.hint.queue") } else { strings::t("chat.hint.send") }.into();
    let p_land = project.to_owned();
    let p_stop = project.to_owned();
    let p_send = project.to_owned();
    let running = steering && !chat.ended;
    row = row
        .child(div().flex_1())
        .children((!chat.ended && chat.session_id.is_some()).then(|| {
            div().id("composer-land").debug_selector(|| "composer-land".to_owned()).flex_shrink_0().cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::LandFromChat(p_land.clone()), cx)))
                .child(button(strings::t("chat.land"), t).text_size(px(12.)))
        }))
        .children(running.then(|| {
            div().id("composer-stop").debug_selector(|| "composer-stop".to_owned()).flex_shrink_0().cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::StopTurn(p_stop.clone()), cx)))
                .child(button(strings::t("chat.stop"), t).text_size(px(12.)))
        }))
        .child(label(hint, px(12.), t.muted).flex_shrink_0().whitespace_nowrap())
        .child(
            div()
                .id("composer-send")
                .debug_selector(|| "composer-send".to_owned())
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .size(px(26.))
                .rounded_full()
                .bg(t.accent)
                .cursor_pointer()
                .tooltip(|_, cx| crate::ui::parts::tip(strings::t("chat.send"), cx))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| send_from_field(this, &p_send, cx)))
                .child(label(strings::t("chat.send_arrow"), px(13.), white())),
        );
    row
}

/// The steering tray: the messages typed while a turn runs, in the order they will go, on
/// the composer's band above the box. Only the head is posted to the running loop; the rest
/// wait here, where they can be taken to the top, edited in place, deleted and reordered.
/// It is absent when nothing waits.
fn queue_tray(app: &mut Shell, project: &str, chat: &ChatState, t: &Theme, cx: &mut Context<Shell>) -> Option<AnyElement> {
    if chat.queue.is_empty() && chat.queue_outbox.is_empty() {
        return None;
    }
    let focus = app.queue_focus.clone();
    let n = chat.queue.len() + chat.queue_outbox.len();
    let selected = chat.queue_selected;
    let head = strings::tf("chat.queue.head", &[("n", &n.to_string())]);
    let mut tray = div()
        .id("queue-tray")
        .debug_selector(|| "queue-tray".to_owned())
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .rounded_md()
        .bg(t.panel)
        .border_1()
        .border_color(t.line)
        .p(px(6.))
        .track_focus(&focus)
        .key_context("Queue")
        .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, window, _| {
            window.focus(&this.queue_focus);
        }))
        .on_action(cx.listener({
            let p = project.to_owned();
            move |this, _: &QueueUp, _, cx| this.dispatch(Msg::QueueMove(p.clone(), -1), cx)
        }))
        .on_action(cx.listener({
            let p = project.to_owned();
            move |this, _: &QueueDown, _, cx| this.dispatch(Msg::QueueMove(p.clone(), 1), cx)
        }))
        .on_action(cx.listener({
            let p = project.to_owned();
            move |this, _: &QueueDelete, _, cx| {
                let id = this.state.chat(&p).queue_selected;
                if let Some(id) = id {
                    this.dispatch(Msg::QueueDelete(p.clone(), id), cx)
                }
            }
        }))
        .on_action(cx.listener({
            let p = project.to_owned();
            move |this, _: &QueueEdit, _, cx| {
                let id = this.state.chat(&p).queue_selected;
                if let Some(id) = id {
                    this.dispatch(Msg::QueueBeginEdit(p.clone(), id), cx)
                }
            }
        }))
        .child(
            div().flex().items_center().gap_2().px_1()
                .child(label(head, px(12.), t.muted).flex_1().min_w_0().whitespace_nowrap().overflow_hidden().text_ellipsis())
                .child(
                    div().id("queue-clear").debug_selector(|| "queue-clear".to_owned()).flex_shrink_0().cursor_pointer()
                        .on_click(cx.listener({
                            let p = project.to_owned();
                            move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::QueueClear(p.clone()), cx)
                        }))
                        .child(label(strings::t("chat.queue.clear"), px(12.), t.muted)),
                ),
        );
    // The refusal's reason, next to the rows it is about (the transcript's hint is far away).
    if chat.queue_refused {
        if let Some(hint) = chat.hint.clone() {
            tray = tray.child(label(hint, px(12.), t.bad).px_1());
        }
    }
    for (i, q) in chat.queue.iter().enumerate() {
        let id = q.id;
        let posted = chat.queue_in_flight == Some(id);
        let editing = chat.queue_edit == Some(id);
        let chosen = selected == Some(id);
        let p_row = project.to_owned();
        let group: SharedString = format!("queue-{id}").into();
        let group2 = group.clone();
        let mut row = div()
            .id(ElementId::Name(format!("queue-row-{id}").into()))
            .debug_selector({
                let name = format!("queue-row-{id}");
                move || name.clone()
            })
            .group(group.clone())
            .flex()
            .items_start()
            .gap_2()
            .px(px(6.))
            .py(px(4.))
            .rounded_md()
            .bg(t.bg)
            .border_1()
            .border_color(if editing { t.accent } else { t.line })
            .when(chosen && !editing, |d| d.bg(t.panel))
            .when(posted, |d| d.opacity(0.6))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                window.focus(&this.queue_focus);
                this.dispatch(Msg::QueueSelect(p_row.clone(), id), cx);
            }))
            .child(
                div().w(px(16.)).flex_shrink_0().pt(px(1.))
                    .child(label((i + 1).to_string(), px(12.), t.muted).font_family("Menlo")),
            );
        if editing {
            row = row.child(div().flex_1().min_w_0().child(app.queue_field.clone())).child(
                div().flex().items_center().gap_1().flex_shrink_0().pt(px(2.))
                    .child(label(strings::t("chat.queue.save"), px(12.), t.muted).whitespace_nowrap())
                    .child(label(strings::t("chat.queue.cancel"), px(12.), t.muted).whitespace_nowrap()),
            );
        } else {
            let text = q.text.clone();
            let mut actions = div().flex().items_center().gap_1().flex_shrink_0().pt(px(1.)).opacity(0.).group_hover(group2, |s| s.opacity(1.));
            if posted {
                actions = actions.opacity(1.).child(label(strings::t("chat.queue.posted"), px(12.), t.muted).whitespace_nowrap());
                if !chat.turn.attached {
                    actions = actions.child(action_chip("queue-del", id, strings::t("chat.queue.delete"), t, cx, {
                        let p = project.to_owned();
                        move |this: &mut Shell, cx: &mut Context<Shell>| this.dispatch(Msg::QueueDelete(p.clone(), id), cx)
                    }));
                }
            } else {
                actions = actions
                    .child(action_chip("queue-now", id, strings::t("chat.queue.now"), t, cx, {
                        let p = project.to_owned();
                        move |this: &mut Shell, cx: &mut Context<Shell>| this.dispatch(Msg::QueuePostNow(p.clone(), id), cx)
                    }))
                    .child(action_chip("queue-edit", id, strings::t("chat.queue.edit"), t, cx, {
                        let p = project.to_owned();
                        move |this: &mut Shell, cx: &mut Context<Shell>| this.dispatch(Msg::QueueBeginEdit(p.clone(), id), cx)
                    }))
                    .child(action_chip("queue-del", id, strings::t("chat.queue.delete"), t, cx, {
                        let p = project.to_owned();
                        move |this: &mut Shell, cx: &mut Context<Shell>| this.dispatch(Msg::QueueDelete(p.clone(), id), cx)
                    }));
            }
            row = row
                .child(div().flex_1().min_w_0().child(label(text, px(13.), t.text).line_clamp(2).whitespace_normal()))
                .child(actions);
        }
        tray = tray.child(row);
    }
    for (i, row) in chat.queue_outbox.iter().enumerate() {
        let name = format!("queue-pending-{i}");
        let number = (chat.queue.len() + i + 1).to_string();
        tray = tray.child(
            div()
                .id(ElementId::Name(name.clone().into()))
                .debug_selector(move || name.clone())
                .flex()
                .items_start()
                .gap_2()
                .px(px(6.))
                .py(px(4.))
                .rounded_md()
                .bg(t.bg)
                .border_1()
                .border_color(t.line)
                .opacity(0.6)
                .child(div().w(px(16.)).flex_shrink_0().pt(px(1.)).child(label(number, px(12.), t.muted).font_family("Menlo")))
                .child(div().flex_1().min_w_0().child(label(row.text.clone(), px(13.), t.text).line_clamp(2).whitespace_normal())),
        );
    }
    // The end of the turn with rows left: one prompt, never a silent answer either way.
    if chat.queue_prompt {
        tray = tray.child(
            div().flex().items_center().flex_wrap().gap_2().px_1().pt(px(2.))
                .child(label(strings::tf("chat.queue.left", &[("n", &n.to_string())]), px(12.), t.text).flex_1().min_w_0().whitespace_normal())
                .child(div().id("queue-send-rest").debug_selector(|| "queue-send-rest".to_owned()).flex_shrink_0().cursor_pointer()
                    .on_click(cx.listener({
                        let p = project.to_owned();
                        move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::QueueSendRemaining(p.clone()), cx)
                    }))
                    .child(button(strings::t("chat.queue.send_rest"), t).text_size(px(12.))))
                .child(div().id("queue-discard").debug_selector(|| "queue-discard".to_owned()).flex_shrink_0().cursor_pointer()
                    .on_click(cx.listener({
                        let p = project.to_owned();
                        move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::QueueDiscardRemaining(p.clone()), cx)
                    }))
                    .child(button(strings::t("chat.queue.discard"), t).text_size(px(12.)))),
        );
    }
    tray = tray.child(label(strings::t("chat.queue.note"), px(12.), t.muted).px_1().whitespace_normal());
    Some(tray.into_any_element())
}

/// One action of a queued row, shown on hover: `↑ now`, `✎`, `✕`.
fn action_chip(prefix: &str, id: u64, word: &'static str, t: &Theme, cx: &mut Context<Shell>, run: impl Fn(&mut Shell, &mut Context<Shell>) + 'static) -> AnyElement {
    let name = format!("{prefix}-{id}");
    let run = Rc::new(run);
    div()
        .id(ElementId::Name(name.clone().into()))
        .debug_selector(move || name.clone())
        .px_1()
        .rounded(px(4.))
        .cursor_pointer()
        .hover(|s| s.bg(t.line))
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            run(this, cx)
        }))
        .child(label(word, px(12.), t.muted).whitespace_nowrap())
        .into_any_element()
}

impl Shell {
    /// An image pasted into the composer: its type from the bytes, a name by its place,
    /// the upload on its way; a non-image is refused in plain words.
    pub fn paste_image(&mut self, project: &str, image: Image, cx: &mut Context<Shell>) {
        let (media_type, ext) = match crate::attach::sniff(&image.bytes) {
            Some(x) => x,
            None => {
                self.state.chat_mut(project).hint = Some(strings::t("attach.paste_unreadable").to_owned());
                cx.notify();
                return;
            }
        };
        let n = self.state.chat(project).attachments.items.len();
        let name = crate::attach::paste_name(ext, n);
        let bytes = image.bytes.clone();
        self.dispatch(Msg::PasteImage(project.to_owned(), name, media_type, bytes), cx);
    }
}

/// The chips above the text: one per pasted image, a thumbnail with its name and size,
/// a remove control; a quiet "Uploading…" while it is on its way; the words when it
/// failed. Under them, when the model does not see images, the sentence and the switch.
fn attachment_chips(app: &mut Shell, project: &str, chat: &ChatState, t: &Theme, cx: &mut Context<Shell>) -> Option<AnyElement> {
    if chat.attachments.items.is_empty() && chat.attachments.needs_vision.is_none() {
        return None;
    }
    let mut row = div().flex().flex_wrap().items_center().gap_2();
    let pictures_key = app.state.chat_key(project).unwrap_or_else(|| project.to_owned());
    for a in chat.attachments.items.clone() {
        let p = project.to_owned();
        let remove = |key: String, msg: fn(String, String) -> Msg| -> Option<AnyElement> {
            Some(div().id(ElementId::Name(format!("att-rm-{key}").into())).cursor_pointer().hover(|s| s.bg(t.panel)).child(label("×", px(12.), t.muted)).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(msg(p.clone(), key.clone()), cx))).into_any_element())
        };
        let (thumb, name, size, remove): (Option<std::sync::Arc<RenderImage>>, String, String, Option<AnyElement>) = match &a {
            crate::attach::Attachment::Uploading { name } => (app.picture(&pictures_key, name, crate::pictures::CHIP_HEIGHT), name.clone(), strings::t("attach.uploading").to_owned(), None),
            crate::attach::Attachment::Ready { id, name, bytes, .. } => (
                app.picture(&pictures_key, id, crate::pictures::CHIP_HEIGHT),
                name.clone(),
                crate::attach::size_words(*bytes),
                remove(id.clone(), |p, id| Msg::RemoveAttachment(p, id)),
            ),
            crate::attach::Attachment::Failed { name, message } => (None, strings::tf("attach.failed_why", &[("message", message)]), String::new(), remove(name.clone(), |p, name| Msg::RemoveFailedAttachment(p, name))),
        };
        row = row.child(
            div().flex().items_center().gap_2().pl_1().pr_1().py_1().rounded_lg().border_1().border_color(t.line).bg(t.panel)
                .child(thumb_div(thumb, t))
                .child(label(name, px(12.), t.text).whitespace_nowrap())
                .children((!size.is_empty()).then(|| label(size, px(12.), t.muted).whitespace_nowrap()))
                .children(remove),
        );
    }
    let col = div().flex().flex_col().gap_1().child(row).children(chat.attachments.needs_vision.as_ref().map(|n| {
        let has_vision_model = crate::models::choices(&chat.models_available, &app.state.models, chat.model.as_deref()).iter().any(|m| m.vision);
        div().flex().items_center().gap_2().flex_wrap()
            .child(label(strings::tf("attach.no_vision", &[("model", &n.model)]), px(12.), t.warn).min_w_0().whitespace_normal())
            .children(has_vision_model.then(|| {
                let p = project.to_owned();
                div().id("attach-switch").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::SwitchForVision(p.clone()), cx))).child(button(strings::t("attach.switch_model"), t).text_size(px(12.)))
            }))
    }));
    Some(col.into_any_element())
}


/// An image drawn `height` px tall at its own proportions, cut to 1.6:1 at most.
fn sized_thumb(image: std::sync::Arc<RenderImage>, height: f32) -> Div {
    let size = image.size(0);
    let width = (size.width.0 as f32 / size.height.0 as f32 * height).min(height * 1.6).max(1.);
    div().h(px(height)).w(px(width)).flex_shrink_0().overflow_hidden().rounded_md().child(img(image).w(px(width)).h(px(height)).object_fit(ObjectFit::Contain))
}

/// A thumbnail: the image at 32 px tall (about 51 px wide at most), or a quiet square while there is nothing to show.
fn thumb_div(thumb: Option<std::sync::Arc<RenderImage>>, t: &Theme) -> AnyElement {
    match thumb {
        Some(image) => sized_thumb(image, 32.).into_any_element(),
        None => div().size(px(24.)).rounded_md().bg(t.line).into_any_element(),
    }
}

fn send_from_field(app: &mut Shell, project: &str, cx: &mut Context<Shell>) {
    let Some(text) = composer::message_to_send(&app.chat_field.read(cx).text()) else { return };
    app.chat_field.update(cx, |f, cx| f.clear(cx));
    let _ = app.chat_follow.on_own_message();
    app.chat_scroll.scroll_to_bottom();
    app.dispatch(Msg::SetDraft(project.to_owned(), text), cx);
    app.dispatch(Msg::SendDraft(project.to_owned()), cx);
}

fn px_size(v: f32) -> Pixels {
    px(v)
}
