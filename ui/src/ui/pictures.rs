use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use gpui::RenderImage;

use crate::pictures::{self, Budget, Key};

pub struct Pictures {
    scale: f32,
    budget: Budget<Arc<RenderImage>>,
    renamed: BTreeMap<(String, String), String>,
    asked: BTreeMap<(String, String), BTreeSet<u32>>,
    pending: BTreeMap<(String, String), BTreeSet<u32>>,
    unreadable: BTreeSet<(String, String)>,
    deferred: BTreeSet<(String, String)>,
    released: Vec<Arc<RenderImage>>,
}

impl Default for Pictures {
    fn default() -> Pictures {
        Pictures::new()
    }
}

fn resolved<'a>(renamed: &'a BTreeMap<(String, String), String>, chat: &str, picture: &'a str) -> &'a str {
    renamed.get(&(chat.to_owned(), picture.to_owned())).map(String::as_str).unwrap_or(picture)
}

impl Pictures {
    pub fn new() -> Pictures {
        Pictures { scale: 1., budget: Budget::new(pictures::BUDGET_BYTES), renamed: BTreeMap::new(), asked: BTreeMap::new(), pending: BTreeMap::new(), unreadable: BTreeSet::new(), deferred: BTreeSet::new(), released: Vec::new() }
    }

    pub fn set_scale(&mut self, scale: f32) {
        self.scale = scale;
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn set_cap(&mut self, cap: usize) {
        self.budget = Budget::new(cap);
    }

    pub fn held(&self, chat: &str, picture: &str, height: u32) -> Option<Arc<RenderImage>> {
        self.budget.peek(&Key::new(chat, resolved(&self.renamed, chat, picture), height)).cloned()
    }

    pub fn drawn(&mut self, chat: &str, picture: &str, height: u32) {
        let key = Key::new(chat, resolved(&self.renamed, chat, picture), height);
        if self.budget.get(&key).is_some() {
            return;
        }
        let id = (chat.to_owned(), key.picture);
        if !self.pending.contains_key(&id) && !self.unreadable.contains(&id) && !self.deferred.contains(&id) {
            self.asked.entry(id).or_default().insert(height);
        }
    }

    pub fn get(&mut self, chat: &str, picture: &str, height: u32) -> Option<Arc<RenderImage>> {
        let held = self.held(chat, picture, height);
        self.drawn(chat, picture, height);
        held
    }

    pub fn take_asked(&mut self) -> BTreeMap<(String, String), BTreeSet<u32>> {
        std::mem::take(&mut self.asked)
    }

    pub fn reading(&mut self, chat: &str, picture: &str, heights: BTreeSet<u32>) {
        self.pending.entry((chat.to_owned(), picture.to_owned())).or_default().extend(heights);
    }

    pub fn wanted(&mut self, chat: &str, picture: &str) -> BTreeSet<u32> {
        self.pending.remove(&(chat.to_owned(), picture.to_owned())).unwrap_or_default()
    }

    pub fn landed(&mut self, chat: &str, picture: &str) {
        self.pending.remove(&(chat.to_owned(), picture.to_owned()));
    }

    pub fn unreadable(&self, chat: &str, picture: &str) -> bool {
        self.unreadable.contains(&(chat.to_owned(), picture.to_owned()))
    }

    pub fn not_readable(&mut self, chat: &str, picture: &str) {
        let id = (chat.to_owned(), picture.to_owned());
        self.pending.remove(&id);
        self.asked.remove(&id);
        self.unreadable.insert(id);
    }

    pub fn keep(&mut self, chat: &str, picture: &str, height: u32, image: Arc<RenderImage>, bytes: usize) {
        let picture = resolved(&self.renamed, chat, picture).to_owned();
        if let Some(old) = self.budget.insert(Key::new(chat, &picture, height), image, bytes) {
            self.released.push(old);
        }
    }

    pub fn rekey(&mut self, chat: &str, from: &str, to: &str) {
        let moved: Vec<(u32, Arc<RenderImage>)> = self.budget.keys().into_iter().filter(|k| k.chat == chat && k.picture == from).filter_map(|k| self.budget.remove(&k).map(|image| (k.height, image))).collect();
        for (height, image) in moved {
            let bytes = image.as_bytes(0).map_or(0, <[u8]>::len);
            self.budget.insert(Key::new(chat, to, height), image, bytes);
        }
        self.renamed.insert((chat.to_owned(), from.to_owned()), to.to_owned());
    }

    pub fn thin(&mut self, shown: Option<&str>, still_drawn: &BTreeSet<String>) -> Vec<Arc<RenderImage>> {
        let renamed = &self.renamed;
        let keep = |k: &Key| k.chat.starts_with("file:") || k.chat == crate::ui::previews::CHAT || (Some(k.chat.as_str()) == shown && still_drawn.contains(resolved(renamed, &k.chat, &k.picture)));
        let gone = self.budget.retain(keep);
        let live = |chat: &str, picture: &str| chat.starts_with("file:") || (Some(chat) == shown && still_drawn.contains(resolved(renamed, chat, picture)));
        self.asked.retain(|(chat, picture), _| live(chat, picture));
        self.pending.retain(|(chat, picture), _| live(chat, picture));
        self.unreadable.retain(|(chat, picture)| live(chat, picture));
        self.deferred.retain(|(chat, picture)| Some(chat.as_str()) == shown && still_drawn.contains(resolved(renamed, chat, picture)));
        self.renamed.retain(|(chat, from), to| Some(chat.as_str()) == shown && still_drawn.contains(to.as_str()) && still_drawn.contains(from.as_str()));
        gone
    }

    pub fn over(&mut self, still_drawn: &BTreeSet<String>) -> Vec<Arc<RenderImage>> {
        let keys = self.budget.over();
        keys.iter().filter(|k| still_drawn.contains(k.picture.as_str())).for_each(|k| {
            self.deferred.insert((k.chat.clone(), k.picture.clone()));
        });
        keys.iter().filter_map(|k| self.budget.remove(k)).collect()
    }

    pub fn take_released(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.released)
    }

    pub fn bytes_held(&self) -> usize {
        self.budget.held()
    }

    pub fn len(&self) -> usize {
        self.budget.len()
    }

    pub fn is_empty(&self) -> bool {
        self.budget.is_empty()
    }

    pub fn keys(&self) -> Vec<(String, String, u32)> {
        self.budget.keys().into_iter().map(|k| (k.chat, k.picture, k.height)).collect()
    }

    pub fn size_of(&self, chat: &str, picture: &str, height: u32) -> Option<(u32, u32)> {
        let key = Key::new(chat, resolved(&self.renamed, chat, picture), height);
        self.budget.peek(&key).map(|image| {
            let size = image.size(0);
            (size.width.0 as u32, size.height.0 as u32)
        })
    }
}
