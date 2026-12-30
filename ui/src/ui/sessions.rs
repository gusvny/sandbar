//! Session rows of the chat header's dropdown (the sidebar has its own compact rows):
//! title, the role when the project has several, when it started, a dot while a turn runs,
//! a "⋯" menu (Rename, End session) and a double-click that renames inline.

use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::sessionlist::{self, SessionRow};
use crate::state::*;
use crate::strings;
use crate::ui::app::Shell;
use crate::ui::parts::*;
use crate::ui::theme::Theme;

pub fn rows_of(app: &Shell, project: &str, chat: &ChatState) -> Vec<SessionRow> {
    let roles = app.state.selected_project().map(|p| p.roles()).unwrap_or_default();
    sessionlist::rows(app.state.sessions.get(project).map(Vec::as_slice).unwrap_or(&[]), chat.session_id.as_deref(), app.state.editing_of(project).map(|(id, _)| id.as_str()), &app.state.cfg, &roles)
}

/// New session: the project's only role at once, else the role chips in the chat.
pub fn new_session(this: &mut Shell, project: &str, cx: &mut Context<Shell>) {
    let p = this.state.selected_project().cloned();
    match p.as_ref().and_then(|p| p.new_session_role()) {
        Some(role) => {
            this.picking_role = false;
            this.dispatch(Msg::NewSession(project.to_owned(), role), cx);
        }
        None => {
            this.picking_role = !this.picking_role;
            cx.notify();
        }
    }
}

/// One session row. Clicking opens the session; a double-click opens the inline rename.
/// While its title is edited the row shows the single-line field instead.
pub fn row(app: &mut Shell, project: &str, r: &SessionRow, _chat: &ChatState, t: &Theme, cx: &mut Context<Shell>, dense: bool) -> AnyElement {
    let on = r.on;
    let ended = !on && app.state.sessions.get(project).is_some_and(|ss| ss.iter().any(|s| s.id == r.id && s.ended));
    let dim = if ended { 0.55 } else { 1.0 };
    let (p, i) = (project.to_owned(), r.id.clone());
    let (p2, i2) = (project.to_owned(), r.id.clone());
    let base = div()
        .id(ElementId::Name(format!("sess-{}-{}", if dense { "d" } else { "r" }, r.id).into()))
        .flex()
        .items_center()
        .gap_2()
        .px(px(if dense { 10. } else { 8. }))
        .py(px(if dense { 3. } else { 4. }))
        .rounded_md()
        .cursor_pointer()
        .when(on, |d| d.bg(t.tint(t.accent, 0.07)))
        .hover(|s| s.bg(t.panel))
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            if this.state.editing_of(&p).is_none() {
                this.dispatch(Msg::PickSession(p.clone(), i.clone()), cx);
            }
        }))
        .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, window, cx| {
            if e.click_count >= 2 && this.state.editing_of(&p2).is_none() {
                cx.stop_propagation();
                this.start_rename(&p2, &i2, window, cx);
            }
        }));
    if r.editing {
        // Enter saves and Esc cancels through the field's callbacks; the Shell's focus-out
        // listener saves when the field is left.
        let project3 = project.to_owned();
        let id2 = r.id.clone();
        let project5 = project.to_owned();
        let id5 = r.id.clone();
        app.session_field.update(cx, |f, _| {
            f.on_submit = Some(std::rc::Rc::new(move |text, window, cx| {
                let text = text.to_owned();
                if let Some(Some(shell)) = window.root::<Shell>() {
                    let (p, i) = (project3.clone(), id2.clone());
                    shell.update(cx, |app, cx| app.rename_submit(&p, &i, &text, cx));
                }
            }));
            f.on_escape = Some(std::rc::Rc::new(move |window, cx| {
                if let Some(Some(shell)) = window.root::<Shell>() {
                    let (p, i) = (project5.clone(), id5.clone());
                    shell.update(cx, |app, cx| app.rename_cancel(&p, &i, cx));
                }
            }));
        });
        let refused = _chat.rename_error.as_ref().is_some_and(|(id, _)| *id == r.id);
        return base
            .on_click(|_, _, _| {})
            .flex_wrap()
            .child(div().size(px(6.)).flex_shrink_0())
            .child(div().flex_1().min_w_0().px_1().rounded_md().border_1().border_color(if refused { t.bad } else { t.accent }).bg(t.bg).child(app.session_field.clone()).text_size(px(13.)))
            .child(label(strings::t("session.name_hint"), px(11.), t.muted).flex_shrink_0())
            .children(_chat.rename_error.as_ref().filter(|(id, _)| *id == r.id).map(|(_, msg)| {
                div().w_full().pl(px(14.)).py_1().flex().items_start().gap_2()
                    .child(label(strings::t("session.name_taken"), px(11.5), t.bad).whitespace_normal().min_w_0())
                    .child(mono(msg.clone()).text_size(px(11.)).text_color(t.muted).whitespace_normal().min_w_0())
            }))
            .into_any_element();
    }
    base
        .children((r.busy).then(|| run_dot(t.warn)))
        .children((!r.busy).then(|| div().size(px(6.)).flex_shrink_0()))
        .child(label(r.title.clone(), px(13.), if on { t.text } else { t.muted }).min_w_0().whitespace_nowrap().overflow_hidden().opacity(dim))
        .children((!r.role.is_empty()).then(|| label(r.role.clone(), px(11.), t.muted).flex_shrink_0().opacity(dim)))
        .child(div().flex_1())
        .child(label(r.time.clone(), px(11.5), t.muted).flex_shrink_0().opacity(dim))
        .children((!dense).then(|| row_menu(app, project, r, t, cx)))
        .into_any_element()
}

/// The "⋯" of a rail row: Rename and End session.
pub fn row_menu(app: &mut Shell, project: &str, r: &SessionRow, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let ended = app.state.sessions.get(project).is_some_and(|ss| ss.iter().any(|s| s.id == r.id && s.ended));
    let (p, i) = (project.to_owned(), r.id.clone());
    div()
        .id(ElementId::Name(format!("sess-menu-{}", r.id).into()))
        .px_1()
        .rounded_md()
        .text_color(t.muted)
        .cursor_pointer()
        .hover(|s| s.bg(t.bg))
        .opacity(if ended { 0.4 } else { 1.0 })
        .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            this.dispatch(Msg::OpenMenu(TabMenu::Session { project: p.clone(), id: i.clone(), x: e.position.x.into(), y: e.position.y.into() }), cx)
        }))
        .child(label("⋯", px(13.), t.muted))
        .into_any_element()
}
