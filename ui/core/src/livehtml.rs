//! Live HTML in the chat: which blocks of a transcript are pages, which of them are near
//! enough to be live, which few of those hold a webview, and what a page may read from disk.
//! Everything here is pure and tested here; the window measures the blocks and draws them
//! (`ui/src/ui/live.rs`), and the AppKit layer (`ui/src/ui/live/mac.rs`) attaches one webview
//! per live block the state names.
//!
//! The rule for content: a page is served from the project workspace through the `sandbar://`
//! scheme and nothing else. The handler that answers it resolves every path against the
//! workspace root and refuses `..`, an absolute path outside it and a symlink leading out
//! of it — the same rule the project file already holds for what the front-end may open.
//! Where there is no workspace root on this machine (a project row without a workspace comes
//! through as an empty path), it refuses everything: a page's own document is still the
//! message's text, but no file of the disk is served for it.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::markdown::Block as MdBlock;
use crate::state::{AssistantPart, ChatItem};

/// The URL scheme the pages live under (`sandbar://ws/…` for the workspace,
/// `sandbar://inline/…` for a block's own document).
pub const SCHEME: &str = "sandbar";
/// How many pages hold a webview at once.
pub const POOL: usize = 2;
/// The live window is the chat viewport grown by this many viewport heights on each side.
pub const MARGIN_SCREENS: f32 = 1.0;
/// How tall a live block is in the chat column (the page scrolls inside it).
pub const BLOCK_HEIGHT: f32 = 480.;
/// How many lines of the HTML the fallback card shows.
pub const CARD_LINES: usize = 6;
/// The longest line the card shows, in characters.
pub const CARD_LINE_CHARS: usize = 120;
/// At most this many bytes of an HTML file are read for the card's lines.
pub const HEAD_BYTES: u64 = 4096;

// ---- the blocks -----------------------------------------------------------------

/// Where a page's content comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A fenced ```html block in an agent message: its text.
    Inline(String),
    /// A message that is only a path to an `.html` file in the workspace.
    File(PathBuf),
}

/// One page of the transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// `live-{item}-{part}-{n}`: the element id, the pool's key and the IPC's route.
    pub key: String,
    pub item: usize,
    /// The assistant part the block sits in.
    pub part: usize,
    /// The block's ordinal among the live blocks of that part.
    pub n: usize,
    /// The file's name, or "HTML page" for an inline block.
    pub title: String,
    /// The first lines of the HTML: what the fallback card shows as text.
    pub head: String,
    pub source: Source,
}

impl Block {
    /// The workspace file the page is, when it is one.
    pub fn file(&self) -> Option<&Path> {
        match &self.source {
            Source::File(path) => Some(path),
            Source::Inline(_) => None,
        }
    }

    /// The document's URL under the scheme: a file block is the workspace file itself; an
    /// inline block is a virtual document whose directory is the workspace root, so its
    /// relative `./x.css` and `./img.png` are read from the workspace like a file's.
    pub fn url(&self, workspace: &Path) -> String {
        match &self.source {
            Source::File(path) => ws_url(workspace, path),
            Source::Inline(_) => format!("{SCHEME}://inline/{}/index.html", self.key),
        }
    }
}

/// A message that is only a path to an `.html` file: one token, ending in `.html`, possibly
/// starting with `./` or `/`, or wrapped in a single pair of backticks. Anything else
/// (a sentence, a list, a fence) is not a page.
pub fn html_path(text: &str) -> Option<String> {
    let t = text.trim();
    let t = t.strip_prefix('`').and_then(|t| t.strip_suffix('`')).unwrap_or(t);
    if t.is_empty() || t.chars().any(char::is_whitespace) || t.contains('`') || t.contains("://") {
        return None;
    }
    let lower = t.to_ascii_lowercase();
    lower.ends_with(".html").then(|| t.to_owned())
}

/// Every page of a transcript, in document order. An inline block is a top-level fenced
/// `html` block of an agent message (a fence inside a list or a quote is left as code); a
/// file block is an agent message that is only the path of an existing `.html` file inside
/// `workspace` — a path that does not resolve there is not a page and stays plain text.
///
/// The pages are rebuilt whenever the transcript changes — every frame while an answer
/// streams — so the block trees come from the transcript's cache when the caller has one: the
/// replies were parsed all over again for the fences alone otherwise (261204).
pub fn blocks(items: &[ChatItem], workspace: &Path) -> Vec<Block> {
    blocks_with(items, workspace, None)
}

/// `blocks`, taking each reply's block tree from `cache` when one is given.
pub fn blocks_with(items: &[ChatItem], workspace: &Path, cache: Option<&std::cell::RefCell<crate::markdown::Cache>>) -> Vec<Block> {
    let mut out = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let ChatItem::Assistant { parts, .. } = item else { continue };
        for (p, part) in parts.iter().enumerate() {
            let AssistantPart::Text(text) = part else { continue };
            if let Some(asked) = html_path(text) {
                if let Some(path) = resolve(workspace, &asked) {
                    let title = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| asked.clone());
                    out.push(Block { key: format!("live-{i}-{p}-0"), item: i, part: p, n: 0, title, head: head_of_file(&path), source: Source::File(path) });
                }
                continue;
            }
            if !text.contains("```") {
                continue;
            }
            let mut n = 0;
            let parsed;
            let tree: &[crate::markdown::Block] = match cache {
                Some(cache) => {
                    parsed = cache.borrow_mut().blocks(text);
                    &parsed[..]
                }
                None => &crate::markdown::parse(text)[..],
            };
            for b in tree {
                if let MdBlock::Code { lang: Some(lang), text: html } = &b {
                    if lang.eq_ignore_ascii_case("html") {
                        out.push(Block { key: format!("live-{i}-{p}-{n}"), item: i, part: p, n, title: crate::strings::t("livehtml.title").to_owned(), head: head_of(html), source: Source::Inline(html.clone()) });
                        n += 1;
                    }
                }
            }
        }
    }
    out
}

/// The first lines of the HTML as plain text: blank lines dropped, each line trimmed to
/// `CARD_LINE_CHARS` characters, at most `CARD_LINES` lines, joined with newlines.
pub fn head_of(html: &str) -> String {
    html.lines().map(str::trim).filter(|l| !l.is_empty()).take(CARD_LINES).map(|l| l.chars().take(CARD_LINE_CHARS).collect::<String>()).collect::<Vec<_>>().join("\n")
}

/// `head_of` over the start of a file (the first `HEAD_BYTES`, cut at a character boundary).
pub fn head_of_file(path: &Path) -> String {
    let Ok(bytes) = std::fs::read(path) else { return String::new() };
    let cut = bytes.len().min(HEAD_BYTES as usize);
    let cut = (0..cut).rev().find(|&i| bytes[i] < 0x80 || bytes[i] >= 0xc0).unwrap_or(cut).max(0);
    let text = String::from_utf8_lossy(&bytes[..cut]);
    head_of(&text)
}

/// `asked` as a file inside `workspace`: inside the root, existing, a file.
pub fn resolve(workspace: &Path, asked: &str) -> Option<PathBuf> {
    let path = within(workspace, asked).ok()?;
    path.is_file().then_some(path)
}

// ---- the workspace path guard ------------------------------------------------------

/// Why a path was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// A `..` component: escapes are refused outright, wherever they would land.
    Escape,
    /// An absolute path, or a symlink, that leads outside the workspace.
    Outside,
    /// Nothing of the kind exists there (the guard never serves what it cannot see).
    NotFound,
    /// There is no workspace to serve from: its root is not a directory on this machine —
    /// empty, as a project row without a workspace comes through, or gone. Nothing can be
    /// inside it, so every path is refused.
    NoWorkspace,
}

/// The path `asked` names inside `workspace`, or the refusal. Relative paths are taken from
/// the workspace root; absolute ones must already be inside it; symlinks are followed, and
/// the file they lead to must still be inside. The answer is the canonical path. The root
/// must itself be there (`Refusal::NoWorkspace` otherwise): a workspace that is not holds
/// nothing, and no path is taken as inside it.
pub fn within(workspace: &Path, asked: &str) -> Result<PathBuf, Refusal> {
    if asked.split('/').any(|c| c == "..") {
        return Err(Refusal::Escape);
    }
    // The root as it really is, and only if it is there. There is no fallback to the path as
    // given: an empty workspace is what a project without one comes as, and an empty path is a
    // root every path is "inside" (`Path::starts_with("")` is always true) — the guard would
    // have served whatever a page named, from the working directory or anywhere at all.
    let root = workspace.canonicalize().map_err(|_| Refusal::NoWorkspace)?;
    let asked_path = Path::new(asked);
    let candidate = if asked_path.is_absolute() { asked_path.to_path_buf() } else { root.join(asked) };
    let real = std::fs::canonicalize(&candidate).map_err(|_| Refusal::NotFound)?;
    if real.starts_with(&root) {
        Ok(real)
    } else {
        Err(Refusal::Outside)
    }
}

/// Encode a path for a URL: every `/`-separated component percent-encoded, the slashes kept
/// (an absolute path keeps its leading one).
pub fn encode_path(path: &Path) -> String {
    path.to_string_lossy().split('/').map(percent_encode).collect::<Vec<_>>().join("/")
}

/// A workspace file's URL: its path relative to the workspace root under `ws` (a file the
/// root does not contain keeps its absolute path, which the guard then refuses).
pub fn ws_url(workspace: &Path, path: &Path) -> String {
    let rel = path.strip_prefix(workspace).unwrap_or(path);
    format!("{SCHEME}://ws/{}", encode_path(rel))
}

fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Decode a percent-encoded path (`%2F` and `%25` included).
pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ---- what a page asks for, and what it gets ------------------------------------

/// A request under the scheme.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// A workspace file, by its path relative to the workspace root (decoded).
    File(String),
    /// The document of inline block `key`.
    Document(String),
    /// A relative asset of inline block `key`, by its path relative to the workspace root.
    Asset(String, String),
}

/// `sandbar://ws/<path>`, `sandbar://inline/<key>/index.html` and
/// `sandbar://inline/<key>/<path>`, as NSURL reports them (absolute, percent-encoded).
pub fn parse(uri: &str) -> Option<Ask> {
    let rest = uri.strip_prefix(SCHEME)?.strip_prefix("://")?;
    let (where_, path) = rest.split_once('/')?;
    let path = path.trim_end_matches('/');
    match where_ {
        "ws" => Some(Ask::File(percent_decode(path))),
        "inline" => {
            let (key, rest) = path.split_once('/')?;
            let key = percent_decode(key);
            if key.is_empty() || !key.starts_with("live-") {
                return None;
            }
            if rest == "index.html" {
                Some(Ask::Document(key))
            } else {
                Some(Ask::Asset(key, percent_decode(rest)))
            }
        }
        _ => None,
    }
}

/// The content of a workspace file by extension, for the `Content-Type` header.
pub fn mime(path: &str) -> &'static str {
    let ext = path.rsplit('/').next().and_then(|p| p.rsplit_once('.')).map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" | "map" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "txt" | "md" => "text/plain; charset=utf-8",
        "xml" => "application/xml",
        "pdf" => "application/pdf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "wasm" => "application/wasm",
        "mp4" | "m4v" => "video/mp4",
        "mp3" | "m4a" => "audio/mpeg",
        _ => "application/octet-stream",
    }
}

/// What a page may read: the workspace root and the inline documents, by key; and where
/// each page's document lives (its URL), by key.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pages {
    pub workspace: PathBuf,
    pub inline: BTreeMap<String, String>,
    pub urls: BTreeMap<String, String>,
}

impl Pages {
    pub fn new(workspace: PathBuf) -> Pages {
        Pages { workspace, ..Default::default() }
    }

    /// Add a page: its document's URL, and its HTML when it is inline.
    pub fn add(&mut self, block: &Block) {
        self.urls.insert(block.key.clone(), block.url(&self.workspace));
        if let Source::Inline(html) = &block.source {
            self.inline.insert(block.key.clone(), html.clone());
        }
    }

    /// The document URL of page `key`.
    pub fn url(&self, key: &str) -> Option<&str> {
        self.urls.get(key).map(String::as_str)
    }
}

/// Answer a scheme request: the file or the document when the guard allows it, a 404 when
/// nothing is there, a 403 when the path is refused.
pub fn respond(pages: &Pages, uri: &str) -> http::Response<Cow<'static, [u8]>> {
    use http::header::CONTENT_TYPE;
    let not_found = |body: &'static str| http::Response::builder().status(404).header(CONTENT_TYPE, "text/plain").body(Cow::Borrowed(body.as_bytes())).unwrap();
    match parse(uri) {
        None => not_found("no such page"),
        Some(Ask::Document(key)) => match pages.inline.get(&key) {
            Some(html) => http::Response::builder().status(200).header(CONTENT_TYPE, mime("index.html")).body(Cow::Owned(html.as_bytes().to_vec())).unwrap(),
            None => not_found("no such page"),
        },
        Some(ask) => {
            let (rel, what) = match ask {
                Ask::File(rel) => (rel.clone(), rel),
                Ask::Asset(_, rel) => (format!("./{rel}"), rel),
                Ask::Document(_) => unreachable!(),
            };
            match within(&pages.workspace, &rel) {
                Ok(path) => match std::fs::read(&path) {
                    Ok(bytes) => http::Response::builder().status(200).header(CONTENT_TYPE, mime(&what)).body(Cow::Owned(bytes)).unwrap(),
                    Err(_) => not_found("not a file"),
                },
                Err(Refusal::Escape | Refusal::Outside | Refusal::NoWorkspace) => http::Response::builder().status(403).header(CONTENT_TYPE, "text/plain").body(Cow::Borrowed(&b"outside the workspace"[..])).unwrap(),
                Err(Refusal::NotFound) => not_found("not found"),
            }
        }
    }
}

/// What the system's `open` is asked to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Open {
    /// A file (a page of the workspace).
    Path(PathBuf),
    Reveal(PathBuf),
    /// A URL the page tried to go to.
    Url(String),
    /// An inline block's HTML, by key and text: written to a file first, then opened.
    Html(String, String),
}

// ---- links ----------------------------------------------------------------------------

/// What a navigation the page asked for should do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Navigation {
    /// Stay in the page, at this URL: the scheme's own pages, `about:`, `data:` and `blob:`
    /// documents. A `file://` URL inside the workspace is rewritten to its scheme URL, so it
    /// is served by the guard and not read by WebKit on its own.
    Stay(String),
    /// A page on the web, or a mail address: the system browser opens it, the page stays
    /// where it is.
    Leave,
    /// Neither: the page stays where it is and nothing is opened. A `file://` outside the
    /// workspace is refused as the guard refuses it as content — `open` would hand the file to
    /// whatever the system runs for its kind, with no browser in between to ask — and so is
    /// any other scheme (`javascript:`, an application's own `x-…://`), which is not the
    /// system browser's to take.
    Refuse,
}

pub fn navigation(workspace: &Path, uri: &str) -> Navigation {
    if let Some(rest) = uri.strip_prefix("file://") {
        return match within(workspace, &percent_decode(rest)) {
            Ok(path) => Navigation::Stay(ws_url(workspace, &path)),
            Err(_) => Navigation::Refuse,
        };
    }
    let scheme = uri.split_once(':').map(|(s, _)| s.to_ascii_lowercase());
    match scheme.as_deref() {
        Some(s) if s == SCHEME => {
            if parse(uri).is_some() {
                Navigation::Stay(uri.to_owned())
            } else {
                Navigation::Refuse
            }
        }
        Some("about") | Some("data") | Some("blob") => Navigation::Stay(uri.to_owned()),
        Some("http") | Some("https") | Some("mailto") => Navigation::Leave,
        _ => Navigation::Refuse,
    }
}

/// How long after a press inside a page the page may still ask for the system browser.
pub const CLICK_WINDOW_MS: f64 = 2000.;

/// Whether a `Leave` the page asked for is followed. The window's navigation handler hears
/// every navigation alike — a link the person clicked, a frame the page loads by itself, a
/// script's redirect — and cannot tell them apart, so it follows one only when it comes
/// while the person is at the page: a press landed inside it `since_ms` ago (or it holds the
/// keyboard, `keyboard`). A page's own iframe or redirect at load then opens nothing.
pub fn followed(since_ms: Option<f64>, keyboard: bool) -> bool {
    keyboard || since_ms.is_some_and(|ms| (0.0..=CLICK_WINDOW_MS).contains(&ms))
}

// ---- the keyboard --------------------------------------------------------------------

/// Whether the keyboard goes back to the window (GPUI's view) when a page holds it and a
/// mouse event lands at `over_page`. A page takes the keyboard when the person clicks in it
/// (that is how its fields take typing); GPUI's view is the window's first responder otherwise,
/// and every key and hover the window gets goes to the first responder. So over a page the
/// page keeps it; a press anywhere else is GPUI's, keyboard included; and the pointer merely
/// leaving the pages hands it back too — the rest of the window's hover follows — unless an
/// editable element of the page is being typed in (`typing`), so a field does not lose what
/// is typed because the pointer wandered. Escape always hands it back (`Ipc::Escape`).
pub fn hand_back(mouse_down: bool, over_page: bool, typing: bool) -> bool {
    match (mouse_down, over_page) {
        (_, true) => false,
        (true, false) => true,
        (false, false) => !typing,
    }
}

// ---- the wheel ------------------------------------------------------------------------

/// The part of a wheel delta the page cannot take, in its CSS pixels: at the top or the
/// bottom edge (or when the page is shorter than its view) that is the whole delta, and
/// near an edge the part past the edge. The same arithmetic as the page's own listener.
pub fn remaining(scroll_top: f32, client_height: f32, scroll_height: f32, dy: f32) -> f32 {
    let room = if dy > 0. { (scroll_height - client_height - scroll_top).max(0.) } else { scroll_top.max(0.) };
    if dy.abs() <= room {
        0.
    } else if dy > 0. {
        dy - room
    } else {
        dy + room
    }
}

/** The chat's side of a wheel delta the page could not take: the chat's new scroll offset
 * and the intent its follow logic reads. The page's `deltaY` is positive downwards (CSS);
 * GPUI's wheel delta is positive upwards, and the chat's offset is 0 at the top and negative
 * once scrolled down (`scroll::reader_offset`), so the page's delta is turned over: a page
 * wheeled past its bottom edge moves the chat on towards the newer messages, exactly as a
 * wheel over the chat itself would, and it stops at the chat's own edges. */
pub fn chat_scroll(offset_y: f32, max: f32, dy: f32) -> (f32, crate::scroll::ScrollIntent) {
    let delta = -dy;
    ((offset_y + delta).max(-max).min(0.), crate::scroll::scroll_intent(delta))
}

/// What the page tells the window over IPC.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ipc {
    /// A wheel delta the page could not take (CSS pixels, positive downwards).
    Wheel(f32),
    /// Esc was pressed in the page.
    Escape,
    /// An editable element of the page gained the focus (`true`) or lost it: while one has
    /// it, the page keeps the keyboard wherever the pointer goes (`hand_back`).
    Typing(bool),
}

/// The IPC payload as the page's script posts it: `{"t":"wheel","dy":12.5}`,
/// `{"t":"esc"}` or `{"t":"typing","v":true}`.
pub fn ipc(body: &str) -> Option<Ipc> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    match v.get("t")?.as_str()? {
        "wheel" => Some(Ipc::Wheel(v.get("dy")?.as_f64()? as f32)),
        "esc" => Some(Ipc::Escape),
        "typing" => Some(Ipc::Typing(v.get("v")?.as_bool()?)),
        _ => None,
    }
}

// ---- the live window and the pool -------------------------------------------------------

/// A block's place in window space: its top and its height (pixels).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub top: f32,
    pub height: f32,
}

impl Rect {
    pub fn new(top: f32, height: f32) -> Rect {
        Rect { top, height }
    }

    pub fn bottom(&self) -> f32 {
        self.top + self.height
    }
}

/// Whether a block is in the live window: its rect meets the viewport grown by `margin`
/// viewport heights on each side.
pub fn in_window(block: Rect, viewport: Rect, margin: f32) -> bool {
    let m = viewport.height * margin;
    block.bottom() > viewport.top - m && block.top < viewport.bottom() + m
}

/// The blocks in the live window, in document order.
pub fn select(blocks: &[(String, Rect)], viewport: Rect, margin: f32) -> Vec<String> {
    blocks.iter().filter(|(_, r)| in_window(*r, viewport, margin)).map(|(k, _)| k.clone()).collect()
}

/// The part of the chat's list a page may be drawn over. The list (the chat's scroll
/// viewport) extends under the composer, which GPUI draws over its foot; a page may be drawn
/// only above it — and above the "new messages" pill while that shows (`pill_top`: its top in
/// window space, `None` when it does not). A native view is always above GPUI's content, so
/// the host view is framed to this and AppKit clips every page at its bottom: nothing of a
/// page covers the composer, and the pill stays above the pages. The live window is measured
/// against it too: what lies under the composer is not in view.
pub fn visible(list: Rect, composer_h: f32, pill_top: Option<f32>) -> Rect {
    let bottom = list.bottom() - composer_h.max(0.);
    let bottom = pill_top.map_or(bottom, |top| bottom.min(top));
    Rect::new(list.top, (bottom - list.top).max(0.))
}

/// The keys that hold a webview: those of `current` still wanted (a live block stays live
/// while it stays in the window), then the wanted ones nearest to the viewport's centre,
/// at most `pool` in all, in document order.
pub fn assign(wanted: &[String], blocks: &[(String, Rect)], viewport: Rect, current: &[String], pool: usize) -> Vec<String> {
    let rect_of = |k: &str| blocks.iter().find(|(b, _)| b == k).map(|(_, r)| *r).unwrap_or(Rect::new(0., 0.));
    let centre = viewport.top + viewport.height / 2.;
    let distance = |k: &str| {
        let r = rect_of(k);
        let mid = r.top + r.height / 2.;
        (mid - centre).abs()
    };
    let mut live: Vec<String> = wanted.iter().filter(|k| current.contains(k)).cloned().collect();
    let mut rest: Vec<String> = wanted.iter().filter(|k| !current.contains(k)).cloned().collect();
    rest.sort_by(|a, b| distance(a).total_cmp(&distance(b)).then_with(|| wanted.iter().position(|k| k == a).cmp(&wanted.iter().position(|k| k == b))));
    for k in rest {
        if live.len() >= pool {
            break;
        }
        live.push(k);
    }
    live.sort_by_key(|k| wanted.iter().position(|w| w == k).unwrap_or(usize::MAX));
    live
}

/// Which pages are live, as the reducer owns it. The window reports what it measured and
/// draws what this says; the native layer attaches exactly `visible`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LiveState {
    /// The (project, session) the state is for; a change clears everything.
    pub for_: Option<(String, Option<String>)>,
    /// The blocks last measured in the live window, in document order.
    pub wanted: Vec<String>,
    /// The keys that hold a webview (at most `POOL`).
    pub live: Vec<String>,
    /// Blocks whose webview could not be attached: they draw the card.
    pub failed: BTreeSet<String>,
    /// A sheet or a menu is open, or a tooltip shows: every page is detached until it closes.
    pub covered: bool,
    /// A GPUI tooltip is showing (the tooltip view says so, `Msg::LiveTooltip`): GPUI content
    /// too, which a native page would cover. The reducer folds it into `covered`.
    pub tooltip: bool,
    /// Esc in a page: the composer takes the focus back on the next frame.
    pub focus_composer: bool,
}

impl LiveState {
    /// The pages the window must show now: the live ones, less the failed ones, none while
    /// something covers the chat.
    pub fn visible(&self) -> Vec<String> {
        if self.covered {
            return Vec::new();
        }
        self.live.iter().filter(|k| !self.failed.contains(*k)).cloned().collect()
    }

    /// Whether `key` is live (and would be shown but for a sheet).
    pub fn is_live(&self, key: &str) -> bool {
        self.live.iter().any(|k| k == key)
    }

    /// No chat is on screen (another centre tab, another session or project, no project at
    /// all): nothing is wanted, live or failed. What covers the chat and what the window is
    /// asked for next (the composer's focus) are not about the pages and stay.
    pub fn clear(&mut self) {
        self.wanted.clear();
        self.live.clear();
        self.failed.clear();
    }
}

// ---- what the native layer does with the webviews --------------------------------------

/// A page's webview as the last sync left it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub key: String,
    /// Whether the webview is in the host view's hierarchy. A page hidden for a cover keeps
    /// its slot (and its page state) and is shown again when the cover goes.
    pub attached: bool,
}

/// One thing the native layer does this sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// Put the webview into the host view (it was just made, or hidden for a cover).
    Show(String),
    /// Take the webview out of the host view and keep it (the chat is covered).
    Hide(String),
    /// The page is no longer live: its webview goes, with its page state.
    Drop(String),
}

/// The webviews the window keeps, by page, as the last sync left them. The native layer
/// makes a webview (`insert`) and does what `reconcile` says; the state lives here so the
/// decisions are the same in a window without webviews (the real-event tests).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Slots {
    pub entries: Vec<Slot>,
}

impl Slots {
    pub fn has(&self, key: &str) -> bool {
        self.entries.iter().any(|s| s.key == key)
    }

    /// Whether `key`'s webview is in the host view.
    pub fn attached(&self, key: &str) -> bool {
        self.entries.iter().any(|s| s.key == key && s.attached)
    }

    /// A page's webview was made; the next `reconcile` shows it.
    pub fn insert(&mut self, key: &str) {
        self.entries.push(Slot { key: key.to_owned(), attached: false });
    }

    /// Bring the hierarchy in line with what the reducer shows. Every visible page's webview
    /// is in the host view (one hidden for a sheet, a menu or a tooltip comes back when it
    /// closes); every other live page's webview is out of it but kept (the chat is covered);
    /// a page that is no longer live is dropped with its page state. The changes, in the
    /// slots' order, drops first.
    pub fn reconcile(&mut self, live: &[String], visible: &[String]) -> Vec<Change> {
        let mut changes = Vec::new();
        let mut i = 0;
        while i < self.entries.len() {
            if live.contains(&self.entries[i].key) {
                i += 1;
            } else {
                changes.push(Change::Drop(self.entries.remove(i).key));
            }
        }
        for slot in &mut self.entries {
            let want = visible.contains(&slot.key);
            if want && !slot.attached {
                slot.attached = true;
                changes.push(Change::Show(slot.key.clone()));
            } else if !want && slot.attached {
                slot.attached = false;
                changes.push(Change::Hide(slot.key.clone()));
            }
        }
        changes
    }

    /// The chat is not on screen (another centre tab is, or no project is left): nothing is
    /// live and nothing is shown, so every webview goes — the ones in the host view and the
    /// ones kept out for a cover alike — with their page state. Nothing of a page may stay
    /// over whatever the centre shows now: a native view is always above GPUI's content.
    pub fn away(&mut self) -> Vec<Change> {
        self.reconcile(&[], &[])
    }
}

/// Record what the window measured: the wanted set follows, and the pool is reassigned
/// only when the wanted set changed (a live block keeps its webview while it stays in the
/// window, however it moves in it).
pub fn layout(state: &mut LiveState, for_: (String, Option<String>), viewport: Rect, blocks: &[(String, Rect)]) -> bool {
    let wanted = select(blocks, viewport, MARGIN_SCREENS);
    if state.for_.as_ref() != Some(&for_) {
        state.for_ = Some(for_);
        state.clear();
    }
    if wanted == state.wanted {
        return false;
    }
    state.wanted = wanted.clone();
    state.live = assign(&wanted, blocks, viewport, &state.live, POOL);
    state.failed.retain(|k| wanted.contains(k));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sandbar-live-tests-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // The root as it really is: on a Mac the temp directory is behind a symlink (`/var`
        // is `/private/var`), and the guard answers canonical paths — a file made under the
        // root as given would not compare equal to the one the guard resolves it to.
        dir.canonicalize().unwrap()
    }

    fn write(root: &Path, rel: &str, text: &str) -> PathBuf {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    // ---- the live window and the pool ----

    #[test]
    fn a_block_is_live_inside_the_viewport_grown_by_one_screen() {
        let viewport = Rect::new(100., 700.);
        // In view.
        assert!(in_window(Rect::new(300., 480.), viewport, 1.0));
        // Just above the viewport's top, within a screen: live.
        assert!(in_window(Rect::new(-500., 480.), viewport, 1.0), "its bottom (−20) is inside the window, which starts at 100 − 700");
        // A screen away and past it: not live.
        assert!(!in_window(Rect::new(-1100., 480.), viewport, 1.0), "its bottom (−620) is above the window's top (−600)");
        // Below the viewport: live until a screen past its bottom.
        assert!(in_window(Rect::new(1400., 480.), viewport, 1.0), "the window ends at 800 + 700 = 1500; the block's top is at 1400");
        assert!(!in_window(Rect::new(1600., 480.), viewport, 1.0));
        // A block straddling the viewport's bottom edge.
        assert!(in_window(Rect::new(790., 480.), viewport, 1.0));
    }

    #[test]
    fn the_wanted_set_keeps_document_order_and_the_pool_keeps_two_nearest_the_centre() {
        let viewport = Rect::new(0., 700.);
        let blocks = vec![
            ("a".to_owned(), Rect::new(-600., 480.)),
            ("b".to_owned(), Rect::new(100., 480.)),
            ("c".to_owned(), Rect::new(900., 480.)),
            ("d".to_owned(), Rect::new(3000., 480.)),
        ];
        assert_eq!(select(&blocks, viewport, 1.0), vec!["a", "b", "c"], "d is a screen past the window");

        // Nothing live yet: the two nearest the viewport's centre (350) are b (340) and a
        // (−360 → 710 away) rather than c (1140 → 790 away), and the pool is in document order.
        let live = assign(&["a".to_owned(), "b".to_owned(), "c".to_owned()], &blocks, viewport, &[], 2);
        assert_eq!(live, vec!["a", "b"]);

        // a leaves the window; it loses its webview and c, now the only candidate, takes it.
        let wanted = vec!["b".to_owned(), "c".to_owned()];
        let live = assign(&wanted, &blocks, viewport, &live, 2);
        assert_eq!(live, vec!["b", "c"], "b kept its webview, c got the one a gave up");

        // b and c stay live while both stay in the window, however the viewport moves under
        // them (no reshuffle): the pool is reassigned only when the wanted set changes.
        let moved = vec![("b".to_owned(), Rect::new(-300., 480.)), ("c".to_owned(), Rect::new(200., 480.))];
        let live = assign(&wanted, &moved, Rect::new(0., 700.), &live, 2);
        assert_eq!(live, vec!["b", "c"]);

        // With a pool of one, the block nearest the centre is the one.
        let live = assign(&wanted, &moved, Rect::new(0., 700.), &[], 1);
        assert_eq!(live, vec!["c"]);
    }

    #[test]
    fn a_page_is_drawn_only_above_the_composer_and_the_new_messages_pill() {
        // The list is 700 tall; the composer lies over its foot: the pages end 96 above its bottom.
        let list = Rect::new(100., 700.);
        assert_eq!(visible(list, 96., None), Rect::new(100., 604.));
        // The pill shows above the composer, its top at 640: the pages end above it.
        assert_eq!(visible(list, 96., Some(640.)), Rect::new(100., 540.));
        // The lower of the two edges is the one: a pill top at or past the composer's top (it is
        // never drawn there) leaves the composer's edge.
        assert_eq!(visible(list, 96., Some(704.)), Rect::new(100., 604.));
        // A composer taller than the list (a tiny window): nothing may be drawn.
        assert_eq!(visible(list, 800., None), Rect::new(100., 0.));
        assert_eq!(visible(list, 800., Some(650.)), Rect::new(100., 0.));
        // No composer drawn (0): the whole list.
        assert_eq!(visible(list, 0., None), list);
    }

    #[test]
    fn layout_reassigns_the_pool_only_when_the_wanted_set_changes() {
        let mut state = LiveState::default();
        let for_ = ("harbor".to_owned(), Some("s1".to_owned()));
        let blocks = vec![("a".to_owned(), Rect::new(0., 480.)), ("b".to_owned(), Rect::new(500., 480.)), ("c".to_owned(), Rect::new(1000., 480.))];
        assert!(layout(&mut state, for_.clone(), Rect::new(0., 700.), &blocks));
        assert_eq!(state.wanted, vec!["a", "b", "c"]);
        assert_eq!(state.live, vec!["a", "b"], "the two nearest the viewport's centre (350): a's middle is at 240, b's at 740, c's at 1240");

        // The same wanted set again, the viewport moved: nothing changes, nothing is reported
        // (a stays live although b is now the nearer one).
        assert!(!layout(&mut state, for_.clone(), Rect::new(200., 700.), &blocks));
        assert_eq!(state.live, vec!["a", "b"]);

        // a leaves: it loses its webview and c takes it; a failure mark on a goes with it.
        state.failed.insert("a".to_owned());
        let two = vec![blocks[1].clone(), blocks[2].clone()];
        assert!(layout(&mut state, for_.clone(), Rect::new(600., 700.), &two));
        assert_eq!(state.live, vec!["b", "c"]);
        assert!(!state.failed.contains("a"));

        // Another session: the report is not for this state and changes nothing.
        let mut other = LiveState::default();
        assert!(layout(&mut other, ("harbor".to_owned(), Some("s2".to_owned())), Rect::new(0., 700.), &two));
        assert_eq!(other.live, vec!["b", "c"]);
    }

    // ---- the webviews the window keeps ----

    #[test]
    fn a_page_hidden_for_a_cover_is_shown_again_and_one_that_left_is_dropped() {
        let mut slots = Slots::default();
        let sync = |slots: &mut Slots, live: &[&str], visible: &[&str]| {
            let (live, visible): (Vec<String>, Vec<String>) = (live.iter().map(|s| s.to_string()).collect(), visible.iter().map(|s| s.to_string()).collect());
            slots.reconcile(&live, &visible)
        };
        // Two pages were made and are visible: both go into the host view.
        slots.insert("a");
        slots.insert("b");
        assert_eq!(sync(&mut slots, &["a", "b"], &["a", "b"]), vec![Change::Show("a".into()), Change::Show("b".into())]);
        assert!(slots.attached("a") && slots.attached("b"));
        // Nothing more to do while nothing changes.
        assert_eq!(sync(&mut slots, &["a", "b"], &["a", "b"]), Vec::new());

        // A sheet opens: the reducer shows nothing, both are taken out of the host view but kept.
        assert_eq!(sync(&mut slots, &["a", "b"], &[]), vec![Change::Hide("a".into()), Change::Hide("b".into())]);
        assert!(!slots.attached("a") && !slots.attached("b"), "out of the hierarchy");
        assert_eq!(slots.entries.len(), 2, "…but kept: their page state survives the sheet");

        // The sheet closes: both are put back, in the same sync, without being made again.
        assert_eq!(sync(&mut slots, &["a", "b"], &["a", "b"]), vec![Change::Show("a".into()), Change::Show("b".into())]);
        assert!(slots.attached("a") && slots.attached("b"));

        // a leaves the live window while the chat is covered: its webview is dropped, not hidden.
        assert_eq!(sync(&mut slots, &["b"], &[]), vec![Change::Drop("a".into()), Change::Hide("b".into())]);
        assert!(!slots.has("a") && !slots.attached("b"));
        assert_eq!(sync(&mut slots, &["b"], &["b"]), vec![Change::Show("b".into())]);

        // A page whose webview failed is live but never shown (it draws the card): no slot is
        // made for it, and nothing moves for it.
        assert_eq!(sync(&mut slots, &["b", "c"], &["b"]), Vec::new());
        assert!(!slots.has("c") && slots.attached("b"));
    }

    #[test]
    fn away_drops_every_page_shown_or_kept_for_a_cover_and_leaves_nothing() {
        let mut slots = Slots::default();
        slots.insert("a");
        slots.insert("b");
        slots.insert("c");
        slots.reconcile(&["a".to_owned(), "b".to_owned(), "c".to_owned()], &["a".to_owned(), "c".to_owned()]);
        assert!(slots.attached("a") && !slots.attached("b") && slots.attached("c"), "a and c in the host view, b kept out for a cover");
        // The chat leaves the screen (a task tab over it): all three go, b too — a page kept
        // for a sheet must not be left to come back over the tab that replaced the chat.
        assert_eq!(slots.away(), vec![Change::Drop("a".into()), Change::Drop("b".into()), Change::Drop("c".into())]);
        assert!(slots.entries.is_empty(), "nothing is kept: {:?}", slots.entries);
        // Every frame after that: nothing is left to do, and nothing is left.
        assert_eq!(slots.away(), Vec::new());
        assert!(slots.entries.is_empty());
    }

    #[test]
    fn visible_is_the_live_set_less_the_failed_ones_and_nothing_while_covered() {
        let mut state = LiveState::default();
        state.live = vec!["a".to_owned(), "b".to_owned()];
        assert_eq!(state.visible(), vec!["a", "b"]);
        assert!(state.is_live("a") && !state.is_live("c"));
        state.failed.insert("a".to_owned());
        assert_eq!(state.visible(), vec!["b"], "a failed to attach: it draws the card");
        state.covered = true;
        assert!(state.visible().is_empty(), "a sheet is open: every page is detached");
        assert!(state.is_live("b"), "…but b is still live: it comes back when the sheet closes");
    }

    // ---- which blocks are pages ----

    #[test]
    fn an_html_fence_is_a_page_and_other_fences_are_not() {
        let items = vec![ChatItem::Assistant {
            id: None,
            at: String::new(),
            parts: vec![AssistantPart::Text("Intro\n\n```html\n<h1>Hi</h1>\n```\n\n```rust\nfn main() {}\n```\n\n```HTML\n<p>two</p>\n```\n".to_owned())],
            status: None,
            usage: None,
            turns: None,
            live: false,
            meter: None,
        }];
        let pages = blocks(&items, Path::new("/nowhere"));
        assert_eq!(pages.len(), 2, "two html fences, numbered in document order: {:?}", pages.iter().map(|b| &b.key).collect::<Vec<_>>());
        assert_eq!(pages[0].key, "live-0-0-0");
        assert_eq!(pages[1].key, "live-0-0-1");
        assert_eq!(pages[0].source, Source::Inline("<h1>Hi</h1>".to_owned()));
        assert_eq!(pages[0].title, "HTML page");
        assert_eq!(pages[1].source, Source::Inline("<p>two</p>".to_owned()));
        assert_eq!(pages[0].url(Path::new("/nowhere")), format!("{SCHEME}://inline/live-0-0-0/index.html"));
    }

    #[test]
    fn a_message_that_is_only_an_html_path_inside_the_workspace_is_a_page_and_one_outside_is_not() {
        let root = temp_root("paths");
        let file = write(&root, "reports/chart.html", "<!doctype html>\n<title>Chart</title>\n<p>chart</p>\n");
        let outside_dir = temp_root("paths-outside");
        let outside = write(&outside_dir, "secret.html", "<p>secret</p>");
        let mut link = root.join("linked.html");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&outside, &mut link).unwrap();

        let items = vec![
            ChatItem::Assistant { id: None, at: String::new(), parts: vec![AssistantPart::Text("reports/chart.html".to_owned())], status: None, usage: None, turns: None, live: false, meter: None },
            ChatItem::Assistant { id: None, at: String::new(), parts: vec![AssistantPart::Text("`./reports/chart.html`".to_owned())], status: None, usage: None, turns: None, live: false, meter: None },
            ChatItem::Assistant { id: None, at: String::new(), parts: vec![AssistantPart::Text("/etc/hosts.html".to_owned())], status: None, usage: None, turns: None, live: false, meter: None },
            ChatItem::Assistant { id: None, at: String::new(), parts: vec![AssistantPart::Text("See reports/missing.html for the chart".to_owned())], status: None, usage: None, turns: None, live: false, meter: None },
            ChatItem::Assistant { id: None, at: String::new(), parts: vec![AssistantPart::Text("linked.html".to_owned())], status: None, usage: None, turns: None, live: false, meter: None },
        ];
        let pages = blocks(&items, &root);
        let keys = pages.iter().map(|b| b.key.as_str()).collect::<Vec<_>>();
        assert_eq!(keys, vec!["live-0-0-0", "live-1-0-0"], "the path inside (bare and backticked) is a page; the absolute path, the sentence and the symlink out are not");
        assert_eq!(pages[0].title, "chart.html");
        assert_eq!(pages[0].source, Source::File(file.clone()));
        assert_eq!(pages[0].head, "<!doctype html>\n<title>Chart</title>\n<p>chart</p>");
        assert_eq!(pages[0].url(&root), format!("{SCHEME}://ws/reports/chart.html"), "the URL is relative to the workspace root");
        assert_eq!(pages[0].url(&outside_dir), format!("{SCHEME}://ws/{}", encode_path(&file)), "a root that does not hold the file keeps its absolute path, for the guard to refuse");
        assert_eq!(html_path("reports/chart.html\n"), Some("reports/chart.html".to_owned()));
        assert_eq!(html_path("  ./a/b.HTML  "), Some("./a/b.HTML".to_owned()));
        assert_eq!(html_path("`x.html`"), Some("x.html".to_owned()));
        assert_eq!(html_path("a.html and b.html"), None);
        assert_eq!(html_path("```\n<html>\n```"), None);
        assert_eq!(html_path("https://example.com/x.html"), None, "a URL is a link, not a workspace file");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside_dir);
    }

    #[test]
    fn the_head_is_the_first_lines_trimmed() {
        let html = "\n\n  <!doctype html>\n<html>\n\n<body>\n<script>\nlet a = 1;\n</script>\n</body>\n</html>\n";
        assert_eq!(head_of(html), "<!doctype html>\n<html>\n<body>\n<script>\nlet a = 1;\n</script>", "blank lines dropped, six lines at most");
        assert_eq!(head_of(&format!("<p>{}</p>", "x".repeat(400))).chars().count(), CARD_LINE_CHARS, "a long line is cut");
    }

    // ---- the path guard ----

    #[test]
    fn the_guard_refuses_dot_dot_an_absolute_path_outside_and_a_symlink_out() {
        let root = temp_root("guard");
        let inside = write(&root, "site/index.html", "<p>in</p>");
        write(&root, "site/app.css", "body{}");
        let outside_dir = temp_root("guard-outside");
        let outside = write(&outside_dir, "x.html", "<p>out</p>");
        std::os::unix::fs::symlink(&outside, root.join("site/leak.html")).unwrap();
        std::os::unix::fs::symlink(&outside_dir, root.join("site/leakdir")).unwrap();
        std::os::unix::fs::symlink(&inside, root.join("site/fine.html")).unwrap();

        assert_eq!(within(&root, "site/index.html").unwrap(), inside.canonicalize().unwrap());
        assert_eq!(within(&root, "./site/app.css").unwrap(), root.join("site/app.css"));
        assert_eq!(within(&root, &inside.canonicalize().unwrap().to_string_lossy()), Ok(inside.canonicalize().unwrap()), "an absolute path inside is fine");
        assert_eq!(within(&root, &outside.to_string_lossy()), Err(Refusal::Outside), "an absolute path outside is refused");
        assert_eq!(within(&root, "site/../../etc/passwd"), Err(Refusal::Escape), ".. is refused outright, wherever it would land");
        assert_eq!(within(&root, "site/../site/app.css"), Err(Refusal::Escape), "…even when it would stay inside");
        assert_eq!(within(&root, "site/leak.html"), Err(Refusal::Outside), "a symlink leading out is refused");
        assert_eq!(within(&root, "site/leakdir/x.html"), Err(Refusal::Outside), "…through a symlinked directory too");
        assert_eq!(within(&root, "site/fine.html").unwrap(), inside.canonicalize().unwrap(), "a symlink that stays inside is followed");
        assert_eq!(within(&root, "site/nothing.html"), Err(Refusal::NotFound));
        assert_eq!(within(&root, "site").unwrap(), root.join("site"), "a directory is inside; the handler, not the guard, finds it is not a file to serve");

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside_dir);
    }

    #[test]
    fn the_guard_serves_nothing_while_there_is_no_workspace() {
        // An empty workspace is what a project row without one comes as (the chat hands
        // `Path::new("")` on to the pages).
        let nowhere = Path::new("");
        assert!(nowhere.canonicalize().is_err(), "there is no root to serve from");
        let outside_dir = temp_root("guard-nowhere");
        let outside = write(&outside_dir, "x.html", "<p>out</p>");
        // An existing file, by its absolute path: refused.
        assert_eq!(within(nowhere, "/etc/hosts"), Err(Refusal::NoWorkspace));
        assert_eq!(within(nowhere, &outside.to_string_lossy()), Err(Refusal::NoWorkspace));
        // …and relative to the process's working directory: cargo runs a test with its crate's
        // root as that, so this one exists too. (The kept guard's fallback made the empty path
        // the root, and `Path::starts_with("")` is true for every path: both were served.)
        let rel = "Cargo.toml";
        assert!(Path::new(rel).is_file(), "the working directory is the crate's root: {}", std::env::current_dir().unwrap_or_default().display());
        assert_eq!(within(nowhere, rel), Err(Refusal::NoWorkspace), "not served from the working directory");
        assert_eq!(within(nowhere, "nothing.html"), Err(Refusal::NoWorkspace));
        // A workspace that is named but is not on this disk is no root either.
        let gone = Path::new("/nowhere-at-all/sandbar/no-such-workspace");
        assert!(gone.canonicalize().is_err());
        assert_eq!(within(gone, "/etc/hosts"), Err(Refusal::NoWorkspace));
        assert_eq!(within(gone, "x.html"), Err(Refusal::NoWorkspace));
        // `..` is refused first, whatever the root.
        assert_eq!(within(nowhere, "../etc/hosts"), Err(Refusal::Escape));

        // Through the scheme: a file's URL and an inline page's relative asset are refused
        // with the guard's own answer, never served.
        let mut pages = Pages::new(nowhere.to_path_buf());
        pages.inline.insert("live-0-0-0".to_owned(), "<!doctype html>\n<link rel=\"stylesheet\" href=\"./Cargo.toml\">\n<p>inline</p>".to_owned());
        let get = |uri: &str| respond(&pages, uri);
        let refused = |uri: &str| (get(uri).status().as_u16(), get(uri).body().to_vec());
        assert_eq!(refused(&format!("{SCHEME}://ws/{}", encode_path(&outside))), (403, b"outside the workspace".to_vec()), "an existing file, by its absolute path");
        assert_eq!(refused(&format!("{SCHEME}://ws/{rel}")), (403, b"outside the workspace".to_vec()), "…and one relative to the working directory");
        assert_eq!(refused(&format!("{SCHEME}://inline/live-0-0-0/{rel}")).0, 403, "an inline page's relative asset");
        assert_eq!(get(&format!("{SCHEME}://inline/live-0-0-0/index.html")).status().as_u16(), 200, "the page's own document is the message's text, not a file of the disk: still served");
        assert_eq!(refused("https://example.com/").0, 404, "not a scheme URL at all");

        // So a message that is only the path of an existing `.html` file is no page without a
        // workspace to hold it (it stays plain text), while an inline block still is one.
        let items = vec![
            ChatItem::Assistant { id: None, at: String::new(), parts: vec![AssistantPart::Text(outside.to_string_lossy().to_string())], status: None, usage: None, turns: None, live: false, meter: None },
            ChatItem::Assistant { id: None, at: String::new(), parts: vec![AssistantPart::Text("```html\n<p>in</p>\n```".to_owned())], status: None, usage: None, turns: None, live: false, meter: None },
        ];
        let found = blocks(&items, nowhere);
        assert_eq!(found.iter().map(|b| b.key.as_str()).collect::<Vec<_>>(), vec!["live-1-0-0"], "only the inline block is a page");
        assert!(resolve(nowhere, &outside.to_string_lossy()).is_none());
        assert!(resolve(gone, &outside.to_string_lossy()).is_none());

        // A file link out of a page: with no workspace, every file is outside it.
        assert_eq!(navigation(nowhere, &format!("file://{}", outside.display())), Navigation::Refuse);
        assert_eq!(navigation(nowhere, &format!("file://{rel}")), Navigation::Refuse);
        assert_eq!(navigation(gone, &format!("file://{}", outside.display())), Navigation::Refuse);
        let _ = std::fs::remove_dir_all(&outside_dir);
    }

    #[test]
    fn scheme_urls_round_trip_and_the_handler_serves_only_what_the_guard_allows() {
        let root = temp_root("serve");
        write(&root, "reports/index.html", "<!doctype html>\n<link rel=\"stylesheet\" href=\"./style.css\">\n<script src=\"app.js\"></script>\n<img src=\"dot.png\">\n");
        write(&root, "reports/style.css", "body { color: red; }");
        write(&root, "reports/app.js", "document.title");
        write(&root, "reports/dot.png", "\u{89}PNG\r\n\u{1a}\n");
        let mut pages = Pages::new(root.clone());
        pages.inline.insert("live-0-0-0".to_owned(), "<p>inline</p>".to_owned());

        let file = root.join("reports/index.html");
        let url = ws_url(&root, &file);
        assert_eq!(url, format!("{SCHEME}://ws/reports/index.html"));
        assert_eq!(parse(&url), Some(Ask::File("reports/index.html".to_owned())), "a workspace file's path comes back as it went in");
        assert_eq!(parse(&format!("{SCHEME}://ws/{}", encode_path(&file))), Some(Ask::File(file.to_string_lossy().to_string())), "…and an absolute one too");
        assert_eq!(parse(&format!("{SCHEME}://inline/live-0-0-0/index.html")), Some(Ask::Document("live-0-0-0".to_owned())));
        assert_eq!(parse(&format!("{SCHEME}://inline/live-0-0-0/reports/a%20b.css")), Some(Ask::Asset("live-0-0-0".to_owned(), "reports/a b.css".to_owned())));
        assert_eq!(parse("https://example.com/"), None);
        assert_eq!(parse(&format!("{SCHEME}://other/x.html")), None);
        assert_eq!(parse(&format!("{SCHEME}://ws/caf%C3%A9/x.html")), Some(Ask::File("café/x.html".to_owned())));

        let get = |uri: &str| respond(&pages, uri);
        let ok = |uri: &str| (get(uri).status().as_u16(), get(uri).headers().get("content-type").unwrap().to_str().unwrap().to_owned(), get(uri).body().to_vec());
        assert_eq!(ok(&url), (200, "text/html; charset=utf-8".to_owned(), std::fs::read(&file).unwrap()));
        assert_eq!(ok(&format!("{SCHEME}://ws/reports/style.css")), (200, "text/css; charset=utf-8".to_owned(), b"body { color: red; }".to_vec()), "relative to the workspace root, as the page's URL is");
        assert_eq!(ok(&format!("{SCHEME}://ws/reports/app.js")).1, "text/javascript; charset=utf-8");
        assert_eq!(ok(&format!("{SCHEME}://ws/reports/dot.png")).1, "image/png");
        assert_eq!(ok(&format!("{SCHEME}://inline/live-0-0-0/index.html")), (200, "text/html; charset=utf-8".to_owned(), b"<p>inline</p>".to_vec()));
        assert_eq!(ok(&format!("{SCHEME}://inline/live-0-0-0/reports/style.css")).0, 200, "an inline block's relative asset is read from the workspace");
        assert_eq!(ok(&format!("{SCHEME}://inline/live-9-0-0/index.html")).0, 404, "no such document");
        assert_eq!(get("https://example.com/").status().as_u16(), 404, "not a scheme URL at all");
        assert_eq!(get(&format!("{SCHEME}://ws/../../etc/passwd")).status().as_u16(), 403, ".. is refused");
        assert_eq!(get(&format!("{SCHEME}://ws//etc/passwd")).status().as_u16(), 403, "an absolute path outside the workspace is refused");
        assert_eq!(get(&format!("{SCHEME}://ws/etc/passwd")).status().as_u16(), 404, "the same, relative, is simply not in the workspace");
        assert_eq!(get(&format!("{SCHEME}://ws/reports/missing.css")).status().as_u16(), 404);
        assert_eq!(get(&format!("{SCHEME}://ws/reports")).status().as_u16(), 404, "a directory is not served");
        let _ = std::fs::remove_dir_all(&root);
    }

    // ---- links ----

    #[test]
    fn navigation_inside_the_workspace_stays_the_webs_leaves_and_the_rest_is_refused() {
        let root = temp_root("nav");
        let file = write(&root, "a.html", "<p>a</p>");
        write(&root, "b.html", "<p>b</p>");
        let scheme = |p: &Path| ws_url(&root, p);
        assert_eq!(navigation(&root, &scheme(&file)), Navigation::Stay(scheme(&file)));
        assert_eq!(navigation(&root, &format!("file://{}", file.display())), Navigation::Stay(scheme(&file)), "a file link inside the workspace stays in the page, through the guard");
        assert_eq!(navigation(&root, "file:///etc/passwd"), Navigation::Refuse, "…one outside is refused, not handed to the system to run");
        assert_eq!(navigation(&root, "file://etc/passwd"), Navigation::Refuse);
        assert_eq!(navigation(&root, "file:///etc/../etc/passwd"), Navigation::Refuse);
        assert_eq!(navigation(&root, "about:blank"), Navigation::Stay("about:blank".to_owned()));
        assert_eq!(navigation(&root, "data:text/html,hi"), Navigation::Stay("data:text/html,hi".to_owned()));
        assert_eq!(navigation(&root, "https://example.com/"), Navigation::Leave);
        assert_eq!(navigation(&root, "HTTP://example.com/"), Navigation::Leave, "the scheme's case does not matter");
        assert_eq!(navigation(&root, "mailto:a@b.c"), Navigation::Leave);
        assert_eq!(navigation(&root, &format!("{SCHEME}://nope/x.html")), Navigation::Refuse, "a scheme URL that names nothing is not a page, and not the system's either");
        assert_eq!(navigation(&root, "javascript:alert(1)"), Navigation::Refuse, "not a browser's to take");
        assert_eq!(navigation(&root, "x-some-app://open?thing=1"), Navigation::Refuse, "an application's own scheme is not opened");
        assert_eq!(navigation(&root, ""), Navigation::Refuse);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_link_out_is_followed_only_while_the_person_is_at_the_page() {
        // A press landed in the page just now, or the page holds the keyboard: followed.
        assert!(followed(Some(0.), false), "the click itself");
        assert!(followed(Some(1200.), false), "a slow click, a form's submit button");
        assert!(followed(Some(CLICK_WINDOW_MS), false), "the window's edge, inside");
        assert!(followed(None, true), "no press, but the page holds the keyboard");
        assert!(followed(Some(5000.), true), "…whatever a press was");
        // The page's own doing, with nobody at it: an iframe it loads, a redirect: nothing opens.
        assert!(!followed(None, false), "no press ever");
        assert!(!followed(Some(CLICK_WINDOW_MS + 1.), false), "the press is too old");
        assert!(!followed(Some(-1.), false), "a clock that went backwards is no press");
    }

    // ---- the keyboard ----

    #[test]
    fn the_keyboard_goes_back_to_the_window_except_over_the_page_and_while_typing_in_it() {
        // Over the page: its own, press or pointer (a press there is what focuses it).
        assert!(!hand_back(true, true, false));
        assert!(!hand_back(false, true, true));
        // A press anywhere else is the window's, keyboard included — the composer is typed in
        // again after a click in a page, without an Escape first.
        assert!(hand_back(true, false, false));
        assert!(hand_back(true, false, true), "…even while a page field is being typed in: the person went elsewhere");
        // The pointer merely leaves the page: back, so the window's hover lives again; but a
        // field being typed in keeps the keyboard wherever the pointer goes.
        assert!(hand_back(false, false, false));
        assert!(!hand_back(false, false, true));
    }

    // ---- the wheel ----

    #[test]
    fn the_remaining_delta_is_what_the_page_cannot_take() {
        // The page can scroll 1000 px in all; 300 scrolled: 700 px of room downwards.
        assert_eq!(remaining(300., 600., 1600., 40.), 0., "the page takes it all");
        assert_eq!(remaining(300., 600., 1600., 800.), 100., "the last 100 px go to the chat");
        assert_eq!(remaining(300., 600., 1600., -300.), 0., "up to the top: the page takes it");
        assert_eq!(remaining(300., 600., 1600., -450.), -150., "150 px past the top go to the chat");
        assert_eq!(remaining(0., 600., 1600., -10.), -10., "at the top edge the whole delta goes on");
        assert_eq!(remaining(1000., 600., 1600., 10.), 10., "at the bottom edge the whole delta goes on");
        assert_eq!(remaining(0., 600., 400., 25.), 25., "a page shorter than its view takes nothing");
    }

    #[test]
    fn the_chat_scrolls_by_a_page_delta_in_the_wheels_own_direction() {
        use crate::scroll::ScrollIntent;
        // The page is at its bottom and the wheel goes on downwards (+40 in the page's terms):
        // the chat moves on towards its newer messages (its offset goes further from 0) and the
        // follow logic hears "down", the way it does for a wheel over the chat itself.
        assert_eq!(chat_scroll(-300., 1000., 40.), (-340., ScrollIntent::Down));
        // The page is at its top and the wheel goes on upwards: the chat moves towards its
        // older messages, and stops at its own top.
        assert_eq!(chat_scroll(-300., 1000., -40.), (-260., ScrollIntent::Up));
        assert_eq!(chat_scroll(-10., 1000., -40.), (0., ScrollIntent::Up), "clamped at the chat's top, like its own wheel");
        assert_eq!(chat_scroll(-990., 1000., 40.), (-1000., ScrollIntent::Down), "…and at its bottom");
        assert_eq!(chat_scroll(-300., 1000., 0.2), (-300.2, ScrollIntent::None), "too small to be a scroll for the follow logic, still a move");
    }

    #[test]
    fn the_ipc_payload_is_the_pages_wheel_escape_and_typing() {
        assert_eq!(ipc(r#"{"t":"wheel","dy":12.5}"#), Some(Ipc::Wheel(12.5)));
        assert_eq!(ipc(r#"{"t":"wheel","dy":-40}"#), Some(Ipc::Wheel(-40.)));
        assert_eq!(ipc(r#"{"t":"esc"}"#), Some(Ipc::Escape));
        assert_eq!(ipc(r#"{"t":"typing","v":true}"#), Some(Ipc::Typing(true)));
        assert_eq!(ipc(r#"{"t":"typing","v":false}"#), Some(Ipc::Typing(false)));
        assert_eq!(ipc("not json"), None);
        assert_eq!(ipc(r#"{"t":"wheel"}"#), None);
        assert_eq!(ipc(r#"{"t":"typing"}"#), None);
        assert_eq!(ipc(r#"{"t":"typing","v":"yes"}"#), None, "a word is not a yes");
        assert_eq!(ipc(r#"{"t":"other","dy":1}"#), None);
    }

    // ---- the fixture ----

    #[test]
    fn the_fixture_page_uses_relative_assets_and_a_script_that_writes_the_title() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/live");
        let html = std::fs::read_to_string(dir.join("index.html")).unwrap();
        assert!(html.contains("<title>") && html.contains("<script src=\"app.js\""), "the page has a title and an external script:\n{html}");
        assert!(html.contains("href=\"./style.css\"") && html.contains("src=\"dot.png\""), "a relative stylesheet and image:\n{html}");
        let js = std::fs::read_to_string(dir.join("app.js")).unwrap();
        assert!(js.contains("document.title"), "the script reads the document's title:\n{js}");
        let css = std::fs::read_to_string(dir.join("style.css")).unwrap();
        assert!(!css.trim().is_empty());
        let png = std::fs::read(dir.join("dot.png")).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n", "a PNG signature");

        // Served the way a live block is: every relative asset answers under the scheme.
        let pages = Pages::new(dir.canonicalize().unwrap());
        for rel in ["index.html", "second.html", "style.css", "app.js", "dot.png"] {
            let r = respond(&pages, &format!("{SCHEME}://ws/{rel}"));
            assert_eq!(r.status().as_u16(), 200, "{rel} is served: {r:?}");
        }
    }
}
