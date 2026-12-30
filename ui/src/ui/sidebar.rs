//! The session sidebar: a narrow column on the left of the chat pane, one row per session
//! (an icon and the name), New session at the foot, and the edge on its right that sets
//! its width. Views only read state and dispatch actions; every word comes from the
//! string table.

use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::botlook;
use crate::ui::record;
use crate::sidebar::{self, Kind, SidebarRow};
use crate::ui::app::{SidebarDown, SidebarOpen, SidebarUp};
use crate::state::*;
use crate::strings;
use crate::ui::app::Shell;
use crate::ui::kit;
use crate::ui::parts::*;
use crate::ui::theme::{Theme, fade, hex};

pub fn render(app: &mut Shell, project: &str, cx: &mut Context<Shell>) -> AnyElement {
    let t = app.theme;
    let rows = app.state.sidebar_rows(project);
    let has_project = !project.is_empty();
    let colour = hex(colour_hex(&app.state.cfg, project));
    let focus = app.sidebar_focus.clone();
    let mut list: Vec<AnyElement> = Vec::new();
    if rows.is_empty() {
        list.push(label(strings::t("sidebar.no_sessions"), px(12.), fade(t.muted, 0.8)).px_2().py_1().into_any_element());
    }
    for (i, r) in rows.iter().enumerate() {
        app.sidebar_row_index = if app.state.sidebar_selected.as_deref() == Some(r.id.as_str()) { Some(i) } else { app.sidebar_row_index };
        list.push(row(app, project, r, colour, &t, cx).into_any_element());
    }
    // The selected row (if any) is scrolled into view on the keys.
    if app.sidebar_scroll_pending > 0 {
        if let Some(i) = app.sidebar_row_index.take() {
            app.sidebar_scroll_pending -= 1;
            app.sidebar_scroll.scroll_to_item(i);
        }
    }
    let can_new = has_project;
    let p = project.to_owned();
    div()
        .size_full()
        .flex()
        .flex_col()
        .min_h_0()
        .track_focus(&focus)
        .key_context("Sidebar")
        .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, window, _| window.focus(&this.sidebar_focus)))
        .on_action(cx.listener(|this, _: &SidebarUp, _, cx| this.sidebar_key(SidebarKey::Up, cx)))
        .on_action(cx.listener(|this, _: &SidebarDown, _, cx| this.sidebar_key(SidebarKey::Down, cx)))
        .on_action(cx.listener(|this, _: &SidebarOpen, _, cx| this.sidebar_key(SidebarKey::Open, cx)))
        .child(div().id("sidebar-list").flex().flex_col().flex_1().min_h_0().overflow_scroll().track_scroll(&app.sidebar_scroll).p(px(6.)).pt(px(6.)).gap(px(2.)).children(list))
        .child(
            div()
                .flex_shrink_0()
                .p(px(6.))
                .pt(px(2.))
                .border_t_1()
                .border_color(t.line)
                .flex()
                .flex_row()
                .gap(px(2.))
                .child(new_session_row(can_new, &t, cx, &p))
                // New bot stands beside New session, and only when the control plane answered
                // the project's bot list: a server without the route shows no such control.
                .children(app.state.bots_supported(project).then(|| new_bot_row(can_new, &t, cx, &p))),
        )
        .into_any_element()
}

/// The foot of the sidebar: New session, quiet and disabled (with the reason) while no
/// project is selected.
fn new_session_row(can_new: bool, t: &Theme, cx: &mut Context<Shell>, project: &str) -> AnyElement {
    let p = project.to_owned();
    let base = div()
        .id("sidebar-new-session")
        .debug_selector(|| "sidebar-new-session".to_owned())
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .justify_center()
        .gap(px(5.))
        .px(px(6.))
        .h(px(40.))
        .rounded_md()
        .text_color(t.muted)
        .when(can_new, |d| d.cursor_pointer().hover(|s| s.bg(t.panel)))
        .child(div().size(px(18.)).flex_shrink_0().flex().items_center().justify_center().child(label("+", px(15.), if can_new { t.muted } else { fade(t.muted, 0.5) })))
        .child(label(strings::t("sidebar.new_session"), px(12.5), if can_new { t.text } else { fade(t.muted, 0.5) }).min_w_0().whitespace_nowrap().overflow_hidden().text_ellipsis());
    if can_new {
        return base.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| crate::ui::sessions::new_session(this, &p, cx))).into_any_element();
    }
    base.tooltip(|_, cx| tip(strings::t("sidebar.need_project"), cx)).into_any_element()
}

/// The entry beside New session: a second kind of session, the bot. It opens the sheet;
/// the control plane creates it and the bot's own session opens.
fn new_bot_row(can_new: bool, t: &Theme, cx: &mut Context<Shell>, project: &str) -> AnyElement {
    let p = project.to_owned();
    let base = div()
        .id("sidebar-new-bot")
        .debug_selector(|| "sidebar-new-bot".to_owned())
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .justify_center()
        .gap(px(5.))
        .px(px(6.))
        .h(px(40.))
        .rounded_md()
        .text_color(t.muted)
        .when(can_new, |d| d.cursor_pointer().hover(|s| s.bg(t.panel)))
        .child(div().size(px(18.)).flex_shrink_0().flex().items_center().justify_center().child(label("◆", px(13.), if can_new { t.violet } else { fade(t.violet, 0.5) })))
        .child(label(strings::t("bot.new"), px(12.5), if can_new { t.text } else { fade(t.muted, 0.5) }).min_w_0().whitespace_nowrap().overflow_hidden().text_ellipsis());
    if can_new {
        return base.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::OpenNewBot(p.clone()), cx))).into_any_element();
    }
    base.tooltip(|_, cx| tip(strings::t("sidebar.need_project"), cx)).into_any_element()
}

/// One row: the icon, the name. Clicking opens the session; a double-click renames inline
/// (as the dropdown's rows do); hover shows the "⋯" menu; a turn running shows a dot. A
/// bot's row shows its own status word where a person's row has that dot.
fn row(app: &mut Shell, project: &str, r: &SidebarRow, colour: Hsla, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let on = r.on;
    let (p, i) = (project.to_owned(), r.id.clone());
    let (p3, i3) = (project.to_owned(), r.id.clone());
    let (p4, i4) = (project.to_owned(), r.id.clone());
    let row_for = r.id.clone();
    let base = div()
        .id(ElementId::Name(format!("sb-{}", r.id).into()))
        .debug_selector(move || format!("sidebar-row-{row_for}"))
        .group(SharedString::from(format!("sbrow-{}", r.id)))
        .flex()
        .items_center()
        .gap(px(9.))
        .px(px(8.))
        .when(r.kind != Kind::Bot, |d| d.h(px(56.)))
        .flex_shrink_0()
        .rounded_lg()
        .cursor_pointer()
        .when(on, |d| d.bg(t.tint(t.accent, 0.1)))
        .hover(|s| s.bg(t.panel))
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.dispatch(Msg::SidebarSelect(Some(i.clone())), cx);
            if this.state.editing_of(&p).is_none() {
                // Picking a session shows the chat, whatever tab was open (the current
                // session too: that is the way back from a task or file tab).
                this.dispatch(Msg::OpenTab(p.clone(), CentreTab::Chat), cx);
                this.dispatch(Msg::PickSession(p.clone(), i.clone()), cx);
            }
        }))
        .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, window, cx| {
            if e.click_count >= 2 && this.state.editing_of(&p3).is_none() {
                cx.stop_propagation();
                this.start_rename(&p3, &i3, window, cx);
            }
        }));
    if r.editing {
        set_rename_callbacks(app, project, &r.id, cx);
        return base
            .on_click(|_, _, _| {})
            .child(div().flex_1().min_w_0().px_1().rounded_md().border_1().border_color(t.accent).bg(t.bg).child(app.session_field.clone()).text_size(px(12.5)))
            .into_any_element();
    }
    if r.kind == Kind::Bot {
        return bot_card(app, base, r, colour, t, cx).into_any_element();
    }
    let work_tip = r.work.as_ref().map(|w| w.tip.join("\n"));
    let tip_text: Option<String> = match (r.queue_tip.clone(), work_tip) {
        (Some(queue), Some(work)) => Some(format!("{queue}\n{work}")),
        (Some(queue), None) => Some(queue),
        (None, work) => work,
    };
    let name = label(sidebar::fit_title(&r.title, app.state.sidebar_width()), px(13.), if r.kind == Kind::Super || r.on { t.text } else { fade(t.text, 0.85) }).flex_1().min_w_0().whitespace_nowrap().overflow_hidden().font_weight(if r.kind == Kind::Super { FontWeight::SEMIBOLD } else { FontWeight::NORMAL });
    let title = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .flex_1()
        .min_w_0()
        .children((r.kind == Kind::Bot && r.waiting > 0).then(|| label(r.waiting.to_string(), px(12.), t.violet).font_family("Menlo").font_weight(FontWeight::SEMIBOLD).flex_shrink_0()))
        .child(name);
    let menu_for = r.id.clone();
    let menu = div()
        .id(ElementId::Name(format!("sbmenu-{}", r.id).into()))
        .debug_selector(move || format!("sbmenu-{menu_for}"))
        .visible()
        .opacity(0.)
        .group_hover(SharedString::from(format!("sbrow-{}", r.id)), |s| s.opacity(1.))
        .px(px(3.))
        .py(px(2.))
        .rounded_md()
        .text_color(t.muted)
        .cursor_pointer()
        .hover(|s| s.bg(fade(t.text, 0.08)))
        .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            this.dispatch(Msg::SidebarSelect(Some(i4.clone())), cx);
            this.dispatch(Msg::OpenMenu(TabMenu::Session { project: p4.clone(), id: i4.clone(), x: e.position.x.into(), y: e.position.y.into() }), cx)
        }))
        .child(label("⋯", px(12.), t.muted));
    let drawn = base
        .relative()
        .child(icon(r, colour, t))
        .child(title)
        // The busy dot and the "⋯" menu sit over the row's end, so the name keeps the
        // width; the fit rule leaves room for them.
        .child(
            div()
                .absolute()
                .right(px(4.))
                .top_0()
                .bottom_0()
                .flex()
                .items_center()
                .gap(px(3.))
                .child(
                    div().w(px(12.)).flex().justify_center().children((r.busy).then(|| {
                        let dot_for = r.id.clone();
                        div().debug_selector(move || format!("sb-dot-{dot_for}")).child(run_dot(t.warn)).into_any_element()
                    })),
                )
                .child(menu),
        );
    let drawn = match tip_text {
        Some(text) => drawn.tooltip(move |_, cx| tip(text.clone(), cx)),
        None => drawn,
    };
    drawn.into_any_element()
}

const CARD_PAD_X: Pixels = px(8.);
const CARD_PAD_Y: Pixels = px(6.);
const CARD_GAP: Pixels = px(2.);
const STATUS_SLOT: f32 = 56.;

fn bot_card(app: &mut Shell, base: Stateful<Div>, r: &SidebarRow, colour: Hsla, t: &Theme, cx: &mut Context<Shell>) -> Stateful<Div> {
    let menu_for = r.id.clone();
    let menu = div()
        .id(ElementId::Name(format!("sbmenu-{}", r.id).into()))
        .debug_selector(move || format!("sbmenu-{menu_for}"))
        .visible()
        .opacity(0.)
        .group_hover(SharedString::from(format!("sbrow-{}", r.id)), |s| s.opacity(1.))
        .px(px(3.))
        .py(px(2.))
        .rounded_md()
        .text_color(t.muted)
        .cursor_pointer()
        .hover(|s| s.bg(fade(t.text, 0.08)))
        .on_mouse_down(MouseButton::Left, {
            let p4 = app.state.selected_id().unwrap_or_default();
            let i4 = r.id.clone();
            cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.dispatch(Msg::SidebarSelect(Some(i4.clone())), cx);
                this.dispatch(Msg::OpenMenu(TabMenu::Session { project: p4.clone(), id: i4.clone(), x: e.position.x.into(), y: e.position.y.into() }), cx)
            })
        })
        .child(label("⋯", px(12.), t.muted));
    let own = bot_colour(r, t);
    let name = label(sidebar::fit_title(&r.title, app.state.sidebar_width()), px(13.), own).min_w_0().whitespace_nowrap().overflow_hidden().text_ellipsis();
    let name_row = div()
        .w_full()
        .flex()
        .items_center()
        .gap(px(6.))
        .debug_selector(|| "sb-name-row".to_owned())
        .child(icon(r, colour, t))
        .children((r.waiting > 0).then(|| label(r.waiting.to_string(), px(12.), own).font_family("Menlo").font_weight(FontWeight::SEMIBOLD).flex_shrink_0()))
        .child(div().flex_1().min_w_0().child(name))
        .children(r.bot_status.map(|status| {
            div().flex_shrink_0().w(px(STATUS_SLOT)).flex().justify_end().child(label(strings::t(status.word()), px(11.), own).font_family("Menlo").whitespace_nowrap())
        }));

    let mut card = base
        .relative()
        .flex_col()
        .justify_center()
        .gap(CARD_GAP)
        .px(CARD_PAD_X)
        .py(CARD_PAD_Y)
        .child(name_row)
        .child(
            div().absolute().right(px(4.)).top_0().bottom_0().flex().items_center().child(menu),
        );
    if !r.goal.trim().is_empty() {
        card = card.child(
            div().w_full().min_w_0().child(label(r.goal.trim().to_owned(), px(11.), t.muted).line_height(px(14.)).line_clamp(2).whitespace_normal()),
        );
    }
    let counts = (r.bot_running + r.bot_queued > 0).then_some((r.bot_running, r.bot_queued));
    let branch = r.work.as_ref().map(|w| w.line.clone()).unwrap_or_else(|| crate::bot::branch(&r.title));
    let line = sidebar::card_line(&branch, counts.map(|c| c.0), counts.map(|c| c.1), app.state.sidebar_width());
    card = card.child(
        div()
            .w_full()
            .min_w_0()
            .debug_selector({ let id = r.id.clone(); move || format!("sb-branch-line-{id}") })
            .child(label(line, px(11.), t.muted).font_family("Menlo").line_height(px(14.)).whitespace_nowrap().overflow_hidden()),
    );
    let tip_text: Option<String> = match (r.queue_tip.clone(), r.work.as_ref().map(|w| w.tip.join("\n"))) {
        (Some(queue), Some(work)) => Some(format!("{queue}\n{work}")),
        (Some(queue), None) => Some(queue),
        (None, work) => work,
    };
    let drawn = card;
    match tip_text {
        Some(text) => drawn.tooltip(move |_, cx| tip(text.clone(), cx)),
        None => drawn,
    }
}

fn bot_colour(r: &SidebarRow, t: &Theme) -> Hsla {
    t.bot_colour(r.look.unwrap_or_else(|| botlook::of_name(&r.title)).colour)
}

/// The icon of a row: ordinary, a quiet circle tinted with the project colour carrying
/// the first letter; super, a filled accent-coloured rounded square with the same small
/// mark for every super agent.
fn icon(r: &SidebarRow, colour: Hsla, t: &Theme) -> Div {
    if r.kind == Kind::Bot {
        let look = r.look.unwrap_or_else(|| botlook::of_name(&r.title));
        return div().flex_shrink_0().w(px(26.)).h(px(24.)).flex().items_center().justify_center().child(kit::bot_mark(look.mark, t.bot_colour(look.colour), px(9.)));
    }
    if r.kind == Kind::Super {
        return div()
            .flex_shrink_0()
            .size(px(26.))
            .rounded(px(7.))
            .bg(t.accent)
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(14.))
            .font_weight(FontWeight::BOLD)
            .text_color(gpui::white())
            .child(record::wrap("✦", SharedString::from("✦")));
    }
    div()
        .flex_shrink_0()
        .size(px(26.))
        .rounded_full()
        .bg(fade(colour, 0.16))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(colour)
        .child(record::wrap(SharedString::from(r.letter.clone()), SharedString::from(r.letter.clone())))
}

fn set_rename_callbacks(app: &mut Shell, project: &str, id: &str, cx: &mut Context<Shell>) {
    let (p, i) = (project.to_owned(), id.to_owned());
    let (p2, i2) = (project.to_owned(), id.to_owned());
    app.session_field.update(cx, |f, _| {
        f.on_submit = Some(std::rc::Rc::new(move |text, window, cx| {
            let text = text.to_owned();
            if let Some(Some(shell)) = window.root::<Shell>() {
                let (p, i) = (p.clone(), i.clone());
                let (p, i) = (p.clone(), i.clone());
                shell.update(cx, |app, cx| app.rename_submit(&p, &i, &text, cx));
            }
        }));
        f.on_escape = Some(std::rc::Rc::new(move |window, cx| {
            if let Some(Some(shell)) = window.root::<Shell>() {
                let (p, i) = (p2.clone(), i2.clone());
                shell.update(cx, |app, cx| app.rename_cancel(&p, &i, cx));
            }
        }));
    });
}

/// The divider on the sidebar's right: a 12 px hit area with a hairline in its middle,
/// highlighted on hover and while dragged; the width changes live and is stored when the
/// drag ends; a double-click resets it. The move and up listeners are registered while
/// painting whenever a drag is on (see the rail grip for why).
pub fn grip(app: &mut Shell, _window: &mut Window, cx: &mut Context<Shell>) -> AnyElement {
    let t = app.theme;
    let dragging = app.sidebar_drag.is_some();
    // The move and up listeners are registered while painting (see the rail grip: the window
    // only accepts them in the paint phase, and they must be in place before every event).
    let weak = cx.weak_entity();
    let weak_up = cx.weak_entity();
    div()
        .id("sidebar-grip")
        .w(px(8.))
        .flex_shrink_0()
        .h_full()
        .flex()
        .justify_center()
        .group("sidebar-grip")
        .cursor(CursorStyle::ResizeLeftRight)
        .tooltip(|_, cx| tip(strings::t("sidebar.grip"), cx))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                if e.click_count >= 2 {
                    this.sidebar_drag = None;
                    this.send(Msg::SidebarReset, cx);
                    cx.notify();
                    return;
                }
                this.sidebar_drag = Some((e.position.x.into(), this.state.sidebar_width()));
                cx.notify();
            }),
        )
        .child(div().w(px(1.)).h_full().bg(if dragging { t.accent } else { t.line }).group_hover("sidebar-grip", |s| s.bg(t.accent)))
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
                        weak.update(cx, |this, cx| this.sidebar_move(ev.position.x.into(), f32::from(window.viewport_size().width), cx)).ok();
                    }
                });
                let weak = weak_up.clone();
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _window, cx| {
                    if phase == DispatchPhase::Capture {
                        weak.update(cx, |this, cx| {
                            if this.sidebar_drag.take().is_some() {
                                this.send(Msg::SidebarDragEnd, cx);
                            }
                            cx.notify();
                        }).ok();
                    }
                });
            },
        ))
        .into_any_element()
}
