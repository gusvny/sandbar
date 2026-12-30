//! The rpi-harness transcript helpers: where a transcript lives, who holds its writer lock,
//! how a turn takes a crashed writer's lock over, and how the JSONL file is read back as the
//! message rows the API and the cost figures use.
//!
//! The transcript is the conversation's product state: the database keeps the index (kind and
//! path), rpi-harness writes the JSONL. These helpers moved here from `control::sessions`
//! unchanged; the control plane re-exports them, and the few that write to the store take the
//! store as the [`crate::services::SessionStore`] trait.
//!
//! [`SessionMessageRow`] is defined here because it is the reader's own row shape; the control
//! plane's store persists it and re-exports it as `control::store::SessionMessageRow`.
#![allow(unreachable_pub)]
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::RngCore;
use rpi_ai::types::{
    Api, AssistantMessage, Content, StopReason, Usage, UserContent, UserMessage,
};
use rpi_harness::session::context::CustomEntryContextMessageProjector;
pub use rpi_harness::session::jsonl::JsonlSessionStorage;
use rpi_harness::session::jsonl::types::JsonlV4Header;
pub use rpi_harness::session::memory::SystemClock;
pub use rpi_harness::session::session::{DefaultIdGenerator, Session as HarnessSession};
use rpi_harness::session::types::{Entry, EntryOrder, EntryQuery};
use rpi_tools::OsExecutionEnv;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};

use crate::history::tokens_short;
use crate::services::{SessionInfo, SessionStore};


/// One message of a session: `user` or `assistant`. An assistant message is stored when its
/// turn ends, with `status` (`done` | `stopped` | `error`), the gateway-measured `usage`,
/// the Pi turn count, and the working-tree context the agent was given for that turn.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionMessageRow {
    pub id: i64,
    pub session_id: String,
    pub at: String,
    pub role: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Value>,
    /// The model that answered an assistant message; absent for user and system rows.
    pub model: Option<String>,
    pub status: Option<String>,
    pub usage: Option<Value>,
    pub turns: Option<i64>,
    pub context: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meter: Option<Value>,
    /// The history token budget this turn was assembled against, and how many older
    /// messages were dropped to fit it (assistant rows only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_cap: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_dropped: Option<i64>,
    /// The attachment ids the person sent with this message (user rows only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<String>>,
    /// The tool calls of an assistant turn, read back from the transcript. Old rows have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Value>,
    /// The permission the turn ran under (read-only, workspace-write or full-access), from the
    /// turn's context entry. Assistant rows only; old rows and task transcripts have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission: Option<String>,
}

impl SessionMessageRow {
    pub fn is_transcript_note(&self) -> bool {
        self.status.as_deref() == Some(TRANSCRIPT_NOTE)
    }
}

/// A fresh session API token: 32 random bytes, base64url without padding.
pub fn new_api_token() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// The transcript entry type a turn's working-tree context is stored in. rpi-harness has no
/// `system` entry of its own; the system-like form it supports is an `Entry::Custom` with a
/// registered entry projector, which the harness replays into the model context on resume. The
/// entry also carries the turn's attachment ids and the permission the turn ran under.
pub const CONTEXT_ENTRY_TYPE: &str = "sandbar.context";
/// A quiet system row (rename, model change, end) written as a custom message entry.
pub const NOTICE_ROLE: &str = "sandbar.notice";
/// Attachment ids a person sent with the next user message, for the reader on reload.
pub const USER_META_ENTRY_TYPE: &str = "sandbar.user";
pub const WAKE_ENTRY_TYPE: &str = "sandbar.wake";
/// A user message steered into a running turn: it is queued into the agent loop and the
/// harness writes the delivered message when the loop drains the queue. This entry records
/// it at once, so the transcript shows it in order while the turn still runs.
pub const STEER_ENTRY_TYPE: &str = "sandbar.steered";
/// The gateway token id of one turn, so ending the session can revoke every turn's token.
pub const USAGE_ENTRY_TYPE: &str = "sandbar.usage";
pub const METER_ENTRY_TYPE: &str = "sandbar.meter";
/// A job's exit handed to the agent loop, or a job stopped when its turn ended
/// ([`crate::jobs`]). A delivered exit names the queue entry the harness writes the exit
/// message under, so the reader hides that message (it is the loop's input, not the person's)
/// and shows the job row on the assistant turn that started the job.
pub const JOB_ENTRY_TYPE: &str = "sandbar.job";
pub const WAIT_ENTRY_TYPE: &str = "sandbar.wait";
pub const CONTEXT_EDIT_ENTRY_TYPE: &str = "sandbox.context_edit";
pub const ATTACHMENT_ENTRY_TYPE: &str = "sandbar.attachment";

/// Epoch milliseconds; the timestamp an injected message carries.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// The year and month an id carries (`251202-...` -> `2025`, `12`). Ids are drawn from the
/// UTC clock, so the shard needs no separate date column.
pub fn year_month_of_id(id: &str) -> Option<(String, String)> {
    let date = id.get(..6)?;
    if !date.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let year: u32 = format!("20{}", &date[..2]).parse().ok()?;
    let month: u32 = date[2..4].parse().ok()?;
    (1..=12).contains(&month).then(|| (format!("{year:04}"), format!("{month:02}")))
}

/// The directory holding one session's transcript and attachments.
/// Chat sessions are sharded by the id's year and month; the super agent is long-lived and
/// not sharded. Task/review rounds use [`task_round_transcript_path`] instead.
pub fn session_transcript_dir(data_dir: &Path, kind: &str, project: &str, id: &str) -> PathBuf {
    let root = data_dir.join("sessions");
    match kind {
        "agent" => root.join("agent").join(project).join(id),
        "task" | "review" => {
            let (year, month) = year_month_of_id(id).unwrap_or_else(|| ("0000".into(), "00".into()));
            root.join("tasks").join(year).join(month).join(id)
        }
        _ => {
            let (year, month) = year_month_of_id(id).unwrap_or_else(|| ("0000".into(), "00".into()));
            root.join("chat").join(project).join(year).join(month).join(id)
        }
    }
}

/// The transcript file rpi-harness writes for a chat/agent session.
pub fn transcript_path(data_dir: &Path, kind: &str, project: &str, id: &str) -> PathBuf {
    session_transcript_dir(data_dir, kind, project, id).join("transcript.jsonl")
}

/// The transcript file for one agent or review round of a task.
pub fn task_round_transcript_path(data_dir: &Path, task_id: &str, kind: &str, round: i64) -> PathBuf {
    let (year, month) = year_month_of_id(task_id).unwrap_or_else(|| ("0000".into(), "00".into()));
    data_dir
        .join("sessions")
        .join("tasks")
        .join(year)
        .join(month)
        .join(task_id)
        .join(format!("{kind}-{round}.jsonl"))
}

/// The directory a session's images live in: beside its transcript.
pub fn attachments_dir(data_dir: &Path, kind: &str, project: &str, id: &str) -> PathBuf {
    session_transcript_dir(data_dir, kind, project, id).join("attachments")
}

/// A new chat session's transcript path. Chat is the ordinary kind.
pub fn chat_transcript_path(data_dir: &Path, project: &str, id: &str) -> PathBuf {
    transcript_path(data_dir, "chat", project, id)
}


pub fn transcript_header(id: &str, cwd: &Path) -> JsonlV4Header {
    JsonlV4Header::new(
        id.to_owned(),
        chrono::Utc::now().timestamp_millis(),
        cwd.to_string_lossy().into_owned(),
        None,
        None,
        None,
    )
}

pub fn transcript_fs(cwd: &Path) -> Arc<OsExecutionEnv> {
    Arc::new(OsExecutionEnv::with_cwd(cwd.to_path_buf()))
}

/// The OS lock file rpi-harness takes beside a transcript while a writer owns it.
pub fn transcript_lock_path(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.lock", path.to_string_lossy()))
}

/// The control plane's ownership record beside rpi-harness's lock file. The harness writes
/// only a monotonically increasing fence into the lock file, not who holds it, so the turn
/// that opens the harness records the serve process, its pid and the turn/round here.
pub fn transcript_lock_owner_path(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.owner", transcript_lock_path(path).to_string_lossy()))
}

/// Who took a transcript's writer lock. `serve_id` is a random value drawn once per serve
/// process, so a restart is visible even in the unlikely case that the new serve reuses the
/// old pid.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TranscriptLockOwner {
    /// The process that opened the harness (the serve process, in production).
    pub pid: u32,
    /// The serve process that wrote this record.
    pub serve_pid: u32,
    /// A random id for that serve process.
    pub serve_id: String,
    /// The chat turn or task/review round that owns the lock.
    pub turn: String,
}

pub fn serve_instance_id() -> &'static str {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(new_api_token)
}

/// A fresh identity for one chat turn. It keeps a previous turn's record (or a live turn of
/// another session with the same transcript) from being mistaken for this turn.
pub fn new_turn_id(kind: &str, id: &str) -> String {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    format!("{kind}:{id}:{}:{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
}

pub fn read_transcript_lock_owner(path: &Path) -> Option<TranscriptLockOwner> {
    let text = fs::read_to_string(transcript_lock_owner_path(path)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Record this process and turn as the lock's owner. Called immediately before the harness
/// opens the transcript, so a later turn can tell a live writer from a crash's leftovers.
pub fn record_transcript_lock_owner(path: &Path, turn: &str) -> std::io::Result<()> {
    let owner = TranscriptLockOwner {
        pid: std::process::id(),
        serve_pid: std::process::id(),
        serve_id: serve_instance_id().to_owned(),
        turn: turn.to_owned(),
    };
    let text = serde_json::to_vec(&owner).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let owner_path = transcript_lock_owner_path(path);
    if let Some(dir) = owner_path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(&owner_path, text)
}

/// A lock is stale when its owner is gone, when another serve process wrote it (a restart),
/// or when it belongs to an earlier turn/round of this process. A lock this live serve took
/// for the turn that is still running is respected.
pub fn transcript_lock_is_stale(owner: &TranscriptLockOwner, turn: &str) -> bool {
    if !crate::procs::alive(owner.pid) {
        return true;
    }
    let me = std::process::id();
    if owner.serve_pid != me {
        return true;
    }
    if !owner.serve_id.is_empty() && owner.serve_id != serve_instance_id() {
        return true;
    }
    owner.turn != turn
}

/// Take over a transcript's writer lock when the turn that wrote it is no longer alive.
/// Unlinking is the takeover: a command killed with the serve may still share the old lock
/// file's open description (and its flock), but the next writer creates and locks a new file
/// at the same path. Returns true when a lock from another owner was removed.
pub fn take_over_stale_transcript_lock(path: &Path, turn: &str) -> bool {
    let lock = transcript_lock_path(path);
    let owner_path = transcript_lock_owner_path(path);
    if !lock.exists() {
        // A record with no lock is a turn that failed before opening the harness, or one
        // whose lock is already gone; it is not a lock to take over.
        let _ = fs::remove_file(&owner_path);
        return false;
    }
    let stale = match read_transcript_lock_owner(path) {
        Some(owner) => transcript_lock_is_stale(&owner, turn),
        // rpi-harness never writes this record; a lock without one came from an older
        // process (or a crash before the record landed) and cannot name a live turn.
        None => true,
    };
    if !stale {
        return false;
    }
    match fs::remove_file(&lock) {
        Ok(()) => {
            let _ = fs::remove_file(&owner_path);
            eprintln!("[sessions] took over stale transcript lock {}", lock.display());
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let _ = fs::remove_file(&owner_path);
            true
        }
        Err(e) => {
            eprintln!("[sessions] cannot take over {}: {e}", lock.display());
            false
        }
    }
}

/// Make the transcript writable for this turn: take over a crashed turn's lock, then record
/// this turn as its owner before the harness opens it.
pub fn prepare_transcript_writer(path: &Path, turn: &str) {
    take_over_stale_transcript_lock(path, turn);
    if let Err(e) = record_transcript_lock_owner(path, turn) {
        eprintln!("[sessions] cannot record the transcript lock owner {}: {e}", path.display());
    }
}

/// Remove every transcript lock sidecar left under the data directory's sessions tree. The
/// harness and its open writer never outlive the serve process that started them, so at
/// serve start every one of these files is a crash leftover.
pub fn clear_transcript_locks(data_dir: &Path) -> usize {
    fn walk(dir: &Path, removed: &mut usize) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else { continue };
            if file_type.is_dir() {
                walk(&path, removed);
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !(name.ends_with(".jsonl.lock") || name.ends_with(".jsonl.lock.owner")) {
                continue;
            }
            match fs::remove_file(&path) {
                Ok(()) => *removed += 1,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => eprintln!("[sessions] cannot remove stale lock {}: {e}", path.display()),
            }
        }
    }
    let mut removed = 0;
    walk(&data_dir.join("sessions"), &mut removed);
    removed
}

/// Remove a transcript's companion lock file (and its ownership record) after its writer
/// lease is released. The files carry no session data; rpi-harness creates the lock again
/// for the next writer.
pub fn remove_transcript_lock(path: &Path) {
    let lock = transcript_lock_path(path);
    match fs::remove_file(&lock) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => eprintln!("[sessions] cannot remove {}: {e}", lock.display()),
    }
    let owner = transcript_lock_owner_path(path);
    match fs::remove_file(&owner) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => eprintln!("[sessions] cannot remove {}: {e}", owner.display()),
    }
}

/// Create a session transcript at `path` unless it already exists. The header is Pi's v4
/// session header (id, cwd, version), written by rpi-harness's JSONL storage. Initialization
/// takes and releases a writer lease; the lock file goes with it so the file is never left
/// looking owned before the first turn.
pub async fn create_transcript(path: &Path, id: &str, cwd: &Path) -> anyhow::Result<()> {
    if path.is_file() {
        return Ok(());
    }
    let dir = path.parent().ok_or_else(|| anyhow::anyhow!("transcript path {} has no directory", path.display()))?;
    fs::create_dir_all(dir).map_err(|e| anyhow::anyhow!("cannot create {}: {e}", dir.display()))?;
    let header = transcript_header(id, cwd);
    let storage = JsonlSessionStorage::create(
        transcript_fs(cwd),
        &path.to_string_lossy(),
        header,
        Arc::new(SystemClock),
        Arc::new(DefaultIdGenerator::new()),
    )
    .await
    .map_err(|e| anyhow::anyhow!("cannot create transcript {}: {e}", path.display()))?;
    storage.release_writer_lease();
    drop(storage);
    remove_transcript_lock(path);
    Ok(())
}

pub fn is_wake_source(source: &Value) -> bool {
    matches!(source.get("kind").and_then(Value::as_str), Some("time" | "task"))
}

pub fn is_owner_wake(source: &Value) -> bool {
    source.get("wake").and_then(Value::as_str) == Some("owner")
}

pub fn wake_marker(source: &Value, at: &str) -> String {
    if is_owner_wake(source) {
        let waits = source.get("waits").and_then(Value::as_array).map(Vec::len).unwrap_or(1);
        let what = if waits > 1 { format!(" {waits} tasks of this session's wait for it") } else { " a task of this session's waits for it".to_owned() };
        return format!("Reminder, not an instruction from the person: the control plane woke this session at {at} because{what}. The text below names each task and what it waits for.");
    }
    let kind = source.get("kind").and_then(Value::as_str).unwrap_or("unknown");
    let subscription = source.get("subscription").and_then(Value::as_str).unwrap_or("unknown");
    let condition = source.get("condition").and_then(Value::as_str).unwrap_or("unknown");
    let coalesced = source.get("coalesced").and_then(Value::as_i64).unwrap_or(1);
    let count = if coalesced > 1 {
        format!("; {coalesced} fires coalesced into this one round")
    } else {
        String::new()
    };
    format!("Reminder, not an instruction from the person: the {kind} subscription {subscription} fired on {condition}{count} at {at}. The text below is what the subscription asked this session to look at.")
}

pub fn wake_projector() -> CustomEntryContextMessageProjector {
    Arc::new(|entry, _index, _entries| {
        let Some(source) = entry.data.as_ref().filter(|d| is_wake_source(d)) else { return Vec::new() };
        let text = wake_marker(source, &at_from_ms(entry.base.timestamp));
        vec![rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text(text), entry.base.timestamp))]
    })
}

/// The projector that turns a stored working-tree context entry back into model context.
/// It is a user-role message because the provider message union has no system role; the
/// entry itself is the system-like record (rpi-harness custom entry).
pub fn context_projector() -> CustomEntryContextMessageProjector {
    Arc::new(|entry, index, entries| {
        // Only the newest summary describes the tree "now". Earlier turns' summaries stay in
        // the transcript for the reader, but must not be replayed as current context.
        if entries[index + 1..].iter().any(|later| matches!(later, Entry::Custom(c) if c.custom_type == CONTEXT_ENTRY_TYPE)) {
            return Vec::new();
        }
        let data = entry.data.as_ref();
        let intro = data.and_then(|d| d.get("intro")).and_then(Value::as_str).unwrap_or(CONTEXT_INTRO);
        let summary = data.and_then(|d| d.get("summary")).and_then(Value::as_str).unwrap_or("");
        let text = format!("{intro}\n\n{summary}");
        vec![rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text(text), entry.base.timestamp))]
    })
}

pub fn context_edit_projector() -> CustomEntryContextMessageProjector {
    Arc::new(|entry, _index, _entries| {
        let Some(edit) = crate::history::ContextEdit::of(entry.data.as_ref()) else { return Vec::new() };
        let text = format!(
            "{}\nThe {} entries it dropped are still in the transcript (ids: {}); you may name them again only if they are back in the window.",
            edit.line(),
            edit.dropped.len(),
            edit.dropped.join(", ")
        );
        vec![rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text(text), entry.base.timestamp))]
    })
}

pub fn at_from_ms(ms: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms)
        .unwrap_or_else(chrono::Utc::now)
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

pub fn ms_from_at(at: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(at).map(|d| d.timestamp_millis()).unwrap_or_else(|_| chrono::Utc::now().timestamp_millis())
}

pub fn usage_from_row(value: Option<&Value>) -> Usage {
    let mut usage = Usage::zero();
    if let Some(v) = value {
        usage.input = v.get("input").and_then(Value::as_i64).unwrap_or(0);
        usage.output = v.get("output").and_then(Value::as_i64).unwrap_or(0);
        usage.cache_read = v.get("cached").or_else(|| v.get("cache_read")).and_then(Value::as_i64).unwrap_or(0);
        usage.cache_write = v.get("cache_write").and_then(Value::as_i64).unwrap_or(0);
        usage.reasoning = v.get("reasoning").and_then(Value::as_i64);
        usage.total_tokens = usage.input + usage.output;
    }
    usage
}

/// A gateway usage object in a message row's `tokens` shape. The gateway is the authority
/// for a turn's tokens: its `prompt_tokens` is the whole input (cached included), the same
/// number the SSE result and an activity row use. `None` when the gateway measured no
/// tokens for the turn (its fields are null), so the harness's own numbers stay visible.
pub fn gateway_usage_fields(value: &Value) -> Option<Value> {
    let num = |key: &str| value.get(key).and_then(Value::as_i64);
    let input = num("input").or_else(|| num("prompt_tokens"));
    let output = num("output").or_else(|| num("completion_tokens"));
    let cached = num("cached").or_else(|| num("cache_read")).or_else(|| num("cache_read_tokens"));
    if input.is_none() && output.is_none() && cached.is_none() {
        return None;
    }
    Some(json!({
        "input": input.unwrap_or(0),
        "output": output.unwrap_or(0),
        "cached": cached.unwrap_or(0),
    }))
}

/// Whether the gateway measured any token counts for a turn. A usage answer whose fields
/// are all null is a turn the proxy could not measure; it must not erase the harness's
/// numbers.
pub fn gateway_usage_measured(value: &Value) -> bool {
    ["prompt_tokens", "completion_tokens", "cache_read_tokens", "input", "output", "cached"]
        .iter()
        .any(|key| value.get(*key).and_then(Value::as_i64).is_some())
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Meter {
    pub turn: i64,
    pub input_tokens: Option<i64>,
    pub cached_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub measured_turns: i64,
    pub session_input_tokens: Option<i64>,
    pub session_cached_tokens: Option<i64>,
    pub session_output_tokens: Option<i64>,
    pub context_tokens: Option<i64>,
    pub window_tokens: i64,
    #[serde(default)]
    pub tool_result_tokens: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unmeasured_reason: Option<String>,
    pub elapsed_s: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UsageTotals {
    pub turns: i64,
    pub measured: i64,
    pub input: Option<i64>,
    pub cached: Option<i64>,
    pub output: Option<i64>,
}

fn measured_count(value: Option<&Value>, key: &str) -> Option<i64> {
    value.and_then(|v| v.get(key)).and_then(Value::as_i64).filter(|n| *n >= 0)
}

fn usage_counts(value: Option<&Value>) -> [Option<i64>; 3] {
    [measured_count(value, "prompt_tokens"), measured_count(value, "cache_read_tokens"), measured_count(value, "completion_tokens")]
}

fn add_measured(total: Option<i64>, this: Option<i64>) -> Option<i64> {
    match (total, this) {
        (Some(total), Some(this)) => Some(total + this),
        (None, Some(this)) => Some(this),
        (Some(total), None) => Some(total),
        (None, None) => None,
    }
}

pub fn usage_totals(entries: &[Entry]) -> UsageTotals {
    let mut totals = UsageTotals::default();
    for entry in entries {
        let Entry::Custom(custom) = entry else { continue };
        if custom.custom_type != USAGE_ENTRY_TYPE {
            continue;
        }
        totals.turns += 1;
        let usage = custom.data.as_ref().and_then(|d| d.get("usage")).filter(|v| v.is_object());
        let [input, cached, output] = usage_counts(usage);
        if input.is_some() || cached.is_some() || output.is_some() {
            totals.measured += 1;
        }
        totals.input = add_measured(totals.input, input);
        totals.cached = add_measured(totals.cached, cached);
        totals.output = add_measured(totals.output, output);
    }
    totals
}

impl Meter {
    pub fn of(data: Option<&Value>) -> Option<Self> {
        data.cloned().and_then(|v| serde_json::from_value(v).ok())
    }

    pub fn of_usage(usage: Option<&Value>, prior: UsageTotals, context_tokens: Option<i64>, window_tokens: i64, elapsed_s: i64) -> Self {
        let [input, cached, output] = usage_counts(usage);
        let measured = input.is_some() || cached.is_some() || output.is_some();
        Self {
            turn: prior.turns + 1,
            input_tokens: input,
            cached_tokens: cached,
            output_tokens: output,
            measured_turns: prior.measured + i64::from(measured),
            session_input_tokens: add_measured(prior.input, input),
            session_cached_tokens: add_measured(prior.cached, cached),
            session_output_tokens: add_measured(prior.output, output),
            context_tokens: context_tokens.filter(|t| *t >= 0),
            window_tokens,
            tool_result_tokens: None,
            unmeasured_reason: None,
            elapsed_s: elapsed_s.max(0),
        }
    }

    pub fn with_tool_results(mut self, tokens: Option<i64>) -> Self {
        self.tool_result_tokens = tokens.filter(|t| *t >= 0);
        self
    }

    pub fn line(&self) -> String {
        let unmeasured = match &self.unmeasured_reason {
            Some(reason) => format!("this turn's tokens were not measured ({reason})"),
            None => "this turn's tokens were not measured".to_owned(),
        };
        let mut parts = vec![
            format!("turn {}", self.turn),
            counted("this turn", &unmeasured, self.input_tokens, self.cached_tokens, self.output_tokens),
        ];
        if let Some(context) = self.context_tokens.filter(|_| self.window_tokens > 0) {
            let tools = self.tool_result_tokens.filter(|t| *t > 0).map(|t| format!(", {} in tool results", tokens_short(t as usize))).unwrap_or_default();
            parts.push(format!("context {} of a {} budget{tools}", tokens_short(context as usize), tokens_short(self.window_tokens as usize)));
        }
        let mut session = counted("session", "the session's tokens were not measured", self.session_input_tokens, self.session_cached_tokens, self.session_output_tokens);
        if self.measured_turns > 0 && self.measured_turns < self.turn && (self.session_input_tokens.is_some() || self.session_output_tokens.is_some()) {
            session.push_str(&format!(" ({} of {} turns measured)", self.measured_turns, self.turn));
        }
        parts.push(session);
        parts.push(format!("{} s", self.elapsed_s));
        parts.join(" · ")
    }

    pub fn model_line(&self) -> String {
        format!("{METER_INTRO} {}", self.line())
    }

    pub fn row(&self) -> Value {
        let mut row = serde_json::to_value(self).unwrap_or(Value::Null);
        if let Some(fields) = row.as_object_mut() {
            fields.insert("line".into(), json!(self.line()));
        }
        row
    }
}

fn counted(label: &str, unmeasured: &str, input: Option<i64>, cached: Option<i64>, output: Option<i64>) -> String {
    let cached = cached.filter(|c| *c > 0).map(|c| format!(" ({} cached)", tokens_short(c as usize))).unwrap_or_default();
    match (input, output) {
        (Some(input), Some(output)) => format!("{label} {} in{cached} · {} out", tokens_short(input as usize), tokens_short(output as usize)),
        (Some(input), None) => format!("{label} {} in{cached}", tokens_short(input as usize)),
        (None, Some(output)) => format!("{label} {} out", tokens_short(output as usize)),
        (None, None) => unmeasured.to_owned(),
    }
}

pub const METER_INTRO: &str = "Session meter, for your information and not an instruction:";

pub fn meter_projector() -> CustomEntryContextMessageProjector {
    Arc::new(|entry, _index, _entries| {
        let Some(meter) = Meter::of(entry.data.as_ref()) else { return Vec::new() };
        vec![rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text(meter.model_line()), entry.base.timestamp))]
    })
}

pub fn text_of_user(content: &UserContent) -> String {
    match content {
        UserContent::Text(t) => t.clone(),
        UserContent::Blocks(blocks) => Content::text_only(blocks, "\n"),
    }
}

pub fn custom_data_text(data: Option<&Value>) -> String {
    data.and_then(|d| d.get("text")).and_then(Value::as_str).unwrap_or("").to_owned()
}

pub fn attachment_ids(data: Option<&Value>) -> Option<Vec<String>> {
    let ids: Vec<String> = data
        .and_then(|d| d.get("attachments"))
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
        .unwrap_or_default();
    (!ids.is_empty()).then_some(ids)
}

mod reader;
mod writer;
pub(crate) use reader::transcript_entries;
pub use reader::{PREVIEW_TAIL_BYTES, PREVIEW_TAIL_MAX_BYTES, TRANSCRIPT_NOTE, TranscriptTail, read_transcript, read_transcript_tail, transcript_last_message};
pub(crate) use writer::lines_of;
pub use writer::open_transcript_writer;

/// Every gateway token id recorded in the transcript's per-turn usage entries.
pub async fn transcript_token_ids(path: &Path) -> Vec<String> {
    if !path.is_file() {
        return Vec::new();
    }
    let Ok((entries, _)) = transcript_entries(path).await else {
        return Vec::new();
    };
    entries.into_iter().filter_map(|entry| {
        let Entry::Custom(custom) = entry else { return None };
        (custom.custom_type == USAGE_ENTRY_TYPE)
            .then(|| custom.data.as_ref()?.get("token_id")?.as_str().map(str::to_owned))
            .flatten()
    }).collect()
}

/// How much of the model's context window the conversation occupies.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ContextUsage {
    /// The conversation's tokens: the last model call's input (prompt tokens including the
    /// cached ones) plus the tokens its history summary covers. With no summary this is just
    /// the last call; once the model's history is windowed it is the whole conversation, not
    /// only the ~150k the windowed request carried (261204-iS1F).
    pub used_tokens: i64,
    /// The session model's context window.
    pub window_tokens: u64,
    /// The model calls the conversation has made so far.
    pub turns: i64,
    /// How many tokens of the conversation fell out of the history window and are covered by
    /// its summary (0 when nothing has fallen out, 261204-iS1F).
    pub summarised_tokens: u64,
}

impl ContextUsage {
    /// The `context` object `GET /v1/sessions/{id}` returns.
    pub fn view(&self) -> Value {
        json!({
            "used_tokens": self.used_tokens,
            "window_tokens": self.window_tokens,
            "turns": self.turns,
            "summarised_tokens": self.summarised_tokens,
        })
    }

    /// The numbers from one model call: rpi splits `prompt_tokens` into the uncached input,
    /// `cache_read` and `cache_write`, so all three make up what the model was given.
    pub fn from_call(usage: &Usage, turns: i64, window_tokens: u64) -> ContextUsage {
        ContextUsage {
            used_tokens: usage.input + usage.cache_read + usage.cache_write,
            window_tokens,
            turns,
            summarised_tokens: 0,
        }
    }
}

/// The system row a model change leaves in the conversation (not shown as a user or assistant
/// message).
pub fn thinking_change_message(thinking: &str) -> String {
    format!("thinking set to {thinking}")
}

/// The system row a permission change leaves in the conversation. Full access says what it
/// means, so the transcript itself records that the person was warned.
pub fn permission_change_message(permission: &str) -> String {
    if permission == crate::types::FULL_ACCESS {
        "permission set to full-access: commands run without the sandbox".to_owned()
    } else {
        format!("permission set to {permission}")
    }
}

pub fn model_change_message(model: &str) -> String {
    format!("model set to {model}")
}

/// One steered message that is still waiting for a later turn: its transcript queue id and
/// the person's words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingSteer {
    pub entry_id: String,
    pub text: String,
}

/// The steered messages a later turn still has to deliver, oldest first. A message that was
/// delivered (the harness wrote a user message under its queue id) is not pending. This reads
/// the same entries as `read_transcript`, so the status the session view shows and what the
/// next turn delivers cannot disagree.
pub async fn read_pending_steers(path: &Path) -> anyhow::Result<Vec<PendingSteer>> {
    Ok(read_pending_steers_with_status(path).await?.into_iter().map(|(steer, _)| steer).collect())
}

/// The same list with the last status each message was stored with (`steered` or `queued`):
/// a serve start needs to tell a message already rewritten as queued from one it has to
/// rewrite itself.
async fn read_pending_steers_with_status(path: &Path) -> anyhow::Result<Vec<(PendingSteer, String)>> {
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let (entries, _) = transcript_entries(path).await?;
    let mut order: Vec<String> = Vec::new();
    let mut text: BTreeMap<String, String> = BTreeMap::new();
    let mut status: BTreeMap<String, String> = BTreeMap::new();
    let mut delivered: BTreeSet<String> = BTreeSet::new();
    for entry in &entries {
        match entry {
            Entry::Custom(entry) if entry.custom_type == STEER_ENTRY_TYPE => {
                let data = entry.data.as_ref();
                let id = data.and_then(|d| d.get("entry_id")).and_then(Value::as_str).unwrap_or("");
                if id.is_empty() {
                    continue;
                }
                if !text.contains_key(id) {
                    order.push(id.to_owned());
                }
                text.insert(id.to_owned(), data.and_then(|d| d.get("text")).and_then(Value::as_str).unwrap_or("").to_owned());
                status.insert(id.to_owned(), data.and_then(|d| d.get("status")).and_then(Value::as_str).unwrap_or("steered").to_owned());
            }
            Entry::Message(entry) if matches!(entry.message, rpi_agent::AgentMessage::User(_)) => {
                delivered.insert(entry.base.id.clone());
            }
            _ => {}
        }
    }
    let pending: Vec<String> = order
        .into_iter()
        .filter(|id| !delivered.contains(id) && text.get(id).is_some_and(|t| !t.is_empty()))
        .filter(|id| matches!(status.get(id).map(String::as_str), Some("steered" | "queued")))
        .collect();
    Ok(pending
        .into_iter()
        .map(|id| {
            let state = status.get(&id).cloned().unwrap_or_else(|| "steered".to_owned());
            (PendingSteer { entry_id: id.clone(), text: text.remove(&id).unwrap_or_default() }, state)
        })
        .collect())
}

/// Serve start: a steer a turn never delivered becomes an ordinary queued message. The turn's
/// own end writes that (`turn.rs` does it for stop, error and stall), but a restart kills the
/// process before it can, leaving the bare `sandbar.steered` entry that `read_transcript`
/// shows as `steered` — the status line's "Steering…" forever, and nothing after it in the
/// conversation. Rewrite each such leftover as `queued`, so the session view says so and the
/// next turn delivers it as an ordinary message. Returns how many messages it queued; a
/// message the harness already delivered, or one already rewritten, is left alone.
pub async fn queue_undelivered_steers(path: &Path) -> anyhow::Result<usize> {
    let leftover: Vec<PendingSteer> = read_pending_steers_with_status(path)
        .await?
        .into_iter()
        .filter(|(_, status)| status != "queued")
        .map(|(steer, _)| steer)
        .collect();
    if leftover.is_empty() {
        return Ok(0);
    }
    let cwd = path.parent().unwrap_or_else(|| Path::new("."));
    let storage = open_transcript_writer(path, cwd).await?;
    let hs = HarnessSession::new(Arc::new(storage), None);
    let mut written = 0;
    let mut failure: Option<anyhow::Error> = None;
    for steer in &leftover {
        match hs
            .append_custom_entry(STEER_ENTRY_TYPE, Some(json!({
                "entry_id": steer.entry_id,
                "text": steer.text,
                "status": "queued",
            })))
            .await
        {
            Ok(_) => written += 1,
            Err(e) => {
                failure = Some(anyhow::anyhow!("cannot record the queued steer in {}: {e}", path.display()));
                break;
            }
        }
    }
    // The pass opened the transcript as a writer; hand it back so the next turn opens it as
    // usual (nothing holds the conversation at serve start).
    hs.storage().release_writer_lease();
    drop(hs);
    remove_transcript_lock(path);
    match failure {
        Some(e) => Err(e),
        None => Ok(written),
    }
}

/// Queue a message for a session's next turn with no harness in flight: a restart settles a
/// job the previous process watched, and its exit must still reach the agent
/// ([`crate::jobs::recover_jobs`]). The job row goes on the turn that started it (a
/// `sandbar.job` entry); the exit is queued like a steer a turn ended under, delivered by the
/// next turn as an ordinary message before its prompt. The entry id is drawn here: no queue
/// reservation exists for it.
pub async fn queue_job_exit(path: &Path, record: &crate::jobs::JobRecord, text: &str) -> anyhow::Result<()> {
    let cwd = path.parent().unwrap_or_else(|| Path::new("."));
    let storage = open_transcript_writer(path, cwd).await?;
    let hs = HarnessSession::new(Arc::new(storage), None);
    let mut entry = crate::jobs::job_entry(record, "", "finished");
    entry["text"] = json!(text);
    let written = async {
        hs.append_custom_entry(JOB_ENTRY_TYPE, Some(entry)).await?;
        hs.append_custom_entry(STEER_ENTRY_TYPE, Some(json!({
            "entry_id": format!("job-{}-{}", record.id, now_ms()),
            "text": text,
            "status": "queued",
        }))).await
        .map(|_| ())
    }
    .await;
    hs.storage().release_writer_lease();
    drop(hs);
    remove_transcript_lock(path);
    written.map_err(|e| anyhow::anyhow!("cannot queue the job's exit in {}: {e}", path.display()))
}

pub fn is_steerable_transcript(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false };
    if name.ends_with("transcript.jsonl") {
        return true;
    }
    name.strip_prefix("agent-")
        .and_then(|round| round.strip_suffix(".jsonl"))
        .is_some_and(|round| !round.is_empty() && round.bytes().all(|b| b.is_ascii_digit()))
}

/// Serve start: `queue_undelivered_steers` over the chat and agent sessions' transcripts —
/// the only ones a steer can be written to (a task round has no person steering it). This is
/// the restart case: no turn of the previous process can end any more, so every steer one of
/// them left undelivered is queued. Returns how many messages it queued; a transcript that
/// cannot be read or written is reported and the rest still go on.
pub async fn queue_leftover_steers(data_dir: &Path) -> usize {
    fn collect(dir: &Path, paths: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else { continue };
            if file_type.is_dir() {
                collect(&path, paths);
            } else if file_type.is_file() && is_steerable_transcript(&path) {
                paths.push(path);
            }
        }
    }
    let mut paths: Vec<PathBuf> = Vec::new();
    collect(&data_dir.join("sessions/chat"), &mut paths);
    collect(&data_dir.join("sessions/agent"), &mut paths);
    paths.sort();
    let mut queued = 0;
    for path in paths {
        match queue_undelivered_steers(&path).await {
            Ok(n) => queued += n,
            Err(e) => eprintln!("[sessions] cannot queue the steers left in {}: {e:#}", path.display()),
        }
    }
    queued
}

pub fn assistant_calls(entries: &[Entry]) -> i64 {
    entries
        .iter()
        .filter(|entry| matches!(entry, Entry::Message(message) if matches!(message.message, rpi_agent::AgentMessage::Assistant(_))))
        .count() as i64
}

/// The context usage in a transcript: the conversation's tokens against the window, with how
/// many model calls it has made and how much the history summary covers.
pub async fn read_context(path: &Path, window_tokens: u64) -> anyhow::Result<ContextUsage> {
    if !path.is_file() {
        return Ok(ContextUsage { window_tokens, ..Default::default() });
    }
    let (entries, _) = transcript_entries(path).await?;
    let turns = assistant_calls(&entries);
    let mut usage = Usage::zero();
    for entry in &entries {
        let Entry::Message(entry) = entry else { continue };
        let rpi_agent::AgentMessage::Assistant(assistant) = &entry.message else { continue };
        usage = assistant.usage.clone();
    }
    // What fell out of the history window and is covered by its summary, from the newest
    // `sandbar.history` entry: the session view says how much of the conversation the model no
    // longer reads (261204-iS1F).
    let summarised_tokens = crate::history::latest_summary(&entries).map(|s| s.summarised_tokens as u64).unwrap_or(0);
    let mut usage_view = ContextUsage::from_call(&usage, turns, window_tokens);
    usage_view.summarised_tokens = summarised_tokens;
    // The view says how much of the *conversation* the model's context holds, not just the
    // windowed request: after windowing, the last call is the window (~150k) plus the compact
    // summary, while the conversation is that window plus everything the summary covers. The
    // two add up to the spec's "404k of 1M · 254k summarised", not the window's "150k".
    usage_view.used_tokens += summarised_tokens as i64;
    Ok(usage_view)
}

/// Write every stored chat message into a transcript file and mark the session's path.
/// The old rows stay where they are (the API still reads them if a transcript is missing).
pub async fn migrate_session<S: SessionStore>(store: &S, data_dir: &Path, session: &SessionInfo) -> anyhow::Result<PathBuf> {
    let path = transcript_path(data_dir, "chat", &session.project, &session.id);
    if path.is_file() {
        store.set_session_path(&session.id, &path.to_string_lossy())?;
        return Ok(path);
    }
    let workspace = store.project_workspace(&session.project).unwrap_or_else(|| data_dir.to_path_buf());
    create_transcript(&path, &session.id, &workspace).await?;
    let env = transcript_fs(&workspace);
    let storage = JsonlSessionStorage::load(
        env,
        &path.to_string_lossy(),
        Arc::new(SystemClock),
        Arc::new(DefaultIdGenerator::new()),
    )
    .await
    .map_err(|e| anyhow::anyhow!("cannot open transcript {}: {e}", path.display()))?;
    let hs = HarnessSession::new(Arc::new(storage), None);
    for row in store.session_messages(&session.id)? {
        let timestamp = ms_from_at(&row.at);
        match row.role.as_str() {
            "user" => {
                if let Some(source) = row.source.as_ref().filter(|s| is_wake_source(s)) {
                    hs.append_custom_entry(WAKE_ENTRY_TYPE, Some(source.clone())).await?;
                }
                if let Some(ids) = row.attachments.as_ref().filter(|a| !a.is_empty()) {
                    hs.append_custom_entry(USER_META_ENTRY_TYPE, Some(json!({"attachments": ids}))).await?;
                }
                hs.append_message(rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text(row.text), timestamp))).await?;
            }
            "assistant" => {
                let mut message = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", row.model.clone().unwrap_or_else(|| session.model.clone()), timestamp);
                message.content = vec![Content::text(row.text.clone())];
                message.stop_reason = match row.status.as_deref() {
                    Some("stopped") => StopReason::Aborted,
                    Some("error") => StopReason::Error,
                    _ => StopReason::Stop,
                };
                message.usage = usage_from_row(row.usage.as_ref());
                hs.append_message(rpi_agent::AgentMessage::Assistant(Box::new(message))).await?;
                for id in row.attachments.iter().flatten() {
                    hs.append_custom_entry(ATTACHMENT_ENTRY_TYPE, Some(json!({"id": id}))).await?;
                }
            }
            "system" => {
                hs.append_message(rpi_agent::AgentMessage::Custom(rpi_agent::message::CustomMessage {
                    role: NOTICE_ROLE.into(),
                    content: vec![Content::text(row.text.clone())],
                    data: json!({"text": row.text}),
                    timestamp,
                })).await?;
            }
            _ => {}
        }
    }
    store.set_session_path(&session.id, &path.to_string_lossy())?;
    Ok(path)
}

/// Migrate every old chat session that has no transcript yet. Safe to call at every start.
pub async fn migrate_legacy_sessions<S: SessionStore>(store: &S, data_dir: &Path) -> anyhow::Result<usize> {
    let mut n = 0;
    for session in store.sessions_without_path("chat")? {
        migrate_session(store, data_dir, &session).await?;
        n += 1;
    }
    Ok(n)
}

/// Make sure a session has a transcript file before a turn or a read. New sessions already
/// have one; an old session is migrated first.
pub async fn ensure_session_transcript<S: SessionStore>(store: &S, data_dir: &Path, session: &SessionInfo) -> anyhow::Result<PathBuf> {
    if session.path.as_deref().map(|p| Path::new(p).is_file()).unwrap_or(false) {
        return Ok(PathBuf::from(session.path.as_deref().unwrap_or("")));
    }
    if session.path.is_none() {
        return migrate_session(store, data_dir, session).await;
    }
    let path = session.path.as_deref().map(PathBuf::from).unwrap_or_else(|| transcript_path(data_dir, &session.kind, &session.project, &session.id));
    let workspace = store.project_workspace(&session.project).unwrap_or_else(|| data_dir.to_path_buf());
    create_transcript(&path, &session.id, &workspace).await?;
    store.set_session_path(&session.id, &path.to_string_lossy())?;
    Ok(path)
}

/// Remove a chat session's transcript directory (transcript + attachments). Task and review
/// transcripts are kept for pruning later; the super agent's transcript is never removed.
pub fn remove_session_files(data_dir: &Path, session: &SessionInfo) -> anyhow::Result<()> {
    if !matches!(session.kind.as_str(), "chat" | "bot") {
        return Ok(());
    }
    let dir = session.path.as_deref().map(PathBuf::from).and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| session_transcript_dir(data_dir, "chat", &session.project, &session.id));
    if dir.file_name().and_then(|n| n.to_str()) != Some(session.id.as_str()) {
        return Err(anyhow::anyhow!("cannot remove {}: it is not the directory of session {}", dir.display(), session.id));
    }
    match fs::remove_dir_all(&dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(anyhow::anyhow!("cannot remove {}: {e}", dir.display())),
    }
}

/// Append one quiet notice row to a round's own transcript, on the live harness session (the
/// round has ended and nothing else writes there). The row reads back as a `system` row, so a
/// person who opens the round's record sees the line in order (261204: the round's cost
/// notice, one per round).
pub fn notice_message(text: &str) -> rpi_agent::AgentMessage {
    rpi_agent::AgentMessage::Custom(rpi_agent::message::CustomMessage {
        role: NOTICE_ROLE.into(),
        content: vec![Content::text(text)],
        data: json!({"text": text}),
        timestamp: chrono::Utc::now().timestamp_millis(),
    })
}

pub async fn append_round_notice(harness: &rpi_harness::agent_harness::AgentHarness, text: &str) -> anyhow::Result<()> {
    harness
        .session()
        .append_message(notice_message(text))
        .await
        .map_err(|e| anyhow::anyhow!("cannot append a notice to the transcript: {e}"))?;
    Ok(())
}

const NOTICE_WAIT: Duration = Duration::from_millis(20);

const NOTICE_WAITS: usize = 500;

/// Append a quiet system row to an existing transcript.
pub async fn append_notice<S: SessionStore>(store: &S, data_dir: &Path, session: &SessionInfo, text: &str) -> anyhow::Result<()> {
    let turns = crate::turn::running();
    for _ in 0..NOTICE_WAITS {
        let live = match turns.get(&session.id).await {
            Some(live) => live,
            None => break,
        };
        match live.writer() {
            Some(writer) => {
                return writer.append_message(notice_message(text)).await.map(|_| ()).map_err(|e| anyhow::anyhow!("cannot append a notice to the transcript: {e}"));
            }
            None if !live.finished.load(std::sync::atomic::Ordering::SeqCst) => tokio::time::sleep(NOTICE_WAIT).await,
            None => break,
        }
    }
    let path = ensure_session_transcript(store, data_dir, session).await?;
    let workspace = store.project_workspace(&session.project).unwrap_or_else(|| data_dir.to_path_buf());
    let storage = open_transcript_writer(&path, &workspace).await?;
    let hs = HarnessSession::new(Arc::new(storage), None);
    let appended = hs.append_message(notice_message(text)).await;
    hs.storage().release_writer_lease();
    appended?;
    Ok(())
}

pub async fn append_attachments<S: SessionStore>(store: &S, data_dir: &Path, session: &SessionInfo, sent: &[Value]) -> anyhow::Result<()> {
    if sent.is_empty() {
        return Ok(());
    }
    let turns = crate::turn::running();
    for _ in 0..NOTICE_WAITS {
        let live = match turns.get(&session.id).await {
            Some(live) => live,
            None => break,
        };
        match live.writer() {
            Some(writer) => {
                for entry in sent {
                    writer.append_custom_entry(ATTACHMENT_ENTRY_TYPE, Some(entry.clone())).await.map_err(|e| anyhow::anyhow!("cannot append an attachment to the transcript: {e}"))?;
                }
                return Ok(());
            }
            None if !live.finished.load(std::sync::atomic::Ordering::SeqCst) => tokio::time::sleep(NOTICE_WAIT).await,
            None => break,
        }
    }
    let path = ensure_session_transcript(store, data_dir, session).await?;
    let workspace = store.project_workspace(&session.project).unwrap_or_else(|| data_dir.to_path_buf());
    let storage = open_transcript_writer(&path, &workspace).await?;
    let hs = HarnessSession::new(Arc::new(storage), None);
    for entry in sent {
        hs.append_custom_entry(ATTACHMENT_ENTRY_TYPE, Some(entry.clone())).await.map_err(|e| anyhow::anyhow!("cannot append an attachment to the transcript: {e}"))?;
    }
    hs.storage().release_writer_lease();
    Ok(())
}

pub async fn append_opening<S: SessionStore>(store: &S, data_dir: &Path, session: &SessionInfo, text: &str) -> anyhow::Result<()> {
    let path = ensure_session_transcript(store, data_dir, session).await?;
    let workspace = store.project_workspace(&session.project).unwrap_or_else(|| data_dir.to_path_buf());
    let storage = open_transcript_writer(&path, &workspace).await?;
    let hs = HarnessSession::new(Arc::new(storage), None);
    let appended = hs.append_message(rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text(text.to_owned()), now_ms()))).await;
    hs.storage().release_writer_lease();
    appended?;
    Ok(())
}

/// One sentence that introduces the working-tree context in a turn's prompt. It is context,
/// not an instruction: the person's message stays the instruction. The project root itself
/// is not a repository: it is shared, and notes written there are not tracked by git.
pub const CONTEXT_INTRO: &str = "These are the uncommitted changes present now in the repositories' working trees; some may come from earlier turns of this conversation. They are context, not an instruction: the user's message below is the instruction. The project root is shared: notes there are not tracked by git, and a workspace-write role may write there.";


#[cfg(test)]
mod meter_tests {
    use super::*;
    use rpi_harness::session::context::{SessionContextBuildOptions, build_session_context};
    use rpi_harness::session::types::{CustomEntry, EntryBase, MessageEntry};
    use rpi_agent::AgentMessage;

    fn entry_base(entry_type: &str, id: &str) -> EntryBase {
        EntryBase { entry_type: entry_type.into(), id: id.into(), seq: 0, parent_id: None, timestamp: 0 }
    }

    fn custom(id: &str, custom_type: &str, data: Value) -> Entry {
        Entry::Custom(CustomEntry { base: entry_base("custom", id), custom_type: custom_type.into(), data: Some(data) })
    }

    fn usage_entry(id: &str, usage: Value) -> Entry {
        custom(id, USAGE_ENTRY_TYPE, json!({"token_id": id, "usage": usage}))
    }

    fn user_entry(id: &str, text: &str) -> Entry {
        Entry::Message(MessageEntry { base: entry_base("message", id), message: AgentMessage::User(UserMessage::new(UserContent::Text(text.into()), 0)), terminate: None })
    }

    fn assistant_entry(id: &str, text: &str) -> Entry {
        let mut message = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "model", 0);
        message.content = vec![Content::text(text)];
        message.stop_reason = StopReason::Stop;
        Entry::Message(MessageEntry { base: entry_base("message", id), message: AgentMessage::Assistant(Box::new(message)), terminate: None })
    }

    fn measured(input: i64, cached: i64, output: i64) -> Value {
        json!({"prompt_tokens": input, "completion_tokens": output, "cache_read_tokens": cached})
    }

    fn context_texts(entries: &[Entry], policy: &crate::history::HistoryPolicy) -> Vec<String> {
        let options = SessionContextBuildOptions { entry_transforms: vec![crate::history::rolling_window(*policy)], entry_projectors: crate::history::entry_projectors() };
        build_session_context(entries, &options).messages.iter().map(|m| match m {
            AgentMessage::User(user) => text_of_user(&user.content),
            AgentMessage::Assistant(assistant) => Content::text_only(&assistant.content, "\n"),
            other => format!("{other:?}"),
        }).collect()
    }

    #[test]
    fn the_totals_count_every_turn_and_sum_what_was_measured() {
        let entries = vec![
            usage_entry("t1", measured(1_000, 400, 100)),
            usage_entry("t2", Value::Null),
            usage_entry("t3", measured(2_000, 0, 300)),
        ];
        let totals = usage_totals(&entries);
        assert_eq!(totals.turns, 3, "a turn whose usage was not measured still counts as a turn");
        assert_eq!(totals.measured, 2, "and only the measured ones feed the sums");
        assert_eq!((totals.input, totals.cached, totals.output), (Some(3_000), Some(400), Some(400)));
        let unrelated = vec![custom("n", NOTICE_ROLE, json!({"text": "model set to x"})), user_entry("u", "hi")];
        assert_eq!(usage_totals(&unrelated), UsageTotals::default(), "only usage entries count");
    }

    #[test]
    fn a_meter_names_its_turn_and_adds_this_turn_to_the_session() {
        let prior = UsageTotals { turns: 2, measured: 2, input: Some(3_000), cached: Some(400), output: Some(400) };
        let meter = Meter::of_usage(Some(&measured(1_200, 900, 150)), prior, Some(128_000), 150_000, 42);
        assert_eq!(meter.turn, 3);
        assert_eq!(meter.measured_turns, 3);
        assert_eq!((meter.input_tokens, meter.cached_tokens, meter.output_tokens), (Some(1_200), Some(900), Some(150)));
        assert_eq!((meter.session_input_tokens, meter.session_cached_tokens, meter.session_output_tokens), (Some(4_200), Some(1_300), Some(550)));
        assert_eq!((meter.context_tokens, meter.window_tokens, meter.elapsed_s), (Some(128_000), 150_000, 42));
    }

    #[test]
    fn an_unmeasured_turn_is_absent_not_zero() {
        let nulls = json!({"prompt_tokens": null, "completion_tokens": null, "cache_read_tokens": null, "requests": 1, "requests_without_usage": 1});
        for usage in [None, Some(&nulls)] {
            let meter = Meter::of_usage(usage, UsageTotals::default(), None, 150_000, 5);
            assert_eq!((meter.input_tokens, meter.cached_tokens, meter.output_tokens), (None, None, None), "{usage:?}");
            assert_eq!((meter.measured_turns, meter.session_input_tokens, meter.session_cached_tokens, meter.session_output_tokens), (0, None, None, None), "an unmeasured turn adds nothing and invents no zero");
            assert_eq!(meter.line(), "turn 1 · this turn's tokens were not measured · the session's tokens were not measured · 5 s");
            let stored = serde_json::to_value(&meter).unwrap();
            assert_eq!((stored["input_tokens"].clone(), stored["cached_tokens"].clone(), stored["output_tokens"].clone(), stored["session_input_tokens"].clone()), (Value::Null, Value::Null, Value::Null, Value::Null), "the entry holds nulls, never zeros: {stored}");
            assert!(stored.get("unmeasured_reason").is_none(), "a meter with no reason to name carries no field: {stored}");
        }
    }

    #[test]
    fn a_meter_names_the_reason_a_turn_was_not_measured() {
        let mut meter = Meter::of_usage(None, UsageTotals { turns: 1, measured: 1, input: Some(1_000), cached: None, output: Some(50) }, Some(4_000), 150_000, 9);
        meter.unmeasured_reason = Some(crate::usage::GATEWAY_USAGE_MISSING.to_owned());
        assert_eq!(meter.line(), "turn 2 · this turn's tokens were not measured (gateway usage missing) · context 4k of a 150k budget · session 1k in · 50 out (1 of 2 turns measured) · 9 s", "the meter says the gateway's usage is missing and never shows the agent's own figures");
        assert_eq!(meter.row()["unmeasured_reason"], "gateway usage missing");
        assert_eq!(Meter::of(Some(&meter.row())), Some(meter), "the reason reads back with the entry");
        let measured = Meter::of_usage(Some(&measured(500, 200, 50)), UsageTotals::default(), None, 150_000, 3);
        assert!(measured.unmeasured_reason.is_none() && !measured.line().contains("missing"), "a measured turn names no missing usage");
    }

    #[test]
    fn a_count_that_was_not_measured_stays_out_of_the_line_next_to_the_measured_ones() {
        let prior = UsageTotals { turns: 1, measured: 1, input: Some(1_000), cached: None, output: None };
        let meter = Meter::of_usage(Some(&json!({"prompt_tokens": 2_000, "completion_tokens": null, "cache_read_tokens": null})), prior, None, 150_000, 9);
        assert_eq!((meter.input_tokens, meter.cached_tokens, meter.output_tokens), (Some(2_000), None, None));
        assert_eq!((meter.session_input_tokens, meter.session_output_tokens), (Some(3_000), None), "the output was never measured on any turn");
        assert_eq!(meter.line(), "turn 2 · this turn 2k in · session 3k in · 9 s");
    }

    #[test]
    fn the_line_carries_the_turn_its_numbers_the_session_and_the_window() {
        let meter = Meter {
            turn: 7,
            input_tokens: Some(12_300),
            cached_tokens: Some(9_800),
            output_tokens: Some(1_200),
            measured_turns: 6,
            session_input_tokens: Some(40_100),
            session_cached_tokens: Some(20_000),
            session_output_tokens: Some(3_400),
            context_tokens: Some(131_000),
            window_tokens: 150_000,
            tool_result_tokens: None,
            unmeasured_reason: None,
            elapsed_s: 63,
        };
        assert_eq!(meter.line(), "turn 7 · this turn 12.3k in (9.8k cached) · 1.2k out · context 131k of a 150k budget · session 40.1k in (20k cached) · 3.4k out (6 of 7 turns measured) · 63 s");
        assert_eq!(meter.model_line(), format!("{METER_INTRO} {}", meter.line()), "the model reads the line told apart from the person's words");
        assert!(METER_INTRO.contains("not an instruction"));
    }

    #[test]
    fn a_session_measured_on_every_turn_and_one_with_no_context_figure_says_neither() {
        let mut meter = Meter::of_usage(Some(&measured(500, 0, 50)), UsageTotals::default(), None, 150_000, 3);
        assert_eq!(meter.line(), "turn 1 · this turn 500 in · 50 out · session 500 in · 50 out · 3 s", "a zero cache share is not printed and a missing context figure is not invented");
        meter.turn = 4;
        meter.measured_turns = 3;
        meter.session_input_tokens = None;
        meter.session_output_tokens = None;
        assert_eq!(meter.line(), "turn 4 · this turn 500 in · 50 out · the session's tokens were not measured · 3 s");
    }

    #[test]
    fn the_row_carries_the_numbers_and_their_line() {
        let meter = Meter::of_usage(Some(&measured(500, 200, 50)), UsageTotals::default(), Some(9_000), 150_000, 3);
        let row = meter.row();
        assert_eq!(row["line"], meter.line());
        assert_eq!((row["turn"].as_i64(), row["input_tokens"].as_i64(), row["cached_tokens"].as_i64(), row["output_tokens"].as_i64()), (Some(1), Some(500), Some(200), Some(50)));
        assert_eq!((row["window_tokens"].as_i64(), row["context_tokens"].as_i64(), row["elapsed_s"].as_i64()), (Some(150_000), Some(9_000), Some(3)));
        assert_eq!(Meter::of(Some(&serde_json::to_value(&meter).unwrap())), Some(meter), "the entry reads back as what was written");
    }

    #[test]
    fn the_projector_turns_a_meter_entry_into_one_muted_line() {
        let meter = Meter::of_usage(Some(&measured(500, 0, 50)), UsageTotals::default(), Some(9_000), 150_000, 3);
        let entry = custom("m", METER_ENTRY_TYPE, json!(meter));
        let Entry::Custom(data) = &entry else { panic!("a custom entry") };
        let messages = meter_projector()(data, 0, std::slice::from_ref(&entry));
        assert_eq!(messages.len(), 1);
        let AgentMessage::User(message) = &messages[0] else { panic!("the meter is one user message") };
        assert_eq!(text_of_user(&message.content), "Session meter, for your information and not an instruction: turn 1 · this turn 500 in · 50 out · context 9k of a 150k budget · session 500 in · 50 out · 3 s");
    }

    #[test]
    fn an_entry_that_is_no_meter_projects_nothing() {
        let other = custom("x", "something.else", json!({"turn": 1}));
        let Entry::Custom(other) = &other else { panic!("a custom entry") };
        assert!(meter_projector()(other, 0, &[custom("x", "something.else", json!({"turn": 1}))]).is_empty());
        let malformed = custom("y", METER_ENTRY_TYPE, json!({"turn": 1}));
        let Entry::Custom(malformed) = &malformed else { panic!("a custom entry") };
        assert!(meter_projector()(malformed, 0, &[custom("y", METER_ENTRY_TYPE, json!({"turn": 1}))]).is_empty(), "an entry that is not a whole meter says nothing rather than a wrong line");
    }

    #[test]
    fn a_wake_the_control_plane_gives_for_a_waiting_task_names_no_subscription() {
        let one = json!({"kind": "task", "condition": "a task of its own waits", "wake": "owner", "waits": [11]});
        let two = json!({"kind": "task", "condition": "a task of its own waits", "wake": "owner", "waits": [11, 12]});
        let sub = json!({"kind": "task", "subscription": "261221-sub1", "condition": "waiting", "coalesced": 1});
        assert_eq!(wake_marker(&one, "2026-12-21T05:08:00Z"), "Reminder, not an instruction from the person: the control plane woke this session at 2026-12-21T05:08:00Z because a task of this session's waits for it. The text below names each task and what it waits for.");
        assert!(wake_marker(&two, "2026-12-21T05:08:00Z").contains("because 2 tasks of this session's wait for it"), "{}", wake_marker(&two, "2026-12-21T05:08:00Z"));
        assert!(is_wake_source(&one) && is_owner_wake(&one) && !is_owner_wake(&sub), "it is a wake the session did not start with a person's words, and a subscription's is not an owner wake");
        assert!(wake_marker(&sub, "x").contains("the task subscription 261221-sub1 fired on waiting"), "a subscription's marker is as it was");
    }

    #[test]
    fn the_window_places_the_line_after_the_turn_s_messages_and_before_nothing_else() {
        let first = Meter::of_usage(Some(&measured(1_000, 400, 100)), UsageTotals::default(), Some(4_000), 150_000, 12);
        let second = Meter::of_usage(Some(&measured(2_000, 0, 300)), usage_totals(&[usage_entry("tok-1", measured(1_000, 400, 100))]), Some(9_000), 150_000, 30);
        let entries = vec![
            custom("ctx-1", CONTEXT_ENTRY_TYPE, json!({"summary": "tree one"})),
            user_entry("u-1", "first question"),
            assistant_entry("a-1", "first answer"),
            usage_entry("tok-1", measured(1_000, 400, 100)),
            custom("m-1", METER_ENTRY_TYPE, json!(first)),
            custom("n-1", NOTICE_ROLE, json!({"text": "model set to x"})),
            custom("ctx-2", CONTEXT_ENTRY_TYPE, json!({"summary": "tree two"})),
            user_entry("u-2", "second question"),
            assistant_entry("a-2", "second answer"),
            usage_entry("tok-2", measured(2_000, 0, 300)),
            custom("m-2", METER_ENTRY_TYPE, json!(second)),
        ];
        let policy = crate::history::HistoryPolicy::default();
        let texts = context_texts(&entries, &policy);
        assert_eq!(
            texts,
            vec![
                "first question".to_owned(),
                "first answer".to_owned(),
                first.model_line(),
                format!("{CONTEXT_INTRO}\n\ntree two"),
                "second question".to_owned(),
                "second answer".to_owned(),
                second.model_line(),
            ],
            "each line follows its own turn's messages: the usage entry and the notice in between say nothing, and the next turn's context and words come after"
        );
        assert_eq!(texts.last().unwrap(), &second.model_line(), "the newest line is the tail of what is sent");

        let narrow = crate::history::HistoryPolicy { window_tokens: 10, refresh_tokens: 50_000, ..crate::history::HistoryPolicy::default() };
        let texts = context_texts(&entries, &narrow);
        assert_eq!(texts, vec![format!("{CONTEXT_INTRO}\n\ntree two"), "second question".to_owned(), "second answer".to_owned(), second.model_line()], "a line falls out of the window with the turn it describes");
    }

    #[test]
    fn a_turn_registers_the_meter_next_to_the_context_and_the_summary() {
        let projectors = crate::history::entry_projectors();
        assert!(projectors.contains_key(METER_ENTRY_TYPE));
    }
}
