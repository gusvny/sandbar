use super::*;
use crate::previews;
use crate::sent::SentFile;
use crate::ui::filecard::{self, Card};
use crate::viewer::Target;

pub const PICTURE_HEIGHT: f32 = 96.;

pub struct Held {
    pub images: std::collections::BTreeMap<String, std::sync::Arc<RenderImage>>,
    pub unreadable: std::collections::BTreeSet<String>,
    pub copied: Option<String>,
    pub thumbs: std::collections::BTreeMap<String, crate::ui::previews::Thumb>,
    pub scale: f32,
}

pub(super) fn held(app: &mut Shell, pictures_key: &str, items: &[ChatItem], cx: &mut Context<Shell>) -> Held {
    let mut held = Held { images: Default::default(), unreadable: Default::default(), copied: app.copied_path.as_ref().filter(|(_, at)| now_ms() - at < crate::ui::chat::FLASH_MS).map(|(p, _)| p.clone()), thumbs: Default::default(), scale: app.pictures.scale() };
    for item in items {
        if let ChatItem::Assistant { parts, .. } = item {
            for f in assistant_files(parts).filter(|f| !f.is_picture() && !f.path.is_empty()) {
                let shows = || previews::wants(&f.path) || Target::of(&f.path).is_some();
                let thumb = match previews::refusal(f.bytes).filter(|_| shows()) {
                    Some(message) => crate::ui::previews::Thumb { size: Some(f.bytes), message: Some(message), image: None },
                    None if previews::wants(&f.path) => app.preview(&f.path, cx),
                    None => continue,
                };
                held.thumbs.insert(f.id.clone(), thumb);
            }
            for f in assistant_files(parts).filter(|f| f.is_picture()) {
                if let Some(image) = app.picture(pictures_key, &f.id, crate::pictures::BUBBLE_HEIGHT) {
                    held.images.insert(f.id.clone(), image);
                }
                if app.pictures.unreadable(pictures_key, &f.id) {
                    held.unreadable.insert(f.id.clone());
                }
            }
        }
    }
    held
}

pub(super) fn files_block(held: &Held, pictures_key: &str, project: &str, files: &[SentFile], t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let pictures: Vec<&SentFile> = files.iter().filter(|f| f.is_picture()).collect();
    let others: Vec<&SentFile> = files.iter().filter(|f| !f.is_picture()).collect();
    let mut col = div().flex().flex_col().gap_2().w_full().min_w_0().items_start();
    if !pictures.is_empty() {
        let mut grid = div().flex().flex_wrap().items_start().gap_2().w_full();
        for f in &pictures {
            grid = grid.child(picture_tile(held, pictures_key, f, t, cx));
        }
        col = col.child(grid);
    }
    if !others.is_empty() {
        let mut row = div().flex().flex_wrap().gap_2().w_full();
        for f in &others {
            let thumb = held.thumbs.get(&f.id).cloned().unwrap_or_default();
            let picture = thumb.image.map(|image| {
                let size = image.size(0);
                (image, size.width.0 as f32 / held.scale, size.height.0 as f32 / held.scale)
            });
            row = row.child(filecard::card(Card {
                key: f.id.clone(),
                name: f.name.clone(),
                badge: f.badge(),
                kind: Some(filecard::kind_word(f.kind())),
                size: f.size_words(),
                note: f.note.clone(),
                path: Some(f.path.clone()).filter(|p| !p.is_empty()),
                view: Some((project.to_owned(), f.path.clone())).filter(|(_, path)| !path.is_empty() && thumb.message.is_none() && Target::of(path).is_some()),
                hint: None,
                copied: held.copied.as_deref() == Some(f.path.as_str()),
                picture,
                message: thumb.message,
            }, t, cx));
        }
        col = col.child(row);
    }
    col.into_any_element()
}

fn picture_tile(held: &Held, chat_key: &str, f: &SentFile, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let image = held.images.get(&f.id).cloned();
    let unreadable = held.unreadable.contains(&f.id);
    let id = f.id.clone();
    let selector = format!("sent-picture-{id}");
    match image {
        Some(image) => {
            let size = image.size(0);
            let width = (size.width.0 as f32 / size.height.0 as f32 * PICTURE_HEIGHT).clamp(24., PICTURE_HEIGHT * 1.6);
            let source = PictureSource::Attachment { chat: chat_key.to_owned(), id: f.id.clone(), name: f.name.clone() };
            div().id(ElementId::Name(format!("sent-picture-{id}").into())).debug_selector(move || selector.clone()).cursor_pointer()
                .h(px(PICTURE_HEIGHT)).w(px(width)).flex_shrink_0().overflow_hidden().rounded_md().border_1().border_color(t.line)
                .child(img(image).w(px(width)).h(px(PICTURE_HEIGHT)).object_fit(ObjectFit::Contain))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::OpenPicture(source.clone()), cx)))
                .into_any_element()
        }
        None => div()
            .id(ElementId::Name(format!("sent-picture-{id}").into()))
            .debug_selector(move || selector.clone())
            .h(px(48.))
            .px_3()
            .flex()
            .items_center()
            .gap_2()
            .rounded_md()
            .border_1()
            .border_color(t.line)
            .bg(t.panel)
            .child(label(if unreadable { strings::t("chat.sent.unreadable").to_owned() } else { f.name.clone() }, px(12.), t.muted))
            .into_any_element(),
    }
}
