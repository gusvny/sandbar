use gpui::*;
use sandbar_ui_core::previews::{self, Plan};
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::ui::app::Shell;

pub const CHAT: &str = "preview";
pub const HEIGHT: u32 = 96;
const AT_ONCE: usize = 4;

#[derive(Default, Clone)]
pub struct Thumb {
    pub size: Option<u64>,
    pub message: Option<String>,
    pub image: Option<Arc<RenderImage>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Record {
    Pending,
    Known { bytes: u64 },
    Refused { bytes: u64 },
    Cached { key: String, bytes: u64 },
    Failed,
}

#[derive(Default)]
pub struct Previews {
    pub home: PathBuf,
    pub records: BTreeMap<String, Record>,
    pub runs: u64,
    waiting: VecDeque<String>,
    running: usize,
}

struct Landed {
    record: Record,
    image: Option<(Arc<RenderImage>, usize)>,
    made: bool,
}

impl Previews {
    pub fn new(home: PathBuf) -> Previews {
        Previews { home, ..Default::default() }
    }

    fn ask(&mut self, path: &str, scale: f32, cx: &mut Context<Shell>) {
        self.records.insert(path.to_owned(), Record::Pending);
        if self.running < AT_ONCE {
            self.start(path, scale, cx);
        } else {
            self.waiting.push_back(path.to_owned());
        }
    }

    fn start(&mut self, path: &str, scale: f32, cx: &mut Context<Shell>) {
        self.running += 1;
        let home = self.home.clone();
        let path = path.to_owned();
        let asked = path.clone();
        cx.spawn(async move |this, cx| {
            let landed = cx.background_executor().spawn(async move { work(&home, Path::new(&asked), scale) }).await;
            this.update(cx, |app, cx| app.preview_landed(&path, landed, cx)).ok();
        })
        .detach();
    }
}

impl Shell {
    pub fn preview(&mut self, path: &str, cx: &mut Context<Self>) -> Thumb {
        let scale = self.pictures.scale();
        let Some(record) = self.previews.records.get(path).cloned() else {
            self.previews.ask(path, scale, cx);
            return Thumb::default();
        };
        let image = self.pictures.held(CHAT, path, HEIGHT);
        if image.is_none() && matches!(record, Record::Cached { .. }) {
            self.previews.ask(path, scale, cx);
        }
        let bytes = match &record {
            Record::Known { bytes } | Record::Refused { bytes } | Record::Cached { bytes, .. } => Some(*bytes),
            Record::Pending | Record::Failed => None,
        };
        let message = match &record {
            Record::Refused { bytes } => previews::refusal(*bytes),
            _ => None,
        };
        Thumb { size: bytes, message, image }
    }

    fn preview_landed(&mut self, path: &str, landed: Landed, cx: &mut Context<Self>) {
        self.previews.running -= 1;
        if let Some((image, weight)) = landed.image {
            self.pictures.keep(CHAT, path, HEIGHT, image, weight);
        }
        self.previews.runs += u64::from(landed.made);
        self.previews.records.insert(path.to_owned(), landed.record);
        let scale = self.pictures.scale();
        while self.previews.running < AT_ONCE {
            let Some(next) = self.previews.waiting.pop_front() else { break };
            self.previews.start(&next, scale, cx);
        }
        cx.notify();
    }
}

fn picture(data: &[u8], scale: f32) -> Option<(Arc<RenderImage>, usize)> {
    let frame = crate::pictures::thumbnail(data, crate::pictures::device_height(HEIGHT, scale))?;
    let weight = crate::pictures::bytes_of(&frame);
    Some((Arc::new(RenderImage::new([frame])), weight))
}

fn work(home: &Path, file: &Path, scale: f32) -> Landed {
    let (key, bytes, make) = match previews::plan(home, file) {
        Plan::Missing => return Landed { record: Record::Failed, image: None, made: false },
        Plan::Size { bytes } => return Landed { record: Record::Known { bytes }, image: None, made: false },
        Plan::Refused { bytes } => return Landed { record: Record::Refused { bytes }, image: None, made: false },
        Plan::Load { key, bytes } => (key, bytes, false),
        Plan::Make { key, bytes } => (key, bytes, true),
    };
    let cache = previews::cached(home, &key);
    let decode = |data: &Option<Vec<u8>>| data.as_deref().and_then(|data| picture(data, scale));
    let mut made = make;
    let mut data = if make { generate(file, &cache) } else { std::fs::read(&cache).ok() };
    let mut image = decode(&data);
    if image.is_none() && !make {
        let _ = std::fs::remove_file(&cache);
        made = true;
        data = generate(file, &cache);
        image = decode(&data);
    }
    Landed { record: if image.is_some() { Record::Cached { key, bytes } } else { Record::Failed }, image, made }
}

#[cfg(all(target_os = "macos", not(feature = "ui-tests")))]
fn generate(file: &Path, cache: &Path) -> Option<Vec<u8>> {
    previews::render(file, cache, &previews::Renderer::quick_look())
}

#[cfg(not(all(target_os = "macos", not(feature = "ui-tests"))))]
fn generate(_file: &Path, _cache: &Path) -> Option<Vec<u8>> {
    None
}
