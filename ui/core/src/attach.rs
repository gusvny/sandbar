//! Pasting an image into the composer, as plain decisions: the attachment's state
//! machine (pasted → uploading → ready → sent, with a remove before sending), the name
//! and media type a pasted image gets, the refusal when the session's model does not see
//! images, and how a message with attachments is sent. The window reads the clipboard and
//! draws the chip; everything that decides lives here.

use serde_json::Value;

/// The most attachments one message may carry (the server's limit).
pub const MAX_ATTACHMENTS: usize = 4;

/// An image from the clipboard, before it is uploaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paste {
    pub name: String,
    pub media_type: &'static str,
    pub data: Vec<u8>,
}

/// Where a pasted image stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Attachment {
    /// On its way to the server.
    Uploading { name: String },
    /// Uploaded: the server's id, ready to be sent or removed.
    Ready { id: String, name: String, media_type: String, bytes: u64 },
    /// The server would not take it; the message says why.
    Failed { name: String, message: String },
}

impl Attachment {
    pub fn name(&self) -> &str {
        match self {
            Attachment::Uploading { name } | Attachment::Ready { name, .. } | Attachment::Failed { name, .. } => name,
        }
    }

    /// The chip under the composer while the upload is on: a quiet "uploading" chip.
    pub fn is_uploading(&self) -> bool {
        matches!(self, Attachment::Uploading { .. })
    }
}

/// What the server said to an upload: `{ id, name, media_type, bytes }`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
pub struct Uploaded {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub media_type: String,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub from: String,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub path: String,
}

impl Uploaded {
    pub fn is_sent(&self) -> bool {
        self.from == "assistant"
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Picture {
    pub id: String,
    pub name: String,
    pub media_type: String,
    pub bytes: u64,
    pub data: Vec<u8>,
}

/// The attachments of one composer, in paste order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Attachments {
    pub items: Vec<Attachment>,
    /// A refusal of the last send: the session's model does not see images. The model
    /// named is the one to switch to when the person accepts.
    pub needs_vision: Option<NeedsVision>,
    /// The names and sizes of the images that went with messages, by server id: a refused
    /// send brings its chips back under the same name.
    pub sent_names: std::collections::BTreeMap<String, (String, u64)>,
}

/// The names the control plane gives a refusal because the model does not see images
/// (`model-cannot-see-images` is the one it sends today; the others are kept so an older
/// or renamed answer still reads in plain words).
pub fn is_no_vision_code(code: &str) -> bool {
    matches!(code, "model-cannot-see-images" | "model-no-vision" | "attachment-no-vision" | "attachments-need-vision")
}

/// The model-no-vision refusal, read from the server's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeedsVision {
    /// The model the message would go to.
    pub model: String,
    /// The server's message, in its words.
    pub message: String,
}

impl Attachments {
    /// A paste joins the chips (at most `MAX_ATTACHMENTS`; a fifth is refused here).
    pub fn pasted(&mut self, paste: Paste) -> Result<(), String> {
        if self.items.len() >= MAX_ATTACHMENTS {
            return Err(crate::strings::count("attach.too_many", MAX_ATTACHMENTS as u64, "image", "images"));
        }
        self.needs_vision = None;
        self.items.push(Attachment::Uploading { name: paste.name.clone() });
        Ok(())
    }

    /// The upload answered: the chip becomes ready, or says why it failed.
    pub fn uploaded(&mut self, name: &str, res: Result<Uploaded, String>) {
        let Some(slot) = self.items.iter_mut().find(|a| matches!(a, Attachment::Uploading { name: n } if n == name)) else { return };
        *slot = match res {
            Ok(u) => Attachment::Ready { id: u.id, name: u.name, media_type: u.media_type, bytes: u.bytes },
            Err(message) => Attachment::Failed { name: name.to_owned(), message },
        };
    }

    /// The chip's remove: a ready one is deleted on the server; a failed or still
    /// uploading one just goes.
    pub fn remove(&mut self, id: &str) -> Option<String> {
        let i = self.items.iter().position(|a| matches!(a, Attachment::Ready { id: x, .. } if x == id))?;
        match self.items.remove(i) {
            Attachment::Ready { id, .. } => Some(id),
            _ => None,
        }
    }

    pub fn remove_failed(&mut self, name: &str) {
        self.items.retain(|a| !matches!(a, Attachment::Failed { name: n, .. } if n == name));
    }

    /// The attachments that can go with a message now.
    pub fn ready_ids(&self) -> Vec<String> {
        self.items.iter().filter_map(|a| match a {
            Attachment::Ready { id, .. } => Some(id.clone()),
            _ => None,
        }).collect()
    }

    /// Whether a send must wait: an upload is still on.
    pub fn uploading(&self) -> bool {
        self.items.iter().any(Attachment::is_uploading)
    }

    /// The send went out: the ready chips go with it.
    pub fn sent(&mut self) {
        for a in &self.items {
            if let Attachment::Ready { id, name, bytes, .. } = a {
                self.sent_names.insert(id.clone(), (name.clone(), *bytes));
            }
        }
        self.items.retain(|a| matches!(a, Attachment::Failed { .. }));
        self.needs_vision = None;
    }

    /// A refused send: an image the message carried comes back as a ready chip (its
    /// thumbnail is known to the window by id).
    pub fn restore(&mut self, id: &str) {
        if self.items.iter().any(|a| matches!(a, Attachment::Ready { id: x, .. } if x == id)) {
            return;
        }
        let (name, bytes) = self.sent_names.get(id).cloned().unwrap_or_else(|| (id.to_owned(), 0));
        self.items.push(Attachment::Ready { id: id.to_owned(), name, media_type: String::new(), bytes });
    }

    /// The server refused the send because the model does not see images: the chips stay,
    /// the composer says so and offers the switch.
    pub fn refused_no_vision(&mut self, code: &str, message: &str, current_model: Option<&str>) -> bool {
        if !is_no_vision_code(code) {
            return false;
        }
        let model = current_model.map(str::to_owned).unwrap_or_default();
        self.needs_vision = Some(NeedsVision { model, message: message.to_owned() });
        true
    }
}

/// The file name a pasted image gets: `paste-<n>.png`, counting from the attachments
/// already on the composer.
pub fn paste_name(ext: &str, existing: usize) -> String {
    format!("paste-{}.{}", existing + 1, ext.trim_start_matches('.'))
}

/// The media type of a pasted image from its bytes' signature; `None` when it is not an
/// image the server takes (PNG, JPEG, GIF, WebP).
pub fn sniff(data: &[u8]) -> Option<(&'static str, &'static str)> {
    if data.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some(("image/png", "png"))
    } else if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(("image/jpeg", "jpg"))
    } else if data.starts_with(b"GIF8") {
        Some(("image/gif", "gif"))
    } else if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        Some(("image/webp", "webp"))
    } else {
        None
    }
}

/// The pixel size of a PNG, GIF, WebP or JPEG image read from its bytes (the headers
/// only); `None` when the bytes are not one of these or are too short.
pub fn dimensions(data: &[u8]) -> Option<(u32, u32)> {
    if sniff(data).is_none() {
        return None;
    }
    let u32be = |i: usize| -> u32 { u32::from_be_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]) };
    let u16be = |i: usize| -> u32 { u16::from_be_bytes([data[i], data[i + 1]]) as u32 };
    if data.starts_with(b"\x89PNG") {
        return (data.len() >= 24).then(|| (u32be(16), u32be(20)));
    }
    let u16le = |i: usize| -> u32 { u16::from_le_bytes([data[i], data[i + 1]]) as u32 };
    if data.starts_with(b"GIF8") {
        return (data.len() >= 10).then(|| (u16le(6), u16le(8)));
    }
    if data.len() >= 30 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        return match &data[12..16] {
            b"VP8 " => (data.len() >= 30 && data[20] & 1 == 0).then(|| (u16le(26) & 0x3fff, u16le(28) & 0x3fff)),
            b"VP8L" => {
                let b = u32be(21);
                Some(((b & 0x3fff) + 1, ((b >> 14) & 0x3fff) + 1))
            }
            b"VP8X" => (data.len() >= 30).then(|| (1 + (data[24] as u32 | (data[25] as u32) << 8 | (data[26] as u32) << 16), 1 + (data[27] as u32 | (data[28] as u32) << 8 | (data[29] as u32) << 16))),
            _ => None,
        };
    }
    if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        // Segments until a start-of-frame one: its height and width are at offsets 5 and 7.
        let mut i = 2;
        while i + 9 < data.len() {
            if data[i] != 0xFF {
                return None;
            }
            let marker = data[i + 1];
            if marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
                i += 2;
                continue;
            }
            let len = u16::from_be_bytes([data[i + 2], data[i + 3]]) as usize;
            if (0xC0..=0xCF).contains(&marker) && marker != 0xC4 && marker != 0xC8 && marker != 0xCC {
                return (i + 9 <= data.len()).then(|| (u16be(i + 7), u16be(i + 5)));
            }
            i += 2 + len;
        }
    }
    None
}

/// The width in px of an image drawn `height` px tall (its own proportions); a square
/// when the size is unknown.
pub fn width_at(data: &[u8], height: f32) -> f32 {
    match dimensions(data) {
        Some((w, h)) if h > 0 => w as f32 / h as f32 * height,
        _ => height,
    }
}

/// The body of the upload: `{ name, media_type, data }` with the bytes as base64.
pub fn upload_body(name: &str, media_type: &str, data: &[u8]) -> Value {
    serde_json::json!({ "name": name, "media_type": media_type, "data": base64(data) })
}

/// The body of a message with attachments: `{ text, attachments: [id…] }`; without any,
/// `{ text }` as before.
pub fn message_body(text: &str, attachments: &[String]) -> Value {
    if attachments.is_empty() {
        serde_json::json!({ "text": text })
    } else {
        serde_json::json!({ "text": text, "attachments": attachments })
    }
}

/// Standard base64 (with padding), enough for the upload.
pub fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(A[(n >> 18) as usize & 63] as char);
        out.push(A[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { A[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { A[n as usize & 63] as char } else { '=' });
    }
    out
}

/// The words for a chip's size.
pub fn size_words(bytes: u64) -> String {
    crate::strings::big(bytes)
}

pub fn unbase64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut n: u32 = 0;
    let mut bits = 0u32;
    for c in text.bytes() {
        if c == b'=' {
            break;
        }
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32;
        n = (n << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((n >> bits) as u8);
        }
    }
    Some(out)
}

pub fn picture_of(answer: &Value) -> Option<Picture> {
    Some(Picture {
        id: answer.get("id")?.as_str()?.to_owned(),
        name: answer.get("name").and_then(Value::as_str).unwrap_or_default().to_owned(),
        media_type: answer.get("media_type").and_then(Value::as_str).unwrap_or_default().to_owned(),
        bytes: answer.get("bytes").and_then(Value::as_u64).unwrap_or(0),
        data: unbase64(answer.get("data")?.as_str()?)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png() -> Paste {
        Paste { name: "paste-1.png".into(), media_type: "image/png", data: vec![0x89, b'P', b'N', b'G'] }
    }

    #[test]
    fn a_paste_uploads_then_is_ready_and_goes_with_the_message() {
        let mut a = Attachments::default();
        assert!(a.ready_ids().is_empty() && !a.uploading());
        a.pasted(png()).unwrap();
        assert!(a.uploading(), "a send waits while the upload is on");
        a.uploaded("paste-1.png", Ok(Uploaded { id: "att-1".into(), name: "paste-1.png".into(), media_type: "image/png".into(), bytes: 1200, ..Default::default() }));
        assert!(!a.uploading());
        assert_eq!(a.ready_ids(), vec!["att-1"]);
        assert_eq!(message_body("hi", &a.ready_ids()), serde_json::json!({"text": "hi", "attachments": ["att-1"]}));
        a.sent();
        assert!(a.items.is_empty(), "the ready chips go with the message");
        assert_eq!(message_body("hi", &[]), serde_json::json!({"text": "hi"}), "no attachments: the old body");
    }

    #[test]
    fn the_fourth_is_fine_and_the_fifth_is_refused_here() {
        let mut a = Attachments::default();
        for i in 1..=4 {
            a.pasted(Paste { name: format!("paste-{i}.png"), ..png() }).unwrap();
        }
        let e = a.pasted(png()).unwrap_err();
        assert_eq!(e, "4 images");
        assert_eq!(a.items.len(), 4);
    }

    #[test]
    fn a_failed_upload_says_why_and_leaves_by_itself() {
        let mut a = Attachments::default();
        a.pasted(png()).unwrap();
        a.uploaded("paste-1.png", Err("too large".into()));
        assert_eq!(a.items, vec![Attachment::Failed { name: "paste-1.png".into(), message: "too large".into() }]);
        assert!(a.ready_ids().is_empty() && !a.uploading());
        assert_eq!(a.remove("paste-1.png"), None, "a failed chip has no server id to delete");
        a.remove_failed("paste-1.png");
        assert!(a.items.is_empty());
        // an answer for a chip that is gone changes nothing
        a.uploaded("paste-1.png", Ok(Uploaded { id: "x".into(), ..Default::default() }));
        assert!(a.items.is_empty());
    }

    #[test]
    fn base64_goes_back_to_the_bytes_and_a_picture_answer_is_read_whole() {
        for n in [0usize, 1, 2, 3, 4, 5, 10, 257] {
            let data: Vec<u8> = (0..n).map(|i| (i * 7 % 256) as u8).collect();
            assert_eq!(unbase64(&base64(&data)), Some(data));
        }
        assert_eq!(unbase64("aGVsbG8="), Some(b"hello".to_vec()));
        assert_eq!(unbase64("a?=="), None);
        assert_eq!(unbase64(""), Some(Vec::new()));
        let answer = picture_of(&serde_json::json!({"id": "att-1", "name": "p.png", "media_type": "image/png", "bytes": 5, "data": "aGVsbG8="}));
        assert_eq!(answer, Some(Picture { id: "att-1".into(), name: "p.png".into(), media_type: "image/png".into(), bytes: 5, data: b"hello".to_vec() }));
        assert!(picture_of(&serde_json::json!({"id": "att-1", "data": 7})).is_none());
        assert!(picture_of(&serde_json::json!({"name": "p.png", "data": "aGVsbG8="})).is_none(), "without its id nothing is read");
    }

    #[test]
    fn removing_a_ready_chip_names_the_server_id() {
        let mut a = Attachments::default();
        a.pasted(png()).unwrap();
        a.uploaded("paste-1.png", Ok(Uploaded { id: "att-9".into(), name: "paste-1.png".into(), media_type: "image/png".into(), bytes: 10, ..Default::default() }));
        assert_eq!(a.remove("att-9"), Some("att-9".into()));
        assert!(a.items.is_empty());
        assert_eq!(a.remove("att-9"), None);
        // an uploading chip removed by id: nothing to delete on the server
        a.pasted(png()).unwrap();
        assert_eq!(a.remove("nope"), None);
    }

    #[test]
    fn a_refusal_by_the_model_keeps_the_chips_and_offers_the_switch() {
        let mut a = Attachments::default();
        a.pasted(png()).unwrap();
        a.uploaded("paste-1.png", Ok(Uploaded { id: "att-1".into(), name: "paste-1.png".into(), media_type: "image/png".into(), bytes: 1, ..Default::default() }));
        let m = "model \"deepseek-v4-flash\" does not see images; switch to a model that does (gpt-5)";
        assert!(!a.refused_no_vision("session-busy", "x", Some("deepseek-v4-flash")));
        assert!(is_no_vision_code("model-cannot-see-images"), "the code the control plane sends");
        assert!(a.refused_no_vision("model-no-vision", m, Some("deepseek-v4-flash")));
        assert_eq!(a.needs_vision.as_ref().map(|n| n.model.as_str()), Some("deepseek-v4-flash"));
        assert_eq!(a.ready_ids(), vec!["att-1"], "the chips stay");
        // a new paste or a sent message clears the notice
        a.pasted(png()).unwrap();
        assert!(a.needs_vision.is_none());
        a.refused_no_vision("attachments-need-vision", m, None);
        assert!(a.needs_vision.is_some());
        a.sent();
        assert!(a.needs_vision.is_none() && a.items.is_empty());
    }

    #[test]
    fn the_pixel_size_of_each_format_is_read_from_the_bytes() {
        // PNG: the orca test image of the round.
        let orca = include_bytes!("../tests/fixtures/orca.png");
        assert_eq!(dimensions(orca), Some((400, 300)));
        assert_eq!(width_at(orca, 96.), 128.);
        // GIF: the logical screen is in bytes 6..10.
        assert_eq!(dimensions(b"GIF89a\x90\x01\x2c\x01\x00\x00"), Some((400, 300)));
        // JPEG: the size sits in the first SOF segment after the headers.
        let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        jpg.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x11, 0x08, 0x01, 0x2C, 0x01, 0x90, 0x03, 0x01, 0x11, 0x00, 0x02, 0x11, 0x00, 0x03, 0x11, 0x00]);
        assert_eq!(dimensions(&jpg), Some((400, 300)));
        assert_eq!(width_at(&jpg, 32.), 42.666668);
        // WebP (simple lossy): 14-bit size after the frame tag.
        let mut webp = b"RIFF\x00\x00\x00\x00WEBPVP8 \x00\x00\x00\x00".to_vec();
        webp.extend_from_slice(&[0x10, 0x00, 0x00, 0x9d, 0x01, 0x2a, 0x90, 0x01, 0x30, 0x01]);
        assert_eq!(dimensions(&webp), Some((400, 304)));
        assert_eq!(width_at(b"not an image", 96.), 96.);
        assert_eq!(dimensions(&[0x89, b'P', b'N', b'G']), None, "a header too short");
    }

    #[test]
    fn names_sniffing_and_the_bodies() {
        assert_eq!(paste_name("png", 0), "paste-1.png");
        assert_eq!(paste_name(".png", 2), "paste-3.png");
        assert_eq!(sniff(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0]), Some(("image/png", "png")));
        assert_eq!(sniff(&[0xFF, 0xD8, 0xFF, 0xE0]), Some(("image/jpeg", "jpg")));
        assert_eq!(sniff(b"GIF89a"), Some(("image/gif", "gif")));
        assert_eq!(snoff_webp(), Some(("image/webp", "webp")));
        assert_eq!(sniff(b"not an image"), None);
        assert_eq!(sniff(&[]), None);
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foob"), "Zm9vYg==");
        let body = upload_body("paste-1.png", "image/png", b"png");
        assert_eq!(body, serde_json::json!({"name": "paste-1.png", "media_type": "image/png", "data": "cG5n"}));
        assert_eq!(size_words(2048), "2.0k");
        assert_eq!(unbase64(&base64(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A])), Some(vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));
        assert_eq!(unbase64("aGVsbG8="), Some(b"hello".to_vec()));
        assert_eq!(unbase64("a?=="), None);
        assert_eq!(unbase64(""), Some(Vec::new()));
        let answer = picture_of(&serde_json::json!({"id": "att-1", "name": "p.png", "media_type": "image/png", "bytes": 5, "data": "aGVsbG8="}));
        assert_eq!(answer.map(|p| (p.id, p.bytes, p.data)), Some(("att-1".to_owned(), 5, b"hello".to_vec())));
        assert!(picture_of(&serde_json::json!({"id": "att-1", "data": 7})).is_none());
        assert!(picture_of(&serde_json::json!({"name": "p.png", "data": "aGVsbG8="})).is_none(), "without its id nothing is read");
        let row: Uploaded = serde_json::from_value(serde_json::json!({"id": "a", "name": "n.png", "media_type": "image/png", "bytes": 3, "from": "assistant", "note": "the lid", "path": "/d/a.png"})).unwrap();
        assert!(row.is_sent() && row.note.as_deref() == Some("the lid") && row.path == "/d/a.png");
        let pasted: Uploaded = serde_json::from_value(serde_json::json!({"id": "a", "name": "n.png", "media_type": "image/png", "bytes": 3})).unwrap();
        assert!(!pasted.is_sent(), "a row that does not say who sent it is the person's");
    }

    fn snoff_webp() -> Option<(&'static str, &'static str)> {
        let mut v = b"RIFF\0\0\0\0WEBPVP8 ".to_vec();
        v.truncate(12);
        sniff(&v)
    }
}
