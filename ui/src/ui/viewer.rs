pub mod assets;

use std::cell::RefCell;
use std::rc::Rc;

use gpui::*;

use crate::state::{AssistantPart, ChatItem, CentreTab, Effect, Msg};
use crate::strings;
use crate::ui::app::Shell;
use crate::ui::live::{self, ViewerFrame};
use crate::ui::markdown;
use crate::ui::parts::*;
use crate::ui::theme::Theme;
use crate::viewer::{self, Kind, Target};

pub fn script_for(effect: &Effect) -> Option<(String, String)> {
    match effect {
        Effect::ViewerGo { path, page } => Some((path.clone(), viewer::go(*page))),
        Effect::ViewerReset { path } => Some((path.clone(), viewer::reset())),
        Effect::ViewerWire { path, on } => Some((path.clone(), viewer::wire(*on))),
        _ => None,
    }
}

pub fn tab_of_key(key: &str) -> Option<CentreTab> {
    key.strip_prefix("viewer:").map(|path| CentreTab::Viewer { path: path.to_owned() })
}

fn control(id: &'static str, word: String, t: &Theme, on_click: impl Fn(&mut Shell, &ClickEvent, &mut Window, &mut Context<Shell>) + 'static, cx: &mut Context<Shell>) -> Stateful<Div> {
    div().id(id).debug_selector(move || id.to_string()).on_click(cx.listener(on_click)).child(button(word, t))
}

fn toolbar(shell: &Shell, target: &Target, path: &str, cx: &mut Context<Shell>) -> Stateful<Div> {
    let t = shell.theme;
    let shown = shell.state.viewer.pages.get(path).copied();
    let rows = shell.state.viewer.rows.get(path).and_then(|rows| strings::rows_line(rows.shown, rows.total));
    let wire = shell.state.viewer.wire.contains(path);
    let copy = path.to_owned();
    let open = copy.clone();
    let reveal = copy.clone();
    let prev = copy.clone();
    let next = path.to_owned();
    let reset = path.to_owned();
    let toggle = path.to_owned();
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x_3()
        .gap_y_1()
        .px(px(20.))
        .py_2()
        .border_b_1()
        .border_color(t.line)
        .flex_shrink_0()
        .id("viewer-toolbar")
        .debug_selector(|| "viewer-toolbar".into())
        .child(label(target.name(), px(13.), t.text).min_w_0().truncate())
        .child(muted(target.kind.word(), &t))
        .children(rows.map(|line| div().id("viewer-rows").debug_selector(|| "viewer-rows".into()).child(muted(line, &t)).child(crate::ui::filecard::marked("viewer-rows".to_owned()))))
        .child(
            div().ml_auto().flex().flex_wrap().items_center().justify_end().gap_2()
                .children(target.kind.is_paged().then(|| {
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(control("viewer-prev", "‹".into(), &t, move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::ViewerTurn { path: prev.clone(), delta: -1 }, cx), cx))
                        .child(div().id("viewer-page-no").debug_selector(|| "viewer-page-no".into()).child(label(shown.map(|p| strings::tf("file.page", &[("n", &(p.at + 1).to_string()), ("of", &p.of.to_string())])).unwrap_or_else(|| strings::t("rail.loading").to_owned()), px(12.5), t.muted)).font_family("Menlo"))
                        .child(control("viewer-next", "›".into(), &t, move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::ViewerTurn { path: next.clone(), delta: 1 }, cx), cx))
                }))
                .children(target.kind.is_model().then(|| control("viewer-reset", strings::t("file.reset_view").to_owned(), &t, move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::ViewerReset { path: reset.clone() }, cx), cx)))
                .children(target.kind.is_model().then(|| control("viewer-wire", strings::t(if wire { "file.solid" } else { "file.wireframe" }).to_owned(), &t, move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::ViewerWire { path: toggle.clone(), on: !wire }, cx), cx)))
                .child(control("viewer-open", strings::t("file.open").to_owned(), &t, move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::OpenPath(open.clone()), cx), cx))
                .child(control("viewer-reveal", strings::t("file.reveal").to_owned(), &t, move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::RevealPath(reveal.clone()), cx), cx))
                .child(control("viewer-copy-path", strings::t("file.copy_path").to_owned(), &t, move |_, _: &ClickEvent, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone())), cx))
                .child(control("viewer-close", strings::t("file.close").to_owned(), &t, |this, _: &ClickEvent, _, cx| this.dispatch(Msg::CloseActiveTab, cx), cx)),
        )
}

fn failed_card(why: &str, t: &Theme) -> AnyElement {
    div().id("viewer-failed").debug_selector(|| "viewer-failed".into()).p_5().flex().flex_col().gap_2().child(label(strings::t("file.not_shown"), px(13.), t.text)).children((!why.is_empty()).then(|| mono(why.to_owned()).text_color(t.muted))).into_any_element()
}

fn markdown_toolbar(shell: &Shell, target: &Target, path: &str, text: Option<&str>, cx: &mut Context<Shell>) -> Stateful<Div> {
    let t = shell.theme;
    let open = path.to_owned();
    let reveal = path.to_owned();
    let copy = path.to_owned();
    let selection = shell.md_selection.clone();
    let fallback = text.unwrap_or_default().to_owned();
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x_3()
        .gap_y_1()
        .px(px(20.))
        .py_2()
        .border_b_1()
        .border_color(t.line)
        .flex_shrink_0()
        .id("viewer-toolbar")
        .debug_selector(|| "viewer-toolbar".into())
        .child(label(target.name(), px(13.), t.text).min_w_0().truncate())
        .child(muted(target.kind.word(), &t))
        .child(
            div().ml_auto().flex().flex_wrap().items_center().justify_end().gap_2()
                .child(control("md-view-open-external", strings::t("file.open_external").to_owned(), &t, move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::OpenPath(open.clone()), cx), cx))
                .child(control("md-view-copy", strings::t("copy.copy").to_owned(), &t, move |_, _: &ClickEvent, _, cx| {
                    let selected = selection.borrow().text().unwrap_or_else(|| fallback.clone());
                    if !selected.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(selected));
                    }
                }, cx))
                .child(control("md-view-reveal", strings::t("file.reveal").to_owned(), &t, move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::RevealPath(reveal.clone()), cx), cx))
                .child(control("md-view-copy-path", strings::t("file.copy_path").to_owned(), &t, move |_, _: &ClickEvent, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone())), cx))
                .child(control("viewer-close", strings::t("file.close").to_owned(), &t, |this, _: &ClickEvent, _, cx| this.dispatch(Msg::CloseActiveTab, cx), cx)),
        )
}

fn markdown_tab(shell: &mut Shell, target: &Target, path: &str, window: &mut Window, cx: &mut Context<Shell>) -> AnyElement {
    let t = shell.theme;
    let loaded = std::fs::read_to_string(path);
    let bar = markdown_toolbar(shell, target, path, loaded.as_deref().ok(), cx);
    let body = match &loaded {
        Err(err) => div().flex_1().min_h_0().child(failed_card(&err.to_string(), &t)).into_any_element(),
        Ok(text) => {
            shell.md_selection.borrow_mut().begin_frame();
            let doc = Rc::new(RefCell::new(crate::selection::document(&[ChatItem::Assistant {
                id: None,
                at: String::new(),
                parts: vec![AssistantPart::Text(text.clone())],
                status: None,
                usage: None,
                turns: None,
                live: false,
                meter: None,
            }])));
            let version = crate::selection::header_hash(text, path);
            shell.md_selection.borrow_mut().set_document(doc, version);
            let ui = shell.md_selection.clone();
            let blocks = crate::markdown::parse(text);
            let children = markdown::render_selected(&blocks, 14., t.text, None, &t, shell, window, cx, "md-view", &ui, 0, None, None);
            div()
                .id("md-view-body")
                .debug_selector(|| "md-view-body".into())
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .px(px(24.))
                        .py_4()
                        .max_w(px(820.))
                        .children(children)
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| {
                            if let Some(point) = this.md_selection.borrow().hit(e.position) {
                                if e.click_count >= 2 {
                                    this.md_selection.borrow_mut().select_word(point);
                                } else {
                                    this.md_selection.borrow_mut().begin(point);
                                }
                                cx.notify();
                            }
                        }))
                        .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                            if this.md_selection.borrow().dragging {
                                if let Some(point) = this.md_selection.borrow().hit(e.position) {
                                    this.md_selection.borrow_mut().extend(point);
                                    cx.notify();
                                }
                            }
                        }))
                        .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| {
                            this.md_selection.borrow_mut().end();
                            cx.notify();
                        })),
                )
                .into_any_element()
        }
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .min_h_0()
        .debug_selector(|| "md-view-page".into())
        .child(bar)
        .child(body)
        .into_any_element()
}

pub fn render_tab(shell: &mut Shell, path: &str, window: &mut Window, cx: &mut Context<Shell>) -> AnyElement {
    let t = shell.theme;
    let Some(target) = Target::of(path) else {
        return div().size_full().flex().flex_col().child(label(path.to_owned(), px(13.), t.text)).child(failed_card("", &t)).into_any_element();
    };
    if target.kind == Kind::Markdown {
        return markdown_tab(shell, &target, path, window, cx);
    }
    let bar = toolbar(shell, &target, path, cx);
    let body = match shell.state.viewer.failed.get(path) {
        Some(why) => failed_card(why, &t),
        None => {
            let native = shell.live_native.clone();
            let tx = shell.tx.clone();
            let theme = if t.dark { "dark" } else { "light" };
            let covered = shell.state.sheet.is_some() || shell.state.menu.is_some() || shell.state.live.tooltip;
            let shown = target.clone();
            div()
                .id("viewer-page")
                .debug_selector(|| "viewer-page".into())
                .flex_1()
                .min_h_0()
                .relative()
                .child(canvas(|_, _, _| (), move |bounds, _, _, _| {
                    crate::ui::record::mark("viewer-page", bounds);
                    live::viewer_show(&native, ViewerFrame { target: shown.clone(), theme, covered, bounds }, tx.clone());
                }).absolute().inset_0())
                .into_any_element()
        }
    };
    div().size_full().flex().flex_col().min_h_0().child(bar).child(body).into_any_element()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_viewer_tab_key_roundtrips_for_markdown_and_other_targets() {
        for path in ["/data/attachments/notes.md", "/data/attachments/notes.MARKDOWN", "/tmp/paper.pdf", "/tmp/part.stl"] {
            let tab = crate::state::CentreTab::Viewer { path: path.to_owned() };
            assert_eq!(super::tab_of_key(&tab.key()), Some(tab), "{path}");
        }
        assert!(super::tab_of_key("chat").is_none());
    }
}
