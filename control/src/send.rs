#![allow(unreachable_pub)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rpi_agent::{AgentError, AgentTool, AgentToolResult, TextContentOrImage, ToolResultPartial};
use rpi_ai::types::{Schema, Tool};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::attachments::{ASSISTANT, is_picture, media_type_of, new_id, session_dir, stored_name};
use crate::store::{AttachmentRow, SessionRow, Store};

pub const NAME: &str = sandbar_agent::turn::SEND_TOOL;
pub const MAX_FILES: usize = 8;
pub const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024;
pub const MAX_FILE_BYTES: u64 = 200 * 1024 * 1024;

const DESCRIPTION: &str = "Hand files to the person in the chat. Use it on your own initiative, not only when asked: when a turn produces or points at a picture, render, 3D model, document, chart or other file the person would want to look at, send it in that same turn rather than only naming its path. A picture (png, jpg, gif, webp) shows as a thumbnail; any other file shows as a card the person can open or save. Give 1 to 8 paths, relative to the working directory or absolute, and a short note saying what each file is. A path under the sandbar secrets directory, a missing file and a file over its limit (a picture 20 MB, any other file 200 MB) is refused and named in the receipt, so read the receipt before saying a file was sent.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Sent {
    pub id: String,
    pub name: String,
    pub media_type: String,
    pub bytes: i64,
    pub note: Option<String>,
    pub source: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Refused {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Receipt {
    pub shown: Vec<Sent>,
    pub refused: Vec<Refused>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unrecorded: Option<String>,
}

impl Receipt {
    pub fn text(&self) -> String {
        let mut lines = Vec::new();
        if self.shown.is_empty() && self.refused.is_empty() {
            lines.push(format!("Nothing to send: give 1 to {MAX_FILES} paths."));
        }
        if !self.shown.is_empty() {
            let names = self.shown.iter().map(|s| format!("{} ({}{})", s.name, s.media_type, if s.bytes > 0 { format!(", {}", human_bytes(s.bytes)) } else { String::new() })).collect::<Vec<_>>();
            lines.push(format!("Sent to the chat: {}.", names.join("; ")));
        }
        if !self.refused.is_empty() {
            let names = self.refused.iter().map(|r| format!("{}: {}", r.path, r.reason)).collect::<Vec<_>>();
            lines.push(format!("Not sent: {}.", names.join("; ")));
        }
        if self.shown.is_empty() {
            lines.reverse();
        }
        if let Some(why) = self.unrecorded.as_deref() {
            lines.push(format!("The chat shows the files, but the transcript could not record them: {why}."));
        }
        lines.join("\n")
    }
}

pub fn human_bytes(bytes: i64) -> String {
    let b = bytes.max(0) as f64;
    const KB: f64 = 1024.0;
    const MB: f64 = KB * KB;
    const GB: f64 = MB * KB;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn under(path: &Path, dir: &Path) -> bool {
    let mut lexical = PathBuf::new();
    for c in path.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                lexical.pop();
            }
            other => lexical.push(other),
        }
    }
    lexical.starts_with(dir) || path.starts_with(dir)
}

fn resolve(workspace: &Path, raw: &str) -> PathBuf {
    let given = Path::new(raw);
    if given.is_absolute() {
        given.to_path_buf()
    } else {
        workspace.join(given)
    }
}

fn cap_for(media_type: &str) -> (u64, &'static str) {
    if is_picture(media_type) {
        (MAX_IMAGE_BYTES, "a picture")
    } else {
        (MAX_FILE_BYTES, "a file")
    }
}

async fn send_one(store: &Store, data_dir: &Path, session: &SessionRow, workspace: &Path, secrets: &Path, raw: &str, note: Option<&str>) -> Result<Sent, String> {
    let joined = resolve(workspace, raw);
    let secrets_canonical = std::fs::canonicalize(secrets).unwrap_or_else(|_| secrets.to_path_buf());
    if under(&joined, secrets) || under(&joined, &secrets_canonical) {
        return Err("it is under the sandbar secrets directory".to_owned());
    }
    let meta = match std::fs::symlink_metadata(&joined) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(format!("does not exist ({})", joined.display())),
        Err(e) => return Err(format!("cannot be read: {e}")),
    };
    if !meta.is_file() {
        return Err(if meta.is_dir() { "it is a folder, not a file".to_owned() } else { "it is not a regular file".to_owned() });
    }
    let canonical = std::fs::canonicalize(&joined).map_err(|e| format!("cannot be read: {e}"))?;
    if under(&canonical, secrets) || under(&canonical, &secrets_canonical) {
        return Err("it is under the sandbar secrets directory".to_owned());
    }
    let name = canonical.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| raw.to_owned());
    let media_type = media_type_of(&name);
    let (cap, kind) = cap_for(&media_type);
    let size = std::fs::metadata(&canonical).map_err(|e| format!("cannot be read: {e}"))?.len();
    if size > cap {
        return Err(format!("it is {}, over the {} limit for {kind}", human_bytes(size as i64), human_bytes(cap as i64)));
    }
    let id = new_id();
    let row = AttachmentRow {
        id: id.clone(),
        session_id: session.id.clone(),
        name: name.clone(),
        media_type: media_type.clone(),
        bytes: size as i64,
        created_at: crate::store::now(),
        from: ASSISTANT.to_owned(),
        note: note.map(str::trim).filter(|n| !n.is_empty()).map(str::to_owned),
        source: Some(canonical.to_string_lossy().into_owned()),
    };
    let dir = session_dir(data_dir, &session.kind, &session.project, &session.id);
    std::fs::create_dir_all(&dir).map_err(|e| format!("the attachments directory cannot be made: {e}"))?;
    let dest = dir.join(stored_name(&row));
    let mut source = tokio::fs::File::open(&canonical).await.map_err(|e| format!("cannot be read: {e}"))?;
    let mut out = tokio::fs::File::create(&dest).await.map_err(|e| format!("the copy cannot be made: {e}"))?;
    let copied = tokio::io::copy(&mut source, &mut out).await.map_err(|e| format!("the copy failed: {e}"))?;
    let row = AttachmentRow { bytes: copied as i64, ..row };
    if let Err(e) = store.blocking().insert_session_attachment(&row).await {
        let _ = std::fs::remove_file(&dest);
        return Err(format!("the store refused it: {e}"));
    }
    Ok(Sent { id, name, media_type, bytes: row.bytes, note: row.note, source: canonical.to_string_lossy().into_owned(), path: dest.to_string_lossy().into_owned() })
}

pub async fn deliver(store: &Store, data_dir: &Path, session: &SessionRow, workspace: &Path, paths: &[String], note: Option<&str>) -> Receipt {
    let mut receipt = Receipt::default();
    let secrets = data_dir.join("secrets");
    for (i, raw) in paths.iter().enumerate() {
        let raw = raw.trim();
        if raw.is_empty() {
            receipt.refused.push(Refused { path: raw.to_owned(), reason: "the path is empty".to_owned() });
        } else if i >= MAX_FILES {
            receipt.refused.push(Refused { path: raw.to_owned(), reason: format!("over the {MAX_FILES} files one call may send; send it in another call") });
        } else {
            match send_one(store, data_dir, session, workspace, &secrets, raw, note).await {
                Ok(sent) => receipt.shown.push(sent),
                Err(reason) => receipt.refused.push(Refused { path: raw.to_owned(), reason }),
            }
        }
    }
    let entries: Vec<Value> = receipt.shown.iter().map(|s| json!({"id": s.id, "name": s.name, "media_type": s.media_type, "bytes": s.bytes, "note": s.note, "source": s.source})).collect();
    if let Err(e) = sandbar_agent::transcript::append_attachments(store, data_dir, &sandbar_agent::services::SessionInfo::from(session), &entries).await {
        receipt.unrecorded = Some(e.to_string());
    }
    receipt
}

#[derive(Debug, Clone, Default, Deserialize)]
struct SendArgs {
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    note: Option<String>,
}

pub struct SendTool {
    schema: Tool,
    store: Store,
    data_dir: PathBuf,
    session: SessionRow,
    workspace: PathBuf,
}

#[async_trait::async_trait]
impl AgentTool for SendTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }

    fn label(&self) -> &str {
        NAME
    }

    async fn execute(&self, _id: &str, params: Value, _signal: CancellationToken, _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>) -> Result<AgentToolResult, AgentError> {
        let args: SendArgs = serde_json::from_value(params).map_err(|e| AgentError::tool(format!("{NAME} arguments do not match the schema: {e}")))?;
        if args.paths.is_empty() {
            return Err(AgentError::tool(format!("{NAME} needs 1 to {MAX_FILES} paths")));
        }
        let receipt = deliver(&self.store, &self.data_dir, &self.session, &self.workspace, &args.paths, args.note.as_deref()).await;
        Ok(AgentToolResult {
            content: vec![TextContentOrImage::text(receipt.text())],
            details: json!(receipt),
            usage: None,
            added_tool_names: Vec::new(),
            terminate: false,
        })
    }
}

pub fn tool(store: Store, data_dir: PathBuf, session: SessionRow, workspace: PathBuf) -> Arc<dyn AgentTool> {
    Arc::new(SendTool {
        schema: Tool {
            name: NAME.into(),
            description: DESCRIPTION.into(),
            parameters: Schema::new(json!({
                "type": "object",
                "properties": {
                    "paths": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": MAX_FILES,
                        "items": { "type": "string" },
                        "description": "The files to hand over, each relative to the working directory or absolute."
                    },
                    "note": { "type": "string", "description": "One line on what the files are, shown on their cards." }
                },
                "required": ["paths"]
            })),
            constrained_sampling: None,
        },
        store,
        data_dir,
        session,
        workspace,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str) -> SessionRow {
        crate::store::SessionRow {
            id: id.into(),
            project: "demo".into(),
            role: "developer".into(),
            title: id.into(),
            model: "deepseek-v4-flash".into(),
            thinking: "medium".into(),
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
            history_refresh: None,
            ended_reason: None,
            reopened_as: None,
            handover: None,
            bot_goal_at: None,
        }
    }

    fn png() -> Vec<u8> {
        let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
        v.extend(std::iter::repeat_n(7u8, 64));
        v
    }

    fn setup(tag: &str) -> (PathBuf, Store, PathBuf) {
        let dir = crate::test_dir(tag);
        let store = Store::open(&dir).unwrap();
        store.insert_session(&session("261222-sEnd")).unwrap();
        let work = dir.join("work").join("repo");
        std::fs::create_dir_all(work.join("out")).unwrap();
        std::fs::create_dir_all(dir.join("secrets")).unwrap();
        std::fs::write(work.join("out").join("render.png"), png()).unwrap();
        std::fs::write(work.join("out").join("Widget Part.3MF"), b"three-mf-bytes").unwrap();
        std::fs::write(work.join("README"), b"read me").unwrap();
        std::fs::write(dir.join("secrets").join("model-gateway.toml"), b"key = \"x\"").unwrap();
        std::fs::create_dir_all(work.join("empty-dir")).unwrap();
        (dir.clone(), store, work)
    }

    #[tokio::test]
    async fn a_picture_and_a_file_are_copied_recorded_as_the_assistants_and_named_in_the_receipt() {
        let (dir, store, work) = setup("send-stores");
        let s = session("261222-sEnd");
        let receipt = deliver(&store, &dir, &s, &work, &["out/render.png".into(), "out/Widget Part.3MF".into()], Some(" the lid, as asked ")).await;
        assert_eq!(receipt.refused, Vec::new(), "{receipt:?}");
        assert_eq!(receipt.shown.len(), 2, "{receipt:?}");
        assert!(receipt.unrecorded.is_none(), "{:?}", receipt.unrecorded);
        let rows = store.session_attachments(&s.id).unwrap();
        assert_eq!(rows.len(), 2);
        for sent in &receipt.shown {
            let row = rows.iter().find(|r| r.id == sent.id).unwrap_or_else(|| panic!("{} has a row: {rows:?}", sent.name));
            assert_eq!(row.from, ASSISTANT, "a sent file is the assistant's");
            assert_eq!(row.note.as_deref(), Some("the lid, as asked"));
            assert_eq!(row.bytes, sent.bytes);
            assert_eq!(sent.path, Path::new(&sent.path).canonicalize().unwrap().to_string_lossy(), "the receipt names the stored copy where it is");
            assert_eq!(std::fs::read(&sent.path).unwrap().len() as i64, row.bytes);
        }
        let picture = rows.iter().find(|r| r.name == "render.png").unwrap();
        let file = rows.iter().find(|r| r.name == "Widget Part.3MF").unwrap();
        let (picture, file) = (picture, file);
        assert_eq!((picture.name.as_str(), picture.media_type.as_str(), picture.bytes), ("render.png", "image/png", 72));
        assert_eq!((file.name.as_str(), file.media_type.as_str(), file.bytes), ("Widget Part.3MF", "model/3mf", 14));
        assert!(picture.source.as_deref().unwrap().ends_with("out/render.png"), "{}", picture.source.as_deref().unwrap_or(""));
        assert!(receipt.shown[0].path.ends_with(&format!("{}.png", picture.id)), "{}", receipt.shown[0].path);
        assert!(receipt.shown[1].path.ends_with(&format!("{}.3mf", file.id)), "{}: the copy keeps the extension the default application needs", receipt.shown[1].path);
        assert!(receipt.shown[0].path.contains("/attachments/"), "{}", receipt.shown[0].path);
        let text = receipt.text();
        assert!(text.starts_with("Sent to the chat: render.png (image/png, 72 B); Widget Part.3MF (model/3mf, 14 B)."), "{text}");
        assert!(!text.contains("Not sent"), "{text}");
        assert_eq!(human_bytes(1_500_000), "1.4 MB");
        assert_eq!(human_bytes(20 * 1024 * 1024), "20.0 MB");
    }

    #[tokio::test]
    async fn a_secrets_path_a_missing_path_a_folder_and_an_empty_path_are_refused_by_name() {
        let (dir, store, work) = setup("send-refuses");
        let s = session("261222-sEnd");
        let secrets_file = dir.join("secrets").join("model-gateway.toml");
        let given = vec![
            secrets_file.to_string_lossy().into_owned(),
            dir.join("secrets").join("..").join("secrets").join("model-gateway.toml").to_string_lossy().into_owned(),
            "out/missing.png".into(),
            "empty-dir".into(),
            " ".into(),
            "../../secrets/model-gateway.toml".into(),
            "out/render.png".into(),
        ];
        let receipt = deliver(&store, &dir, &s, &work, &given, None).await;
        assert_eq!(receipt.shown.len(), 1, "{receipt:?}");
        assert_eq!(receipt.shown[0].name, "render.png");
        let reasons: Vec<(&str, &str)> = receipt.refused.iter().map(|r| (r.path.as_str(), r.reason.as_str())).collect();
        assert_eq!(reasons[0].1, "it is under the sandbar secrets directory", "{reasons:?}");
        assert_eq!(reasons[1].1, "it is under the sandbar secrets directory", "a relative path with a parent step is still the secrets directory: {reasons:?}");
        assert_eq!(reasons[2].1, format!("does not exist ({})", work.join("out/missing.png").display()));
        assert_eq!(reasons[3].1, "it is a folder, not a file");
        assert_eq!(reasons[4].1, "the path is empty");
        assert_eq!(reasons[5].1, "it is under the sandbar secrets directory", "a relative path that climbs from the workspace into secrets: {reasons:?}");
        assert_eq!(store.session_attachments(&s.id).unwrap().len(), 1, "nothing refused is stored");
        let text = receipt.text();
        assert!(text.contains("Not sent: ") && text.contains("it is under the sandbar secrets directory") && text.contains("does not exist"), "{text}");
    }

    #[tokio::test]
    async fn an_oversized_picture_and_file_and_more_than_eight_files_are_refused() {
        let (dir, store, work) = setup("send-caps");
        let s = session("261222-sEnd");
        std::fs::write(work.join("out").join("big.png"), vec![0u8; 21 * 1024 * 1024]).unwrap();
        std::fs::write(work.join("out").join("big.stl"), vec![0u8; 1024]).unwrap();
        let mut paths = vec!["out/big.png".to_owned(), "out/big.stl".to_owned()];
        for i in 0..10 {
            std::fs::write(work.join("out").join(format!("p{i}.png")), png()).unwrap();
            paths.push(format!("out/p{i}.png"));
        }
        let receipt = deliver(&store, &dir, &s, &work, &paths, None).await;
        assert_eq!(receipt.shown.len(), 7, "the small .stl and the six small pictures behind the refused one fill the cap of eight paths: {receipt:?}");
        assert_eq!(receipt.shown.iter().filter(|s| s.name.ends_with(".png")).count(), 6);
        assert_eq!(receipt.shown.iter().filter(|s| s.name == "big.stl").count(), 1, "a file under the 200 MB file limit goes through");
        let reasons: Vec<(&str, &str)> = receipt.refused.iter().map(|r| (r.path.as_str(), r.reason.as_str())).collect();
        assert_eq!(reasons[0], ("out/big.png", "it is 21.0 MB, over the 20.0 MB limit for a picture"));
        assert_eq!(reasons[1..].len(), 4, "{reasons:?}");
        assert!(reasons[1..].iter().all(|(p, r)| p.starts_with("out/p") && r.starts_with("over the 8 files one call may send")), "{reasons:?}");
        let text = receipt.text();
        let not_sent = text.split("Not sent: ").nth(1).unwrap_or_default();
        assert!(not_sent.starts_with("out/big.png: it is 21.0 MB, over the 20.0 MB limit for a picture; out/p6.png: over the 8 files one call may send"), "{text}");
        assert!(not_sent.ends_with("out/p9.png: over the 8 files one call may send; send it in another call."), "{text}");
        assert_eq!(cap_for("image/webp"), (MAX_IMAGE_BYTES, "a picture"));
        assert_eq!(cap_for("model/3mf"), (MAX_FILE_BYTES, "a file"));
    }

    #[tokio::test]
    async fn the_receipt_says_so_when_nothing_was_sent_or_when_paths_is_empty() {
        let (dir, store, work) = setup("send-empty");
        let s = session("261222-sEnd");
        let nothing = deliver(&store, &dir, &s, &work, &[], None).await;
        assert_eq!(nothing.text(), "Nothing to send: give 1 to 8 paths.");
        let refused = deliver(&store, &dir, &s, &work, &["nope.txt".into()], None).await;
        assert!(refused.text().starts_with("Not sent: nope.txt: does not exist"), "{}", refused.text());
        assert_eq!(store.session_attachments(&s.id).unwrap().len(), 0);
    }

    #[tokio::test]
    async fn the_tool_offers_the_schema_and_returns_the_receipt_with_its_details() {
        let (dir, store, work) = setup("send-tool");
        let s = session("261222-sEnd");
        let t = tool(store.clone(), dir.clone(), s.clone(), work.clone());
        assert_eq!(t.schema().name, "send");
        let params = &t.schema().parameters.0;
        assert_eq!(params["properties"]["paths"]["maxItems"], 8);
        assert_eq!(params["required"], json!(["paths"]));
        let out = t.execute("call-1", json!({"paths": ["out/render.png", "nope.png"], "note": "the render"}), CancellationToken::new(), Arc::new(|_| {})).await.unwrap();
        assert_eq!(out.content.len(), 1);
        let TextContentOrImage::Text(part) = &out.content[0] else { panic!("the receipt is text") };
        let text = part.text.as_str();
        assert!(text.starts_with("Sent to the chat: render.png (image/png, 72 B)."), "{text}");
        assert!(text.contains("Not sent: nope.png: does not exist"), "{text}");
        let shown = out.details["shown"].as_array().unwrap();
        assert_eq!(shown.len(), 1);
        assert_eq!((shown[0]["name"].as_str().unwrap(), shown[0]["note"].as_str().unwrap()), ("render.png", "the render"));
        assert!(shown[0]["path"].as_str().unwrap().ends_with(".png"));
        assert_eq!(out.details["refused"][0]["path"], "nope.png");
        let empty = t.execute("call-2", json!({"paths": []}), CancellationToken::new(), Arc::new(|_| {})).await;
        assert!(empty.as_ref().is_err_and(|e| e.to_string().contains("needs 1 to 8 paths")), "{empty:?}");
        let bad = t.execute("call-3", json!({"paths": "out/render.png"}), CancellationToken::new(), Arc::new(|_| {})).await;
        assert!(bad.as_ref().is_err_and(|e| e.to_string().contains("do not match the schema")), "{bad:?}");
    }

    #[test]
    fn the_offered_description_says_to_send_on_the_tools_own_initiative_and_keeps_its_facts() {
        let (dir, store, work) = setup("send-description");
        let t = tool(store, dir, session("261222-sEnd"), work);
        let description = t.schema().description.as_str();
        for said in [
            "Hand files to the person in the chat.",
            "Use it on your own initiative, not only when asked",
            "picture, render, 3D model, document, chart or other file the person would want to look at",
            "in that same turn rather than only naming its path",
            "shows as a thumbnail",
            "a card the person can open or save",
            "1 to 8 paths",
            "read the receipt before saying a file was sent",
        ] {
            assert!(description.contains(said), "the offered description says {said:?}: {description}");
        }
    }

    #[test]
    fn under_climbs_lexically_and_matches_a_prefix_as_whole_components() {
        assert!(under(Path::new("/h/secrets/key"), Path::new("/h/secrets")));
        assert!(under(Path::new("/h/work/../secrets/key"), Path::new("/h/secrets")));
        assert!(!under(Path::new("/h/work/../../secrets/key"), Path::new("/h/secrets")), "two steps up from /h/work leave /h altogether");
        assert!(!under(Path::new("/h/secrets-backup/key"), Path::new("/h/secrets")));
        assert!(!under(Path::new("/h/work/./x"), Path::new("/h/secrets")));
        assert_eq!(resolve(Path::new("/w/repo"), "out/a.png"), PathBuf::from("/w/repo/out/a.png"));
        assert_eq!(resolve(Path::new("/w/repo"), "/abs/a.png"), PathBuf::from("/abs/a.png"));
    }
}
