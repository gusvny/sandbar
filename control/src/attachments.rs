//! Session image attachments: a person pastes an image, the control plane stores it under
//! the session's transcript directory (`.../<session id>/attachments/<attachment id>.<ext>`),
//! and the in-process session runner reads the file into a `Content::Image` block on the
//! turn that sends it.
//!
//! Only the four image formats DeepSeek's vision endpoint accepts are stored. The decoded
//! size is limited to 8 MiB; a message may carry at most four attachments, and only the
//! session's own attachments.
#![allow(unreachable_pub)]
use std::path::{Path, PathBuf};

use base64::{Engine as _, engine::general_purpose::STANDARD};

use crate::gateway::ModelInfo;
use crate::store::{AttachmentRow, Store};

/// The largest image accepted after base64 decoding.
pub const MAX_BYTES: usize = 8 * 1024 * 1024;
/// The JSON request body limit for an upload: the base64 of 8 MiB plus the JSON fields, with
/// room for an image over the limit so the refusal names the size instead of a bare 413.
pub const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;
/// The most attachments one message may carry.
pub const MAX_PER_MESSAGE: usize = 4;
/// The accepted media types and the extension each file gets.
pub const MEDIA_TYPES: &[(&str, &str)] = &[
    ("image/png", "png"),
    ("image/jpeg", "jpg"),
    ("image/gif", "gif"),
    ("image/webp", "webp"),
];

/// The file extension of an accepted media type, if it is accepted.
pub fn extension(media_type: &str) -> Option<&'static str> {
    MEDIA_TYPES.iter().find(|(m, _)| *m == media_type).map(|(_, ext)| *ext)
}

pub const PERSON: &str = "person";
pub const ASSISTANT: &str = "assistant";

pub const FILE_TYPES: &[(&str, &str)] = &[
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
    ("svg", "image/svg+xml"),
    ("bmp", "image/bmp"),
    ("tif", "image/tiff"),
    ("tiff", "image/tiff"),
    ("avif", "image/avif"),
    ("heic", "image/heic"),
    ("pdf", "application/pdf"),
    ("txt", "text/plain"),
    ("md", "text/markdown"),
    ("markdown", "text/markdown"),
    ("csv", "text/csv"),
    ("tsv", "text/tab-separated-values"),
    ("json", "application/json"),
    ("jsonl", "application/jsonl"),
    ("yaml", "application/yaml"),
    ("yml", "application/yaml"),
    ("toml", "application/toml"),
    ("xml", "application/xml"),
    ("html", "text/html"),
    ("htm", "text/html"),
    ("css", "text/css"),
    ("js", "text/javascript"),
    ("mjs", "text/javascript"),
    ("ts", "text/typescript"),
    ("rs", "text/x-rust"),
    ("py", "text/x-python"),
    ("sh", "text/x-shellscript"),
    ("3mf", "model/3mf"),
    ("stl", "model/stl"),
    ("obj", "model/obj"),
    ("step", "model/step"),
    ("stp", "model/step"),
    ("gltf", "model/gltf+json"),
    ("glb", "model/gltf-binary"),
    ("blend", "application/x-blender"),
    ("fcstd", "application/x-freecad"),
    ("scad", "text/x-scad"),
    ("zip", "application/zip"),
    ("gz", "application/gzip"),
    ("tgz", "application/gzip"),
    ("tar", "application/x-tar"),
    ("7z", "application/x-7z-compressed"),
    ("mp3", "audio/mpeg"),
    ("wav", "audio/wav"),
    ("flac", "audio/flac"),
    ("m4a", "audio/mp4"),
    ("ogg", "audio/ogg"),
    ("mp4", "video/mp4"),
    ("mov", "video/quicktime"),
    ("webm", "video/webm"),
    ("mkv", "video/x-matroska"),
    ("docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
    ("xlsx", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
    ("pptx", "application/vnd.openxmlformats-officedocument.presentationml.presentation"),
    ("odt", "application/vnd.oasis.opendocument.text"),
    ("ods", "application/vnd.oasis.opendocument.spreadsheet"),
    ("ico", "image/x-icon"),
    ("icns", "image/x-icns"),
];

pub fn media_type_of(file_name: &str) -> String {
    let ext = file_extension(file_name);
    FILE_TYPES.iter().find(|(e, _)| *e == ext).map(|(_, m)| (*m).to_owned()).unwrap_or_else(|| "application/octet-stream".to_owned())
}

fn file_extension(file_name: &str) -> String {
    let base = std::path::Path::new(file_name).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match base.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext.to_ascii_lowercase(),
        _ => String::new(),
    }
}

pub fn base64(data: &[u8]) -> String {
    STANDARD.encode(data)
}

pub fn sniff(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if data.starts_with(b"GIF8") {
        Some("image/gif")
    } else if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

pub fn stored_name(row: &AttachmentRow) -> String {
    let ext = extension(&row.media_type).map(str::to_owned).unwrap_or_else(|| {
        let own = file_extension(&row.name);
        if own.is_empty() || own.len() > 12 || !own.chars().all(|c| c.is_ascii_alphanumeric()) { "bin".to_owned() } else { own }
    });
    format!("{}.{}", row.id, ext)
}

pub fn stored_path(data_dir: &Path, kind: &str, project: &str, session_id: &str, row: &AttachmentRow) -> PathBuf {
    session_dir(data_dir, kind, project, session_id).join(stored_name(row))
}

pub fn is_picture(media_type: &str) -> bool {
    extension(media_type).is_some()
}

pub fn view(row: &AttachmentRow, path: &Path, data: &[u8]) -> serde_json::Value {
    serde_json::json!({
        "id": row.id,
        "name": row.name,
        "media_type": row.media_type,
        "bytes": row.bytes,
        "from": row.from,
        "note": row.note,
        "path": path.to_string_lossy(),
        "data": STANDARD.encode(data),
    })
}

/// One session's attachments directory on the host, beside its transcript.
pub fn session_dir(data_dir: &Path, kind: &str, project: &str, session_id: &str) -> PathBuf {
    crate::sessions::attachments_dir(data_dir, kind, project, session_id)
}

/// Decode the request's base64 and enforce the decoded size limit.
pub fn decode(data: &str) -> Result<Vec<u8>, String> {
    let bytes = STANDARD.decode(data.trim()).map_err(|e| format!("data is not valid base64: {e}"))?;
    if bytes.len() > MAX_BYTES {
        return Err(format!("the image is {} bytes after decoding; the limit is {MAX_BYTES} bytes (8 MiB)", bytes.len()));
    }
    Ok(bytes)
}

/// Validate the media type and data of a new attachment. Every refusal says what was wrong.
pub fn check(media_type: &str, data: &str) -> Result<(Vec<u8>, &'static str), String> {
    let media_type = media_type.trim().to_ascii_lowercase();
    let ext = extension(&media_type).ok_or_else(|| {
        let accepted: Vec<&str> = MEDIA_TYPES.iter().map(|(m, _)| *m).collect();
        format!("media type {media_type:?} is not accepted; the accepted types are {}", accepted.join(", "))
    })?;
    Ok((decode(data)?, ext))
}

/// A fresh attachment id: the date prefix shared with task ids and eight random characters.
pub fn new_id() -> String {
    format!("{}-{}{}", crate::ids::date_prefix(chrono::Utc::now()), crate::ids::random_suffix(), crate::ids::random_suffix())
}

/// Write the bytes under the session's attachments directory and return the path.
pub fn save(data_dir: &Path, kind: &str, project: &str, session_id: &str, attachment_id: &str, media_type: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let ext = extension(media_type).ok_or_else(|| format!("media type {media_type:?} is not accepted"))?;
    let dir = session_dir(data_dir, kind, project, session_id);
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let path = dir.join(format!("{attachment_id}.{ext}"));
    std::fs::write(&path, bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(path)
}

/// Resolve a message's attachment ids: at most four, every one of this session.
pub fn check_message_attachments(store: &Store, session_id: &str, ids: &[String]) -> Result<Vec<AttachmentRow>, String> {
    if ids.len() > MAX_PER_MESSAGE {
        return Err(format!("a message may carry at most {MAX_PER_MESSAGE} attachments; this one names {}", ids.len()));
    }
    let mut out = Vec::new();
    for id in ids {
        match store.session_attachment(session_id, id) {
            Ok(Some(row)) => out.push(row),
            Ok(None) => return Err(format!("attachment {id:?} does not belong to session {session_id}")),
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(out)
}

/// Why a message with images may not be sent to `model`, or `None` when it may. The refusal
/// names the first model that can see images, so the person can switch to it.
pub fn vision_refusal(model: &str, models: &[ModelInfo]) -> Option<String> {
    if models.iter().any(|m| m.id == model && m.vision) {
        return None;
    }
    match models.iter().find(|m| m.vision) {
        Some(first) => Some(format!("this model cannot see images; switch the session to {} or send text", first.id)),
        None => Some("this model cannot see images; no model served by the gateway accepts images; send text".to_owned()),
    }
}

/// Delete every attachment of a session: the rows first, then the files. Idempotent.
pub fn delete_for_session(store: &Store, data_dir: &Path, session: &crate::store::SessionRow) -> Result<(), String> {
    store.delete_session_attachments(&session.id).map_err(|e| e.to_string())?;
    let dir = session_dir(data_dir, &session.kind, &session.project, &session.id);
    match std::fs::remove_dir_all(&dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("cannot remove {}: {e}", dir.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{AttachmentRow, Store};

    fn session(id: &str) -> crate::store::SessionRow {
        crate::store::SessionRow {
            id: id.into(),
            project: "demo".into(),
            role: "developer".into(),
            title: id.into(),
            model: "deepseek-v4-flash".into(), thinking: "medium".into(),
            permission: "workspace-write".into(),
            created_at: crate::store::now(),
            ended_at: None,
            agent_session: None,
            gateway_token_id: None,
            kind: "chat".into(),
            path: None,
            bot_name: None,
            bot_goal: None,
            api_token_hash: None,
            history_window: None,
            history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None,
        }
    }

    fn attachment(id: &str, session_id: &str) -> AttachmentRow {
        AttachmentRow { id: id.into(), session_id: session_id.into(), name: "paste.png".into(), media_type: "image/png".into(), bytes: 4, created_at: crate::store::now(), from: PERSON.to_owned(), note: None, source: None }
    }

    #[test]
    fn an_accepted_image_is_decoded_saved_and_read_back() {
        let dir = crate::test_dir("attachments-upload");
        let store = Store::open(&dir).unwrap();
        store.insert_session(&session("251201-aB3d")).unwrap();
        let data = STANDARD.encode(b"\x89PNG\r\n\x1a\n");
        let (bytes, ext) = check("image/png", &data).unwrap();
        assert_eq!(ext, "png");
        let id = new_id();
        let path = save(&dir, "chat", "demo", "251201-aB3d", &id, "image/png", &bytes).unwrap();
        assert_eq!(path, session_dir(&dir, "chat", "demo", "251201-aB3d").join(format!("{id}.png")));
        assert_eq!(path, stored_path(&dir, "chat", "demo", "251201-aB3d", &attachment(&id, "251201-aB3d")));
        assert_eq!(std::fs::read(&path).unwrap(), b"\x89PNG\r\n\x1a\n");
        store.insert_session_attachment(&attachment(&id, "251201-aB3d")).unwrap();
        let rows = store.session_attachments("251201-aB3d").unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].id.as_str(), rows[0].name.as_str(), rows[0].media_type.as_str(), rows[0].bytes), (id.as_str(), "paste.png", "image/png", 4));
        assert_eq!((rows[0].from.as_str(), rows[0].note.as_deref(), rows[0].source.as_deref()), (PERSON, None, None), "a paste is the person's, with no note and no source");
    }

    #[test]
    fn a_file_keeps_its_own_extension_and_media_type_and_a_picture_keeps_its_canonical_one() {
        assert_eq!(media_type_of("widget.3MF"), "model/3mf");
        assert_eq!(media_type_of("notes.md"), "text/markdown");
        assert_eq!(media_type_of("README"), "application/octet-stream");
        assert_eq!(media_type_of(".hidden"), "application/octet-stream", "a dotfile has no extension");
        let sent = AttachmentRow { id: "261222-aaaa".into(), session_id: "s".into(), name: "Widget Part.3mf".into(), media_type: "model/3mf".into(), bytes: 9, created_at: crate::store::now(), from: ASSISTANT.to_owned(), note: Some("the lid".into()), source: Some("/work/repo/out/widget.3mf".into()) };
        assert_eq!(stored_name(&sent), "261222-aaaa.3mf");
        let odd = AttachmentRow { name: "report.tar.gz; rm -rf".into(), ..sent.clone() };
        assert_eq!(stored_name(&odd), "261222-aaaa.bin", "an extension that is not plain letters and digits is not used");
        let pasted = AttachmentRow { from: PERSON.to_owned(), ..attachment("261222-bbbb", "s") };
        assert_eq!(stored_name(&pasted), "261222-bbbb.png");
        assert!(is_picture("image/webp") && !is_picture("model/3mf"));
        let v = view(&sent, Path::new("/data/x/261222-aaaa.3mf"), b"threemf");
        assert_eq!(v["from"], "assistant");
        assert_eq!(v["note"], "the lid");
        assert_eq!(v["path"], "/data/x/261222-aaaa.3mf");
        assert_eq!(v["bytes"], 9);
        assert_eq!(STANDARD.decode(v["data"].as_str().unwrap()).unwrap(), b"threemf");
    }

    #[test]
    fn an_unsupported_media_type_is_refused_by_name() {
        let e = check("image/svg+xml", &STANDARD.encode(b"<svg/>")).unwrap_err();
        assert!(e.contains("image/svg+xml"), "{e}");
        assert!(e.contains("image/png") && e.contains("image/jpeg") && e.contains("image/gif") && e.contains("image/webp"), "{e}");
        assert!(extension("image/jpeg").is_some() && extension("image/webp").is_some());
    }

    #[test]
    fn an_image_over_eight_mebibytes_after_decoding_is_refused() {
        let data = STANDARD.encode(vec![0u8; MAX_BYTES + 1]);
        let e = check("image/png", &data).unwrap_err();
        assert!(e.contains(&(MAX_BYTES + 1).to_string()), "{e}");
        assert!(e.contains("8 MiB"), "{e}");
        assert!(check("image/png", &STANDARD.encode(vec![0u8; MAX_BYTES])).is_ok(), "exactly 8 MiB is accepted");
        assert!(check("image/png", "not base64 !").unwrap_err().contains("base64"));
    }

    #[test]
    fn a_message_may_only_name_its_own_attachments_and_at_most_four() {
        let dir = crate::test_dir("attachments-ownership");
        let store = Store::open(&dir).unwrap();
        store.insert_session(&session("251201-aB3d")).unwrap();
        store.insert_session(&session("251201-zZ9y")).unwrap();
        store.insert_session_attachment(&attachment("251201-aaaa", "251201-aB3d")).unwrap();
        store.insert_session_attachment(&attachment("251201-bbbb", "251201-zZ9y")).unwrap();
        assert_eq!(check_message_attachments(&store, "251201-aB3d", &["251201-aaaa".into()]).unwrap().len(), 1);
        let other = check_message_attachments(&store, "251201-aB3d", &["251201-bbbb".into()]).unwrap_err();
        assert!(other.contains("251201-bbbb") && other.contains("does not belong to session 251201-aB3d"), "{other}");
        let many: Vec<String> = (0..5).map(|n| format!("att-{n}")).collect();
        let e = check_message_attachments(&store, "251201-aB3d", &many).unwrap_err();
        assert!(e.contains("at most 4"), "{e}");
    }

    #[test]
    fn a_model_without_vision_refuses_images_and_names_the_first_vision_model() {
        let models = vec![
            ModelInfo { id: "deepseek-v4-pro".into(), vision: false, context_window: None, max_output_tokens: None, thinking_format: None, reasoning_efforts: None, exhausted_until: None, exhausted_reset_at: None },
            ModelInfo { id: "deepseek-flash".into(), vision: true, context_window: None, max_output_tokens: None, thinking_format: None, reasoning_efforts: None, exhausted_until: None, exhausted_reset_at: None },
            ModelInfo { id: "deepseek-v4-flash".into(), vision: true, context_window: None, max_output_tokens: None, thinking_format: None, reasoning_efforts: None, exhausted_until: None, exhausted_reset_at: None },
        ];
        assert!(vision_refusal("deepseek-v4-flash", &models).is_none());
        let e = vision_refusal("deepseek-v4-pro", &models).unwrap();
        assert_eq!(e, "this model cannot see images; switch the session to deepseek-flash or send text");
        assert!(vision_refusal("deepseek-v4-pro", &models[..1]).unwrap().contains("no model served by the gateway accepts images"));
    }

    #[test]
    fn deleting_a_session_removes_its_attachment_rows_and_files() {
        let dir = crate::test_dir("attachments-delete");
        let store = Store::open(&dir).unwrap();
        store.insert_session(&session("251201-aB3d")).unwrap();
        store.insert_session_attachment(&attachment("251201-aaaa", "251201-aB3d")).unwrap();
        save(&dir, "chat", "demo", "251201-aB3d", "251201-aaaa", "image/png", b"png").unwrap();
        let row = store.session("251201-aB3d").unwrap().unwrap();
        assert!(session_dir(&dir, "chat", "demo", "251201-aB3d").is_dir());
        delete_for_session(&store, &dir, &row).unwrap();
        assert!(store.session_attachments("251201-aB3d").unwrap().is_empty());
        assert!(!session_dir(&dir, "chat", "demo", "251201-aB3d").exists());
        delete_for_session(&store, &dir, &row).unwrap();
    }
}
