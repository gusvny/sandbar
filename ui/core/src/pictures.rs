use std::collections::{BTreeMap, BTreeSet};

use image::Frame;

use crate::attach::Attachment;
use crate::state::{AssistantPart, ChatItem, ChatState};

pub const CHIP_HEIGHT: u32 = 32;
pub const BUBBLE_HEIGHT: u32 = 96;
pub const VIEW_HEIGHT: u32 = 1600;
pub const MAX_RATIO: f32 = 1.6;
pub const BUDGET_BYTES: usize = 256 << 20;

pub fn device_height(height: u32, scale: f32) -> u32 {
    ((height as f32 * scale).round() as u32).max(1)
}

pub fn fit_size(width: u32, height: u32, target: u32) -> (u32, u32) {
    let scale = (target as f64 / height as f64).min(MAX_RATIO as f64 * target as f64 / width as f64);
    let w = (width as f64 * scale).round().max(1.) as u32;
    let h = (height as f64 * scale).round().max(1.) as u32;
    (w, h)
}

pub fn thumb_size(data: &[u8], height: u32) -> Option<(u32, u32)> {
    let (w, h) = crate::attach::dimensions(data)?;
    (h > 0 && w > 0).then(|| fit_size(w, h, height))
}

pub fn thumbnail(data: &[u8], height: u32) -> Option<Frame> {
    let (w, h) = thumb_size(data, height)?;
    let image = image::load_from_memory(data).ok()?;
    let mut thumb = image.thumbnail(w, h);
    if (thumb.width(), thumb.height()) != (w, h) {
        thumb = thumb.resize_exact(w, h, image::imageops::FilterType::Triangle);
    }
    let mut bgra = thumb.into_rgba8();
    for pixel in bgra.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(Frame::new(bgra))
}

pub fn bytes_of(frame: &Frame) -> usize {
    frame.buffer().as_raw().len()
}

pub fn referenced(chat: &ChatState) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    for item in &chat.items {
        match item {
            ChatItem::User { attachments, .. } => keys.extend(attachments.iter().cloned()),
            ChatItem::Assistant { parts, .. } => {
                for part in parts {
                    if let AssistantPart::Files(files) = part {
                        keys.extend(files.iter().filter(|f| f.is_picture()).map(|f| f.id.clone()));
                    }
                }
            }
            _ => {}
        }
    }
    for chip in &chat.attachments.items {
        match chip {
            Attachment::Uploading { name } | Attachment::Failed { name, .. } => {
                keys.insert(name.clone());
            }
            Attachment::Ready { id, name, .. } => {
                keys.insert(id.clone());
                keys.insert(name.clone());
            }
        }
    }
    keys
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key {
    pub chat: String,
    pub picture: String,
    pub height: u32,
}

impl Key {
    pub fn new(chat: &str, picture: &str, height: u32) -> Key {
        Key { chat: chat.to_owned(), picture: picture.to_owned(), height }
    }
}

#[derive(Debug)]
struct Entry<V> {
    value: V,
    bytes: usize,
    shown: u64,
}

#[derive(Debug)]
pub struct Budget<V> {
    cap: usize,
    bytes: usize,
    clock: u64,
    entries: BTreeMap<Key, Entry<V>>,
}

impl<V> Budget<V> {
    pub fn new(cap: usize) -> Budget<V> {
        Budget { cap, bytes: 0, clock: 0, entries: BTreeMap::new() }
    }

    pub fn cap(&self) -> usize {
        self.cap
    }

    pub fn held(&self) -> usize {
        self.bytes
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn insert(&mut self, key: Key, value: V, bytes: usize) -> Option<V> {
        let clock = self.clock;
        let old = self.entries.insert(key, Entry { value, bytes, shown: clock });
        self.bytes += bytes;
        old.map(|old| {
            self.bytes -= old.bytes;
            old.value
        })
    }

    pub fn get(&mut self, key: &Key) -> Option<&V> {
        self.clock += 1;
        self.entries.get_mut(key).map(|e| {
            e.shown = self.clock;
            &e.value
        })
    }

    pub fn peek(&self, key: &Key) -> Option<&V> {
        self.entries.get(key).map(|e| &e.value)
    }

    pub fn remove(&mut self, key: &Key) -> Option<V> {
        self.entries.remove(key).map(|old| {
            self.bytes -= old.bytes;
            old.value
        })
    }

    pub fn retain(&mut self, keep: impl Fn(&Key) -> bool) -> Vec<V> {
        let gone: Vec<Key> = self.entries.keys().filter(|k| !keep(k)).cloned().collect();
        gone.into_iter().filter_map(|k| self.remove(&k)).collect()
    }

    pub fn over(&self) -> Vec<Key> {
        if self.bytes <= self.cap {
            return Vec::new();
        }
        let mut order: Vec<(&Key, u64, usize)> = self.entries.iter().map(|(k, e)| (k, e.shown, e.bytes)).collect();
        order.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(b.0)));
        let mut excess = self.bytes - self.cap;
        let mut gone = Vec::new();
        for (k, _, bytes) in order {
            gone.push(k.clone());
            excess = excess.saturating_sub(bytes);
            if excess == 0 {
                break;
            }
        }
        gone
    }

    pub fn keys(&self) -> Vec<Key> {
        self.entries.keys().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn orca() -> Vec<u8> {
        std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/orca.png")).unwrap()
    }

    #[test]
    fn a_thumbnail_is_decoded_at_the_height_it_is_drawn_at_not_at_its_own_size() {
        let data = orca();
        assert_eq!(crate::attach::dimensions(&data), Some((400, 300)));
        let chip = thumbnail(&data, CHIP_HEIGHT).unwrap();
        assert_eq!((chip.buffer().width(), chip.buffer().height()), (43, 32));
        let bubble = thumbnail(&data, BUBBLE_HEIGHT).unwrap();
        assert_eq!((bubble.buffer().width(), bubble.buffer().height()), (128, 96));
        assert_eq!(bytes_of(&bubble), 128 * 96 * 4, "the bytes are the thumbnail's, not the picture's 400 x 300 x 4");
        assert_eq!(thumb_size(&data, BUBBLE_HEIGHT), Some((128, 96)));
    }

    #[test]
    fn a_wide_picture_is_drawn_inside_the_box_and_a_tall_one_keeps_its_height() {
        assert_eq!(fit_size(3000, 1000, 96), (154, 51));
        assert_eq!(fit_size(1170, 2532, 96), (44, 96));
        assert_eq!(fit_size(400, 300, 32), (43, 32));
        assert_eq!(device_height(96, 1.), 96);
        assert_eq!(device_height(96, 2.), 192);
        assert_eq!(device_height(32, 1.5), 48);
    }

    #[test]
    fn bytes_that_are_not_a_picture_make_no_thumbnail() {
        assert!(thumbnail(b"not a picture", 96).is_none());
        assert!(thumb_size(b"not a picture", 96).is_none());
    }

    #[test]
    fn the_budget_lets_go_of_the_least_recently_shown_and_never_holds_more_than_the_cap() {
        let mut budget: Budget<&str> = Budget::new(1000);
        let (a, b, c) = (Key::new("s", "a", 96), Key::new("s", "b", 96), Key::new("s", "c", 96));
        budget.insert(a.clone(), "a", 400);
        budget.insert(b.clone(), "b", 400);
        assert_eq!(budget.held(), 800);
        assert!(budget.over().is_empty());
        budget.get(&a);
        budget.get(&b);
        budget.insert(c.clone(), "c", 400);
        assert_eq!(budget.held(), 1200);
        assert_eq!(budget.over(), vec![a.clone()], "the one shown least recently, though the newest was only kept");
        assert_eq!(budget.remove(&a), Some("a"));
        assert_eq!(budget.held(), 800);
        budget.get(&b);
        budget.get(&c);
        budget.insert(a.clone(), "a", 400);
        assert_eq!(budget.over(), vec![b.clone()], "and again the least recently shown");
        budget.remove(&b);
        budget.insert(Key::new("s", "d", 32), "d", 1000);
        assert_eq!(budget.held(), 1800);
        let gone = budget.over();
        assert_eq!(gone.len(), 2, "as many as bring it back under the cap: {gone:?}");
        for k in gone {
            budget.remove(&k);
        }
        assert!(budget.held() <= 1000 && budget.over().is_empty());
        assert_eq!(budget.len(), 1);
    }

    #[test]
    fn a_copy_kept_again_replaces_the_one_before_and_the_sweep_returns_what_it_lets_go() {
        let mut budget: Budget<u8> = Budget::new(100);
        let key = Key::new("s", "a", 96);
        assert_eq!(budget.insert(key.clone(), 1, 10), None);
        assert_eq!(budget.insert(key.clone(), 2, 20), Some(1));
        assert_eq!(budget.held(), 20);
        budget.insert(Key::new("other", "a", 96), 3, 30);
        let gone = budget.retain(|k| k.chat == "s");
        assert_eq!(gone, vec![3]);
        assert_eq!(budget.keys(), vec![key]);
        assert_eq!(budget.get(&Key::new("s", "a", 96)), Some(&2));
        assert_eq!(budget.get(&Key::new("s", "gone", 96)), None);
    }

    #[test]
    fn the_pictures_a_chat_still_draws_are_its_rows_attachments_and_its_chips() {
        let chat = ChatState {
            items: vec![
                crate::state::person_message(0, "look".into(), vec!["att-1".into()], false, None),
                ChatItem::User { id: Some(7), at: String::new(), text: "again".into(), attachments: vec!["att-1".into(), "att-2".into()], steered: false, delivery: None, sent_after: 0 },
                ChatItem::Assistant {
                    id: Some(8), at: String::new(), status: Some("done".into()), usage: None, turns: None, live: false, meter: None,
                    parts: vec![AssistantPart::Files(vec![crate::sent::SentFile { id: "sent-1".into(), media_type: "image/png".into(), ..Default::default() }, crate::sent::SentFile { id: "sent-2".into(), media_type: "model/3mf".into(), ..Default::default() }])],
                },
            ],
            attachments: crate::attach::Attachments {
                items: vec![
                    Attachment::Uploading { name: "paste-3.png".into() },
                    Attachment::Ready { id: "att-4".into(), name: "paste-4.png".into(), media_type: "image/png".into(), bytes: 10 },
                    Attachment::Failed { name: "paste-5.png".into(), message: "no".into() },
                ],
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(referenced(&chat), BTreeSet::from(["att-1".to_owned(), "att-2".to_owned(), "att-4".to_owned(), "sent-1".to_owned(), "paste-3.png".to_owned(), "paste-4.png".to_owned(), "paste-5.png".to_owned()]), "the pictures the assistant sent are kept too, its other files are not pictures");
    }
}
