use gpui::*;
use std::sync::Arc;

use crate::sent::Kind;
use crate::state::Msg;
use crate::strings;
use crate::ui::parts::*;
use crate::ui::theme::Theme;

use crate::ui::app::Shell;

pub struct Card {
    pub key: String,
    pub name: String,
    pub badge: String,
    pub kind: Option<&'static str>,
    pub size: String,
    pub note: Option<String>,
    pub path: Option<String>,
    pub view: Option<(String, String)>,
    pub hint: Option<String>,
    pub copied: bool,
    pub picture: Option<(Arc<RenderImage>, f32, f32)>,
    pub message: Option<String>,
}

pub fn kind_word(kind: Kind) -> &'static str {
    match kind {
        Kind::Picture => "picture",
        Kind::Text => "text",
        Kind::Sheet => "document",
        Kind::Archive => "archive",
        Kind::Model => "model",
        Kind::Media => "media",
        Kind::File => "file",
    }
}

fn badge(word: &str, key: &str, t: &Theme) -> AnyElement {
    let name = format!("file-badge-{key}");
    let mark = name.clone();
    div().debug_selector(move || name.clone()).w(px(40.)).h(px(40.)).flex_shrink_0().flex().items_center().justify_center().rounded_md().border_1().border_color(t.line).bg(t.bg)
        .child(label(word.to_owned(), px(11.), t.muted).font_family("Menlo").font_weight(FontWeight::SEMIBOLD))
        .child(marked(mark))
        .into_any_element()
}

pub(crate) fn marked(name: String) -> AnyElement {
    canvas(|_, _, _| (), move |bounds, _, _, _| crate::ui::record::mark(name.clone(), bounds)).absolute().top(px(0.)).left(px(0.)).size(px(1.)).into_any_element()
}

fn opening(project: &str, path: &str) -> Msg {
    Msg::OpenViewer { project: project.to_owned(), path: std::path::PathBuf::from(path) }
}

fn thumbnail(c: &Card, t: &Theme, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let (image, w, h) = c.picture.clone()?;
    let key = c.key.clone();
    let name = format!("file-thumb-{key}");
    let mark = name.clone();
    let picture = div().debug_selector(move || name.clone()).flex_shrink_0().w(px(w)).h(px(h)).rounded_md().border_1().border_color(t.line).overflow_hidden().child(img(image).size_full().object_fit(ObjectFit::Contain)).child(marked(mark));
    Some(match c.view.clone() {
        Some((project, path)) => {
            let open = opening(&project, &path);
            picture.id(ElementId::Name(format!("file-thumb-{key}").into())).cursor_pointer().on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(open.clone(), cx))).into_any_element()
        }
        None => picture.into_any_element(),
    })
}

fn action_word(word: &str) -> String {
    match word {
        "open" => strings::t("file.open"),
        "reveal" => strings::t("file.reveal"),
        "copy-path" => strings::t("file.copy_path"),
        _ => strings::t("file.save_as"),
    }
    .to_owned()
}

pub fn card(c: Card, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let key = c.key.clone();
    let selector = |word: &'static str| {
        let key = key.clone();
        move || format!("file-{word}-{key}")
    };
    let panel = selector("panel");
    let mut actions = div().flex().items_center().gap_1().flex_wrap();
    if let Some(path) = c.path.clone() {
        let open_msg = match &c.view {
            Some((project, view_path)) => Msg::OpenViewer { project: project.clone(), path: view_path.clone().into() },
            None => Msg::OpenPath(path.clone()),
        };
        for (word, msg) in [
            ("open", open_msg),
            ("reveal", Msg::RevealPath(path.clone())),
            ("copy-path", Msg::CopyPath(path.clone())),
            ("save-as", Msg::SaveFileAs(path.clone(), c.name.clone())),
        ] {
            let selector = selector(word);
            actions = actions.child(
                div().id(ElementId::Name(format!("file-{word}-{}", c.key).into())).debug_selector(selector).cursor_pointer().px_1().py_0p5().rounded_sm().hover(move |s| s.bg(t.line))
                    .child(label(if word == "copy-path" && c.copied { strings::t("copy.copied").to_owned() } else { action_word(word) }, px(11.5), t.muted))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(msg.clone(), cx))),
            );
        }
    }
    div().id(ElementId::Name(format!("file-card-{}", c.key).into())).debug_selector(move || format!("file-card-{key}")).w_full().min_w_0().max_w(px(380.)).flex_shrink_0().flex()
        .child(
            div().debug_selector(panel).w_full().flex().items_start().gap_3().p_2().pr_3().rounded_lg().border_1().border_color(t.line).bg(t.panel)
                .child(thumbnail(&c, t, cx).unwrap_or_else(|| badge(&c.badge, &c.key, t)))
                .child(
                    div().flex().flex_col().gap_0p5().min_w_0().flex_1()
                        .child(match c.view.clone() {
                            Some((project, path)) => {
                                let selector = format!("file-view-{}", c.key);
                                let open = opening(&project, &path);
                                div().id(ElementId::Name(format!("file-view-{}", c.key).into())).debug_selector(move || selector.clone()).cursor_pointer().min_w_0().child(label(c.name.clone(), px(13.), t.text).truncate())
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(open.clone(), cx)))
                                    .into_any_element()
                            }
                            None => label(c.name.clone(), px(13.), t.text).truncate().into_any_element(),
                        })
                        .child(div().flex().items_center().gap_2().flex_wrap().children((!c.size.is_empty()).then(|| label(c.size.clone(), px(11.5), t.muted))).children(c.kind.map(|k| label(k, px(11.5), t.muted))))
                        .children(c.note.as_deref().filter(|n| !n.trim().is_empty()).map(|n| div().min_w_0().child(label(n.to_owned(), px(12.), t.muted).whitespace_normal())))
                        .children(c.message.as_deref().filter(|m| !m.trim().is_empty()).map(|m| div().min_w_0().child(label(m.to_owned(), px(11.5), t.warn).whitespace_normal())))
                        .child(actions)
                        .children(c.hint.map(|h| div().max_w(px(160.)).min_w_0().child(label(h, px(11.5), t.muted).whitespace_normal()))),
                ),
        )
        .into_any_element()
}
