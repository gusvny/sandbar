//! One session turn, run in process: the running-turn registry, the streams the API relays,
//! and the harness loop that a person's message, a steer and a stop go through.
//!
//! Every turn creates an `AgentHarness` over the session's transcript, so the harness resumes
//! the branch path and writes each message, tool call, model and usage. Commands run locally
//! through `sandbox-exec` with a Seatbelt profile made for the session's permission; a session
//! under `full-access` runs them without any sandbox, in the host's own environment. The gateway
//! issues one token per turn; its per-token usage is the authority for that turn's input,
//! output and cached tokens, and a null measurement falls back to the harness's own sum.
//! A turn releases its writer on the way out (done, stopped and error alike), so the next turn
//! can open the same file. One turn at a time per session: a message while one runs is a
//! steer, queued into the running agent loop and delivered at its next step boundary.
//! A command that outlives its call is a job ([`crate::jobs`]): the call returns at once, the
//! turn stays open while the job runs (the model is never held), and the job's exit reaches
//! the loop through the steering queue; when the model stops with a job outstanding the
//! runner waits for the next exit and continues the loop with it.
//!
//! The registry is per serve process and shared by the API and the worker: `land-only` asks
//! it whether a session turn is running against a repository it is about to commit. It moved
//! here with the runner; `control::sessions` re-exports it under its old name.
#![allow(unreachable_pub)]
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use rpi_agent::events::BroadcastEmitter;
use rpi_agent::{AgentEvent, AgentToolResult, TextContentOrImage};
use rpi_ai::types::{
    Api, AssistantMessage, Content, ImageContent, StopReason, UserContent,
    UserMessage,
};
use rpi_harness::agent_harness::{AgentHarness, AgentLane, HarnessRunOutcome};
use rpi_harness::result::HarnessResult;
use rpi_harness::session::session::Session as HarnessSession;
use rpi_harness::types::{AgentHarnessOptions, HarnessTool};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::history::{self, HistoryPolicy};
use crate::jobs::{After, Jobs, RunHandle, await_run, close_jobs, continue_run, deliver_exits, job_of, settle_after_run};
use crate::model::{FAKE_MODEL, fake_model_url, gateway_model, gateway_provider, thinking_level};
use crate::sandbox::{prepare_session_sandbox_with_cache, session_control_dir, session_state_dir};
use crate::services::{Gateway, SessionInfo, SessionStore};
use crate::tools::session_tools;
use crate::transcript::{
    CONTEXT_ENTRY_TYPE, CONTEXT_INTRO, ContextUsage, METER_ENTRY_TYPE, STEER_ENTRY_TYPE, USAGE_ENTRY_TYPE, WAKE_ENTRY_TYPE, Meter, SessionMessageRow,
    assistant_calls, is_wake_source, wake_marker,
    ensure_session_transcript, gateway_usage_measured, usage_totals,
    new_turn_id, now_ms, open_transcript_writer, prepare_transcript_writer, read_pending_steers, remove_transcript_lock,
    text_of_user,
};
use crate::usage::{Figures, GATEWAY_USAGE_MISSING, agent_usage_since, disagreement_line, turn_record};
use crate::waits::{WaitFigures, Waits};

/// The prompt for one turn: the context block first, then the person's message, which stays
/// the instruction. The message stored in `session_message` is the person's text alone.
pub fn turn_prompt(context: &str, user_text: &str) -> String {
    format!("{CONTEXT_INTRO}\n\n{context}\n\n{user_text}")
}


/// A session token's lifetime: the session's, bounded (a session left open for good must not
/// keep a live credential forever; ending the session revokes it at once).
pub const SESSION_TTL_S: u64 = 12 * 3600;

/// How the gateway sees a session token.
pub fn gateway_task_id(session_id: &str) -> String {
    format!("session:{session_id}")
}

/// The input of one in-process session turn.
#[derive(Debug, Clone)]
pub struct SessionTurnInput {
    pub session: String,
    pub role: String,
    pub model: String,
    /// The `session_message` row of the person's current message; it carries the context
    /// intro and the images for this turn.
    pub user_message_id: i64,
    pub text: String,
    pub source: Option<Value>,
    pub context: String,
    /// Attachment ids the person sent with this message.
    pub attachments: Vec<String>,
    pub workspace: PathBuf,
    pub role_prompt: Option<String>,
    /// The session rules, already filled in for this workspace.
    pub preamble: String,
    /// The permission this turn runs under, the session's own: read-only, workspace-write or
    /// full-access (no sandbox).
    pub permission: String,
    pub readonly_git: Vec<PathBuf>,
    /// Whether the session's model accepts images (from the gateway's model catalogue).
    pub vision: bool,
    /// The session's thinking level (`medium` by default).
    pub thinking: String,
    /// How long a bash command may run before the job it became is killed: the session's job
    /// timeout (10 minutes in production; a test may pass a smaller value).
    pub bash_timeout_s: u64,
    /// How long a bash call waits for its command before the command becomes a job (10 s in
    /// production; a test may pass a smaller value).
    pub job_wait_s: u64,
    /// How long the turn may go with no completed model call and no returned tool call before
    /// it is stalled (600 s in production; a test may pass a smaller value).
    pub stall_s: u64,
    pub history: crate::history::HistoryPolicy,
}

impl Default for SessionTurnInput {
    fn default() -> Self {
        Self {
            session: String::new(),
            role: String::new(),
            model: String::new(),
            user_message_id: 0,
            text: String::new(),
            source: None,
            context: String::new(),
            attachments: Vec::new(),
            workspace: PathBuf::new(),
            role_prompt: None,
            preamble: String::new(),
            permission: "workspace-write".into(),
            readonly_git: Vec::new(),
            vision: false,
            thinking: crate::model::DEFAULT_THINKING.to_owned(),
            bash_timeout_s: crate::types::DEFAULT_SESSION_BASH_TIMEOUT_S,
            job_wait_s: crate::jobs::INLINE_WAIT_S,
            stall_s: crate::types::DEFAULT_SESSION_STALL_S,
            history: crate::history::HistoryPolicy::default(),
        }
    }
}

/// What the turn ends with.
#[derive(Debug, Clone, Default)]
pub struct TurnOutcome {
    /// done | stopped | error
    pub status: String,
    /// The assistant's final text (empty when stopped before any text).
    pub text: String,
    pub agent_session: Option<String>,
    pub turns: i64,
    /// Why, when `error`.
    pub error: Option<String>,
    /// The gateway's usage object for this turn's token (filled by `run_turn`).
    pub usage: Option<Value>,
    /// The gateway token id of this turn (the usage is that token's).
    pub token_id: Option<String>,
    /// The history budget and how many older messages were dropped to fit it.
    pub history_cap: Option<i64>,
    pub history_dropped: Option<i64>,
    pub waits: WaitFigures,
    pub meter: Option<Meter>,
    pub processes_stopped: Option<Value>,
    pub selection: Option<crate::budget::Selection>,
}

/// The conversation assembled for one turn.
#[derive(Debug, Clone, Default)]
pub struct HistorySelection {
    pub messages: Vec<SessionMessageRow>,
    pub cap_tokens: usize,
    pub kept_tokens: usize,
    pub dropped: usize,
}

/// A rough token count for a stored message: four characters per token, at least one.
pub fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4).max(1)
}

/// Pick the conversation to hand to rpi: the newest messages first, then older ones until
/// the budget is reached. The newest message is always kept (it carries the person's current
/// instruction); a message that cannot fit stops the scan and every older message is
/// counted as dropped.
pub fn assemble_history(all: &[SessionMessageRow], cap_tokens: usize) -> HistorySelection {
    let chat: Vec<&SessionMessageRow> = all.iter().filter(|m| m.role == "user" || m.role == "assistant").collect();
    if chat.is_empty() {
        return HistorySelection { cap_tokens, ..Default::default() };
    }
    let mut kept: Vec<SessionMessageRow> = Vec::new();
    let mut total = 0usize;
    for (i, m) in chat.iter().enumerate().rev() {
        let tokens = estimate_tokens(&m.text);
        let newest = i + 1 == chat.len();
        if !newest && total + tokens > cap_tokens {
            break;
        }
        total += tokens;
        kept.push((*m).clone());
    }
    kept.reverse();
    let dropped = chat.len() - kept.len();
    HistorySelection { messages: kept, cap_tokens, kept_tokens: total, dropped }
}

/// The default conversation budget for a session turn.
pub const HISTORY_TOKEN_BUDGET: usize = 64_000;

pub fn fixed_part_tokens(system_prompt: &str, tools: &[Arc<dyn rpi_agent::AgentTool>]) -> usize {
    tools.iter().map(|tool| {
        let schema = tool.schema();
        history::estimate_tokens(&schema.name) + history::estimate_tokens(&schema.description) + history::estimate_tokens(&schema.parameters.0.to_string())
    }).fold(history::estimate_tokens(system_prompt), usize::saturating_add)
}

/// One turn in flight, for `stop`: the abort switch and the harness writing the transcript.
#[derive(Clone)]
pub struct Running {
    pub stop: Arc<std::sync::atomic::AtomicBool>,
    /// The project whose checkouts the turn works in (for `land-only`'s refusal).
    pub project: String,
    harness: Arc<StdMutex<Option<AgentHarness>>>,
    writer: Arc<StdMutex<Option<HarnessSession>>>,
    /// Queue entry ids and text this turn steered, until the loop delivers them. The
    /// delivery event carries the id, so the stream can say `steered` for a steered message
    /// only; whatever is left when the turn ends is stored as `queued` for the next turn.
    steered: Arc<StdMutex<BTreeMap<String, String>>>,
    /// The turn's jobs, set by the runner once it opened the job table: a stop ends them too.
    jobs: Arc<StdMutex<Option<Arc<Jobs>>>>,
    /// The turn released its transcript: a steer that arrives now must be an ordinary
    /// message, not a queue entry for a run that never comes.
    pub finished: Arc<std::sync::atomic::AtomicBool>,
}

impl Running {
    fn set_harness(&self, harness: &AgentHarness) {
        *self.harness.lock().unwrap() = Some(harness.clone());
    }

    pub fn writer(&self) -> Option<HarnessSession> {
        self.writer.lock().unwrap().clone()
    }

    pub fn set_writer(&self, writer: &HarnessSession) {
        *self.writer.lock().unwrap() = Some(writer.clone());
    }

    fn clear_writer(&self) {
        *self.writer.lock().unwrap() = None;
    }

    fn set_jobs(&self, jobs: &Arc<Jobs>) {
        *self.jobs.lock().unwrap() = Some(jobs.clone());
    }

    /// The turn's jobs, once the runner opened the table.
    pub fn jobs_open(&self) -> Option<Arc<Jobs>> {
        self.jobs.lock().unwrap().clone()
    }

    /// Stop the turn: abort its agent and stop every job it started, with `reason` on each
    /// job's row (who stopped it).
    pub fn abort_reason(&self, reason: &str) {
        if let Some(h) = self.harness.lock().unwrap().as_ref() {
            let _ = h.stop_preserving_queue();
        }
        if let Some(jobs) = self.jobs.lock().unwrap().clone() {
            jobs.stop_all(reason);
        }
    }

    /// The turn was stopped by a person.
    pub fn abort(&self) {
        self.abort_reason("stopped by a person");
    }

    /// The harness once the turn created it. A message may arrive between the claim and
    /// `AgentHarness::create`: the turn is `running` from the claim on, so such a message
    /// waits for the agent instead of being refused (the wait covers the gateway's token,
    /// the sandbox and the transcript). `Ok(None)` says the turn ended before it had an
    /// agent, so there is nothing to steer; `Err` says a turn that still runs brought no
    /// agent up within a minute, which is wrong and worth a retry.
    async fn wait_harness(&self) -> Result<Option<AgentHarness>, String> {
        for _ in 0..3000 {
            if let Some(h) = self.harness.lock().unwrap().clone() {
                return Ok(Some(h));
            }
            if self.finished.load(std::sync::atomic::Ordering::SeqCst) {
                return Ok(None);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Err("the turn has not started its agent yet; try again in a moment".into())
    }

    /// Steer a message into the running turn. The harness queues it and the agent loop
    /// drains the queue at its next step boundary (after the current tool call returns),
    /// before the next model call; the turn does not end. `Ok(Some(entry_id))` is a
    /// delivered steer, `Ok(None)` means the run ended first (the caller sends it as an
    /// ordinary message), `Err` means no agent came up for a turn that still runs.
    pub async fn steer(&self, text: String, images: Vec<ImageContent>) -> Result<Option<String>, String> {
        if self.finished.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(None);
        }
        let Some(harness) = self.wait_harness().await? else {
            // The turn ended before its agent existed: the caller sends the message as an
            // ordinary turn.
            return Ok(None);
        };
        let mut blocks = vec![Content::text(text.clone())];
        blocks.extend(images.into_iter().map(Content::Image));
        let message = rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Blocks(blocks), now_ms()));
        let queued = harness.steer(message).await.map_err(|e| format!("steer: {e}"))?;
        // The queue is drained only while the run is active. A steer that lands after the
        // last step would stay queued for a run that never comes: take it back and let the
        // caller send it as an ordinary message instead. The exception is a turn that goes
        // on: a job still running keeps it open until the job's exit (the runner waits and
        // continues the loop with whatever the queue then holds), an exit not yet delivered
        // starts a continuation, and so does anything already queued. Such a steer stays in
        // the queue and wakes the runner, which starts the continuation that delivers it.
        if harness.active_operation_snapshot().is_none() {
            let jobs = self.jobs.lock().unwrap().clone();
            let goes_on = jobs.as_ref().is_some_and(|j| j.has_running() || j.has_pending()) || crate::jobs::queued_any(&harness).await;
            if !goes_on {
                let taken_back = harness.cancel_queued(&queued.entry_id).await.ok()
                    .is_some_and(|r| r.outcome == rpi_harness::agent_harness::CancelQueuedOutcome::Cancelled);
                if taken_back {
                    return Ok(None);
                }
            } else if let Some(jobs) = jobs {
                jobs.wake();
            }
        }
        // Show the person's message in the transcript at the point it was steered, marked
        // `steered`. The harness writes the delivered user message under the same entry id
        // when the loop drains it; the reader hides that duplicate so the row appears once.
        let _ = harness.append_custom_entry(STEER_ENTRY_TYPE, Some(json!({"entry_id": queued.entry_id, "text": text}))).await;
        self.steered.lock().unwrap().insert(queued.entry_id.clone(), text);
        Ok(Some(queued.entry_id))
    }

    /// Record this turn's gateway token id in the transcript. The session row keeps only the
    /// latest id, so without this an ended session would revoke just one of its turns.
    async fn append_usage(&self, mut record: Value, waits: &WaitFigures) {
        let harness = self.harness.lock().unwrap().clone();
        if let Some(fields) = waits.fields() {
            for (key, value) in fields.as_object().into_iter().flatten() {
                record[key] = value.clone();
            }
        }
        if let Some(h) = harness {
            let _ = h.append_custom_entry(USAGE_ENTRY_TYPE, Some(record)).await;
        }
    }

    async fn append_meter(&self, meter: &Meter) -> bool {
        let harness = self.harness.lock().unwrap().clone();
        let Some(h) = harness else { return false };
        h.append_custom_entry(METER_ENTRY_TYPE, Some(json!(meter))).await.is_ok()
    }

    /// Release everything this turn held on the transcript. rpi-harness keeps its writer
    /// lease on the storage binding even after the run ends, so the host retires that binding
    /// explicitly and removes the lock file. This runs before the turn reports its result,
    /// making the next turn's `AgentHarness::create` over the same file possible.
    async fn release_transcript(&self, path: &Path) {
        self.finished.store(true, std::sync::atomic::Ordering::SeqCst);
        self.clear_writer();
        let harness = self.harness.lock().unwrap().take();
        if let Some(h) = harness {
            h.drain_session().await;
            h.session().storage().release_writer_lease();
            let _ = h.close().await;
            drop(h);
        }
        remove_transcript_lock(path);
    }
}

pub const TURN_END_WAIT: Duration = Duration::from_secs(60);

/// Every turn in flight, by session id. The lock is the "one turn per session" arbiter:
/// `messages` claims before starting the agent and the runner releases when the stream ends.
/// One per serve process (the API and the worker share it): `land-only` asks it whether a
/// session turn is running against a repository it is about to commit.
#[derive(Default, Clone)]
pub struct RunningTurns {
    pub inner: Arc<Mutex<BTreeMap<String, Running>>>,
    freed: Arc<tokio::sync::Notify>,
}

/// The process-wide arbiter.
pub fn running() -> &'static RunningTurns {
    static R: std::sync::OnceLock<RunningTurns> = std::sync::OnceLock::new();
    R.get_or_init(RunningTurns::default)
}

impl RunningTurns {
    /// Claim the session for a turn; `Err(())` when a turn already runs.
    pub async fn claim(&self, id: &str, project: &str) -> Result<Running, ()> {
        let mut m = self.inner.lock().await;
        if m.contains_key(id) {
            return Err(());
        }
        let r = Running {
            stop: Arc::new(false.into()),
            project: project.to_owned(),
            harness: Arc::new(StdMutex::new(None)),
            writer: Arc::new(StdMutex::new(None)),
            steered: Arc::new(StdMutex::new(BTreeMap::new())),
            jobs: Arc::new(StdMutex::new(None)),
            finished: Arc::new(false.into()),
        };
        m.insert(id.to_owned(), r.clone());
        Ok(r)
    }

    pub async fn release(&self, id: &str) {
        self.inner.lock().await.remove(id);
        self.freed.notify_waiters();
    }

    pub async fn claim_when_free(&self, id: &str, project: &str) -> Running {
        loop {
            let freed = self.freed.notified();
            tokio::pin!(freed);
            freed.as_mut().enable();
            if let Ok(r) = self.claim(id, project).await {
                return r;
            }
            freed.await;
        }
    }

    pub async fn claim_after(&self, id: &str, project: &str, timeout: Duration) -> Option<Running> {
        match tokio::time::timeout(timeout, self.claim_when_free(id, project)).await {
            Ok(r) => Some(r),
            Err(_) => self.claim(id, project).await.ok(),
        }
    }

    pub async fn run_under_claim<F: std::future::Future>(&self, id: &str, project: &str, won: Option<Running>, body: impl FnOnce(Running) -> F) -> F::Output {
        let running = match won {
            Some(running) => running,
            None => self.claim_when_free(id, project).await,
        };
        let out = body(running).await;
        self.release(id).await;
        out
    }

    pub async fn get(&self, id: &str) -> Option<Running> {
        self.inner.lock().await.get(id).cloned()
    }

    /// Sessions of this project with a turn in flight.
    pub async fn busy_of(&self, project: &str) -> Vec<String> {
        self.inner.lock().await.iter().filter(|(_, r)| r.project == project).map(|(id, _)| id.clone()).collect()
    }

    pub async fn ids(&self) -> Vec<String> {
        self.inner.lock().await.keys().cloned().collect()
    }

    pub async fn wait_empty(&self, timeout: Duration) {
        let deadline = tokio::time::Instant::now() + timeout;
        while !self.inner.lock().await.is_empty() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }
}

/// The events of one turn as the SSE stream emits them.
#[derive(Debug, Clone)]
pub enum StreamEvent {
    Text(String),
    /// A thinking delta: the step is reasoning before it answers.
    Thinking(String),
    Tool { phase: String, name: String, summary: String, description: Option<String>, arguments: Option<Value> },
    Session(String),
    /// A steered message reached the agent loop: the person's words, now delivered before
    /// the next model call. The UI clears its "Steering…" line here.
    Steered(String),
    /// The turn ended before a steered message could be delivered: it is now an ordinary
    /// queued message for the next turn. The UI clears its "Steering…" line and shows the
    /// person's words here.
    Queued(String),
    /// A job for the chat's job row: `start` when a command became a job (the summary is the
    /// command, `started_ms` when it began), `end` when its exit arrived (the summary is the
    /// exit sentence the loop is given).
    Job { id: u64, phase: String, summary: String, started_ms: i64 },
    Context(ContextUsage),
    Attachment { id: String, name: String, media_type: String, size: i64, note: Option<String>, path: String },
    Done(Value),
}

impl StreamEvent {
    /// The SSE frame: `event: <name>` and `data:` a JSON string (text) or object.
    pub fn frame(&self) -> String {
        match self {
            StreamEvent::Text(t) => frame("text", json!(t)),
            StreamEvent::Thinking(t) => frame("thinking", json!(t)),
            StreamEvent::Tool { phase, name, summary, description, arguments } => {
                let mut data = json!({ "name": name, "phase": phase, "summary": summary });
                if let Some(description) = description {
                    data["description"] = json!(description);
                }
                if let Some(arguments) = arguments {
                    data["arguments"] = arguments.clone();
                }
                frame("tool", data)
            }
            StreamEvent::Session(id) => frame("session", json!({ "id": id })),
            StreamEvent::Steered(t) => frame("steered", json!({ "text": t })),
            StreamEvent::Queued(t) => frame("queued", json!({ "text": t })),
            StreamEvent::Job { id, phase, summary, started_ms } => frame("job", json!({ "id": id, "phase": phase, "summary": summary, "started_ms": started_ms })),
            StreamEvent::Context(context) => frame("context", context.view()),
            StreamEvent::Attachment { id, name, media_type, size, note, path } => frame("attachment", json!({ "id": id, "name": name, "media_type": media_type, "size": size, "note": note, "path": path })),
            StreamEvent::Done(v) => frame("done", v.clone()),
        }
    }
}

pub const SEND_TOOL: &str = "send";

pub fn attachments_of(result: &AgentToolResult) -> Vec<StreamEvent> {
    let shown = match result.details.get("shown").and_then(Value::as_array) {
        Some(list) if !list.is_empty() => list,
        _ => return Vec::new(),
    };
    shown
        .iter()
        .filter_map(|s| {
            Some(StreamEvent::Attachment {
                id: s.get("id")?.as_str()?.to_owned(),
                name: s.get("name").and_then(Value::as_str).unwrap_or("").to_owned(),
                media_type: s.get("media_type").and_then(Value::as_str).unwrap_or("").to_owned(),
                size: s.get("bytes").and_then(Value::as_i64).unwrap_or(0),
                note: s.get("note").and_then(Value::as_str).map(str::to_owned),
                path: s.get("path").and_then(Value::as_str).unwrap_or("").to_owned(),
            })
        })
        .collect()
}

fn frame(event: &str, data: Value) -> String {
    format!("event: {event}\ndata: {data}\n\n")
}

/// Translate one NDJSON line of the old adapter into a stream event (`None` for lines the
/// UI does not need, or that are not JSON). Kept for the stream shape and its tests; the
/// in-process runner emits `StreamEvent`s directly.
pub fn adapter_line_to_event(line: &str) -> Option<StreamEvent> {
    let v: Value = serde_json::from_str(line).ok()?;
    match v.get("type").and_then(Value::as_str)? {
        "text" => Some(StreamEvent::Text(v.get("delta").and_then(Value::as_str).unwrap_or("").to_owned())),
        "tool" => Some(StreamEvent::Tool { phase: v.get("phase").and_then(Value::as_str).unwrap_or("").to_owned(), name: v.get("name").and_then(Value::as_str).unwrap_or("").to_owned(), summary: v.get("summary").and_then(Value::as_str).unwrap_or("").to_owned(), description: v.get("description").and_then(Value::as_str).map(str::to_owned), arguments: v.get("arguments").filter(|a| !a.is_null()).cloned() }),
        "session" => Some(StreamEvent::Session(v.get("id").and_then(Value::as_str).unwrap_or("").to_owned())),
        "result" => Some(StreamEvent::Done(v.clone())),
        _ => None,
    }
}

/// The assistant text of a `result` line, or the error text when the adapter broke.
pub fn outcome_from_result(v: &Value) -> TurnOutcome {
    let status = v.get("status").and_then(Value::as_str).unwrap_or("error").to_owned();
    TurnOutcome {
        status: status.clone(),
        text: v.get("text").and_then(Value::as_str).unwrap_or("").to_owned(),
        agent_session: v.get("session").and_then(Value::as_str).map(str::to_owned),
        turns: v.get("turns").and_then(Value::as_i64).unwrap_or(0),
        error: v.get("error").and_then(Value::as_str).map(str::to_owned),
        ..Default::default()
    }
}

/// Turn the stored conversation into rpi messages. The message the person just sent carries
/// the per-turn working-tree context intro; every image the row names becomes an
/// `Content::Image` block. System notices (rename, model change) are not chat messages.
/// Kept for the old-row projection test; new turns let rpi-harness build the context.
#[allow(dead_code)]
pub fn history_messages<S: SessionStore>(store: &S, data_dir: &Path, input: &SessionTurnInput, selection: &HistorySelection) -> Vec<rpi_agent::AgentMessage> {
    let mut out = Vec::new();
    for row in &selection.messages {
        match row.role.as_str() {
            "user" => {
                let mut text = if row.id == input.user_message_id { turn_prompt(&input.context, &row.text) } else { row.text.clone() };
                if let Some(source) = row.source.as_ref().filter(|s| is_wake_source(s)) {
                    text = format!("{}\n\n{text}", wake_marker(source, &row.at));
                }
                let mut blocks = vec![Content::text(text)];
                if input.vision {
                    blocks.extend(store.image_blocks(data_dir, "chat", "", &input.session, row.attachments.as_deref().unwrap_or(&[])).into_iter().map(Content::Image));
                }
                out.push(rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Blocks(blocks), 0)));
            }
            "assistant" => {
                let mut m = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", row.model.clone().unwrap_or_else(|| input.model.clone()), 0);
                m.content = vec![Content::text(row.text.clone())];
                m.stop_reason = StopReason::Stop;
                out.push(rpi_agent::AgentMessage::Assistant(Box::new(m)));
            }
            _ => {}
        }
    }
    out
}

pub fn tool_summary(name: &str, args: &Value) -> String {
    if name == "context_edit" {
        let reason = args.get("reason").and_then(Value::as_str).unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
        return if reason.is_empty() { "what may be cut".to_owned() } else { reason.chars().take(160).collect() };
    }
    if let Some(o) = args.as_object() {
        for k in ["command", "path", "file_path", "pattern", "query", "url", "id", "title"] {
            if let Some(s) = o.get(k).and_then(Value::as_str) {
                return s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(160).collect();
            }
        }
    }
    let _ = name;
    String::new()
}

pub fn tool_description(name: &str, args: &Value) -> Option<String> {
    let key = match name {
        "context_edit" => "reason",
        "bash" => "description",
        _ => return None,
    };
    args.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
}

/// The text a tool result carries for the model, in order (images are not text).
fn tool_result_text(result: &AgentToolResult) -> String {
    let mut out = String::new();
    for block in &result.content {
        if let TextContentOrImage::Text(t) = block {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&t.text);
        }
    }
    out.trim_end().to_owned()
}

/// The exit code a structured tool result carries, when it has one (`exit_code` in the
/// bash tool's details, `exitCode` in the transport's own).
fn tool_exit_code(details: &Value) -> Option<i64> {
    details.get("exit_code").or_else(|| details.get("exitCode")).and_then(Value::as_i64)
}

/// Whether a line reads as the error a person looks for first in a failed result.
fn looks_like_error_line(line: &str) -> bool {
    let l = line.trim_start().to_ascii_lowercase();
    ["error", "traceback", "fatal:", "panic:", "exception", "command not found", "no such file", "permission denied", "killed", "timed out", "timeout", "exit"]
        .iter()
        .any(|prefix| l.starts_with(prefix))
}

pub fn tool_end_summary(result: &AgentToolResult, is_error: bool) -> String {
    let text: String = tool_result_text(result);
    if !is_error {
        return text;
    }
    if let Some(code) = tool_exit_code(&result.details) {
        return if text.is_empty() { format!("exit code: {code}") } else { format!("exit code: {code}\n{text}") };
    }
    let first = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    if first.is_empty() {
        return "error: the tool failed with no output".to_owned();
    }
    if looks_like_error_line(first) {
        text
    } else {
        format!("error: {text}")
    }
}

fn turn_error(message: impl Into<String>, history: Option<&HistorySelection>) -> TurnOutcome {
    turn_error_after(message, history, None)
}

fn turn_error_after(message: impl Into<String>, history: Option<&HistorySelection>, sweep: Option<&crate::sweep::TurnSweep>) -> TurnOutcome {
    TurnOutcome {
        status: "error".into(),
        error: Some(message.into()),
        history_cap: history.map(|h| h.cap_tokens as i64),
        history_dropped: history.map(|h| h.dropped as i64),
        processes_stopped: sweep.map(|sweep| sweep.stopped()),
        ..Default::default()
    }
}

/// Run one turn to its end in this process. Every SSE event is passed to `on_event` as it
/// happens. A gateway token is issued per turn; its usage is read from the gateway after the
/// turn, never from the agent's own numbers.
pub async fn run_turn<S: SessionStore, G: Gateway>(
    store: &S,
    gateway: &G,
    running: &RunningTurns,
    session: &SessionInfo,
    data_dir: &Path,
    input: &SessionTurnInput,
    extra_tools: Vec<Arc<dyn rpi_agent::AgentTool>>,
    mut on_event: impl FnMut(StreamEvent) + Send,
) -> TurnOutcome {
    let started = std::time::Instant::now();
    let id = session.id.clone();
    let Some(r) = running.get(&id).await else {
        return turn_error("the session is no longer marked running", None);
    };
    let path = match ensure_session_transcript(store, data_dir, session).await {
        Ok(p) => p,
        Err(e) => return turn_error(format!("transcript: {e:#}"), None),
    };
    let issued = match gateway.issue(&gateway_task_id(&id), &session.project, SESSION_TTL_S, session.bot.as_deref()).await {
        Ok(i) => i,
        Err(e) => return turn_error(format!("gateway token issue failed: {e:#}"), None),
    };
    if let Err(e) = store.set_session_token(&id, &issued.id) {
        return turn_error(format!("store: {e:#}"), None);
    }
    let turn = new_turn_id("chat", &id);
    let turn_started_ms = chrono::Utc::now().timestamp_millis();
    let prior = usage_totals(&crate::history::transcript_entries(&path).await.unwrap_or_default());
    let mut outcome = run_agent(store, gateway, &r, session, data_dir, &path, &turn, input, &issued.token, extra_tools, &mut on_event).await;
    // The hook answered this turn, not the gateway: the session row says so. The provider
    // request keeps the session's chosen model id so the conversation and the UI stay
    // readable; only the recorded model is the marker.
    if fake_model_url().is_some() {
        let _ = store.set_session_model(&id, FAKE_MODEL);
    }
    let answered = gateway.usage(&issued.id).await.ok();
    let measured = answered.as_ref().is_some_and(gateway_usage_measured);
    outcome.usage = answered.clone().filter(|_| measured);
    if let Some(usage) = outcome.usage.as_mut() {
        usage["token_id"] = json!(issued.id);
    }
    let mut record = turn_record(&issued.id, outcome.usage.clone(), answered.as_ref());
    outcome.token_id = Some(issued.id);
    if fake_model_url().is_none() {
        if let Some(agent) = agent_usage_since(&path, turn_started_ms).await {
            if let Some(rows) = answered.as_ref().map(Figures::of_gateway).filter(|rows| rows.known()) {
                if agent.disagrees_with(&rows) {
                    record["usage_disagreement"] = json!(disagreement_line(&agent, &rows));
                }
            }
        }
    }
    let selection = outcome.selection.clone();
    if let Some(selection) = &selection {
        record["context"] = selection.data();
    }
    r.append_usage(record, &outcome.waits).await;
    let entries = crate::history::transcript_entries(&path).await.ok();
    let after = entries.as_deref().map(|entries| crate::history::plan(entries, &input.history));
    let budget = crate::budget::SESSION_BUDGET_TOKENS as i64;
    let context_tokens = entries.as_deref().and_then(crate::request::latest_answered).filter(|(answered_turn, _)| answered_turn == &turn).map(|(_, answered)| answered.prompt as i64).or_else(|| selection.as_ref().map(|s| s.estimate as i64)).or_else(|| after.as_ref().map(|plan| plan.kept_tokens as i64));
    let mut meter = Meter::of_usage(
        outcome.usage.as_ref(),
        prior,
        context_tokens,
        budget,
        started.elapsed().as_secs() as i64,
    )
    .with_tool_results(after.as_ref().map(|plan| plan.tool_result_tokens as i64));
    meter.unmeasured_reason = (!measured).then(|| GATEWAY_USAGE_MISSING.to_owned());
    outcome.meter = r.append_meter(&meter).await.then_some(meter);
    // The transcript writer is the turn's, not the process's: release it before returning
    // the outcome so done, stopped and error turns all leave the file openable.
    r.release_transcript(&path).await;
    outcome
}

/// What one turn's event loop has gathered: the counters, the text and the job exits it
/// steered into the loop and the loop has not delivered yet.
struct Loop {
    turns: i64,
    last_text: String,
    streamed: String,
    /// Queue entry ids of job exits steered into the loop, until the loop delivers them.
    job_exits: crate::jobs::JobExits,
    prior_calls: i64,
    window_tokens: u64,
    summarised_tokens: u64,
}

impl Default for Loop {
    fn default() -> Self {
        Self { turns: 0, last_text: String::new(), streamed: String::new(), job_exits: BTreeMap::new(), prior_calls: 0, window_tokens: 0, summarised_tokens: 0 }
    }
}

impl Loop {
    fn context_after(&self, call: &AssistantMessage) -> Option<ContextUsage> {
        let mut context = ContextUsage::from_call(&call.usage, self.prior_calls + self.turns, self.window_tokens);
        if context.used_tokens <= 0 {
            return None;
        }
        context.summarised_tokens = self.summarised_tokens;
        context.used_tokens += self.summarised_tokens as i64;
        Some(context)
    }

    /// Fold one agent event; whether it was progress (a model call completed, a tool call
    /// returned, a job's exit reached the loop).
    fn on_event(&mut self, r: &Running, ev: AgentEvent, on_event: &mut impl FnMut(StreamEvent)) -> bool {
        let streamed = crate::types::streamed_output(&ev);
        match ev {
            AgentEvent::TurnStart => self.turns += 1,
            AgentEvent::MessageUpdate { assistant_message_event, .. } => {
                match *assistant_message_event {
                    rpi_ai::types::AssistantMessageEvent::TextDelta { delta, .. } => {
                        self.streamed.push_str(&delta);
                        on_event(StreamEvent::Text(delta));
                    }
                    rpi_ai::types::AssistantMessageEvent::ThinkingDelta { delta, .. } => {
                        on_event(StreamEvent::Thinking(delta));
                    }
                    _ => {}
                }
            }
            AgentEvent::MessageEnd { message, message_id, .. } => {
                if let rpi_agent::AgentMessage::Assistant(a) = &message {
                    let t = Content::text_only(&a.content, "\n");
                    if !t.trim().is_empty() {
                        self.last_text = t.trim().to_owned();
                    }
                    if let Some(context) = self.context_after(a) {
                        on_event(StreamEvent::Context(context));
                    }
                    return true;
                }
                if let rpi_agent::AgentMessage::User(u) = &message {
                    // The loop injected a job's exit: it reached the model's context.
                    if message_id.as_ref().is_some_and(|id| self.job_exits.remove(id).is_some()) {
                        return true;
                    }
                    // The loop injected a queued message: say so, with the person's words,
                    // so the status line stops saying "Steering…" at the moment the agent
                    // picks it up.
                    let delivered = message_id.as_ref().is_some_and(|id| r.steered.lock().unwrap().remove(id).is_some());
                    if delivered {
                        on_event(StreamEvent::Steered(text_of_user(&u.content)));
                    }
                }
            }
            AgentEvent::ToolExecutionStart { tool_name, args, .. } => {
                let summary = tool_summary(&tool_name, &args);
                let description = tool_description(&tool_name, &args);
                on_event(StreamEvent::Tool { phase: "start".into(), name: tool_name, summary, description, arguments: Some(args) });
            }
            AgentEvent::ToolExecutionEnd { tool_name, result, is_error, .. } => {
                let sent = if tool_name == SEND_TOOL { attachments_of(&result) } else { Vec::new() };
                on_event(StreamEvent::Tool { phase: "end".into(), name: tool_name, summary: tool_end_summary(&result, is_error), description: None, arguments: None });
                // A command became a job: the chat shows its row from the moment it started.
                if let Some((id, command, started_ms)) = job_of(&result) {
                    on_event(StreamEvent::Job { id, phase: "start".into(), summary: command, started_ms });
                }
                for event in sent {
                    on_event(event);
                }
                return true;
            }
            // `AgentEnd` closes one harness attempt; a transient provider failure is
            // retried inside the same prompt future. The loop ends when that future
            // returns (or the stream closes), never at a message or attempt boundary.
            _ => {}
        }
        streamed
    }
}

/// How often the runner looks at the stop flag while it waits for a job.
const STOP_TICK: Duration = Duration::from_millis(250);

/// What a due summary may spend on its own answer, in tokens (the reserve
/// `generate_summary_with_usage` gives the summary: 80% of it).
pub const SUMMARY_RESERVE_TOKENS: i64 = 20_000;

/// Write the summary a plan is due: one model call over the messages that fell out of the
/// window since the previous summary, folded into the previous one when there is one. The
/// provider is the turn's own (the gateway proxy, the turn's token), so the call is accounted
/// for like every other step of the turn.
async fn summarise(plan: &history::Plan, provider: Arc<dyn rpi_ai::Provider>, model: rpi_ai::Model, thinking: rpi_ai::ThinkingLevel, trace: &crate::request::CallTrace, system_prompt: Option<String>) -> anyhow::Result<history::Summary> {
    let _summary = trace.summarising();
    let ctx = crate::request::summary_context(system_prompt, &plan.to_summarise, plan.previous_summary.as_deref());
    let options = crate::request::summary_options(thinking, &model);
    let response = rpi_harness::compaction::complete_simple_with_retries(provider, model, ctx, options, None).await;
    if response.stop_reason == StopReason::Aborted {
        anyhow::bail!("summarization aborted: {}", response.error_message.as_deref().unwrap_or("aborted"));
    }
    if response.stop_reason == StopReason::Error {
        anyhow::bail!("summarization failed: {}", response.error_message.as_deref().unwrap_or("unknown error"));
    }
    let text = Content::text_only(&response.content, "\n");
    if text.trim().is_empty() {
        anyhow::bail!("summarization returned an empty summary");
    }
    validate_summary(&text)?;
    Ok(history::Summary { text, summarised_tokens: plan.covered_tokens, upto: plan.upto.clone() })
}

fn validate_summary(text: &str) -> anyhow::Result<()> {
    let content = text
        .lines()
        .map(str::trim)
        .filter(|line| {
            if line.is_empty() {
                return false;
            }
            let rest = line.trim_start_matches('#');
            let hashes = line.len() - rest.len();
            !(matches!(hashes, 1..=6) && (rest.is_empty() || rest.starts_with([' ', '\t'])))
        })
        .collect::<Vec<_>>()
        .join("\n");
    if content.is_empty() {
        anyhow::bail!("summarization returned only headings");
    }
    let lower = content.to_ascii_lowercase();
    if lower.lines().all(claims_absent_history) || claims_absent_history(&lower.split_whitespace().collect::<Vec<_>>().join(" ")) {
        anyhow::bail!("summary claims there was no history to summarize");
    }
    Ok(())
}

fn claims_absent_history(line: &str) -> bool {
    let mut statements = line.split(['.', '!', '?', ';']).map(str::trim).filter(|s| !s.is_empty()).peekable();
    statements.peek().is_some() && statements.all(is_missing_history_statement)
}

fn is_missing_history_statement(body: &str) -> bool {
    let body = body.trim_matches(|c: char| "-* ".contains(c));
    let body = body.strip_prefix("sorry,").unwrap_or(body).trim();
    let body = body.strip_prefix("there is ").or_else(|| body.strip_prefix("there are ")).unwrap_or(body);
    let body = body.strip_prefix("the ").unwrap_or(body);
    [
        "no conversation to summarize",
        "no conversation history to summarize",
        "no conversation provided",
        "no conversation was provided",
        "no conversation history provided",
        "no conversation history was provided",
        "no conversation available",
        "no conversation history available",
        "no messages available to summarize",
        "conversation is empty",
        "conversation history is empty",
        "provided conversation is empty",
        "conversation appears to be empty",
        "provided history appears to be empty",
        "nothing to summarize",
        "nothing to summarise",
        "i don't see any conversation",
        "i do not see any conversation",
        "i haven't received any conversation history to summarize",
        "please provide the conversation",
        "please provide the conversation history",
        "please provide the conversation to summarize",
        "please provide the conversation history to summarize",
        "nothing to summarize from the provided conversation",
    ]
    .contains(&body)
}

/// The history policy a session's stored numbers describe.
pub fn session_history_policy(window: Option<i64>, refresh: Option<i64>) -> HistoryPolicy {
    HistoryPolicy::of(window, refresh)
}

async fn run_agent<S: SessionStore, G: Gateway>(
    store: &S,
    gateway: &G,
    r: &Running,
    session: &SessionInfo,
    data_dir: &Path,
    path: &Path,
    turn: &str,
    input: &SessionTurnInput,
    token: &str,
    extra_tools: Vec<Arc<dyn rpi_agent::AgentTool>>,
    on_event: &mut impl FnMut(StreamEvent),
) -> TurnOutcome {
    // A read-only turn has no command tool to sandbox; a full-access session runs its
    // commands without sandbox-exec at all, in the host's own environment (261203). Every
    // other permission prepares the profile, refusing the turn when sandbox-exec cannot run.
    // A session uses the shared build cache as a client only: it reaches the daemon the
    // control plane owns, and starts nothing of its own.
    let session_cache_detected = crate::build_cache::client_only(data_dir);
    let session_cache = session_cache_detected.as_ref().and_then(crate::sandbox::CacheClient::of);
    let runtime = if matches!(input.permission.as_str(), "read-only" | "full-access") {
        None
    } else {
        match prepare_session_sandbox_with_cache(data_dir, &session.id, &input.permission, &input.workspace, &input.readonly_git, session_cache.as_ref()) {
            Ok(rt) => Some(rt),
            Err(e) => return turn_error(format!("{e:#}"), None),
        }
    };
    // The turn's jobs: the table under the session's control directory (not writable by its
    // commands), the output files under its state directory. Both survive turns and
    // restarts, so a session's job ids keep counting.
    let jobs = match Jobs::open(
        session_control_dir(data_dir, &session.id).join("jobs"),
        session_state_dir(data_dir, &session.id).join("jobs"),
        crate::jobs::JobSettings { wait_s: input.job_wait_s.max(1), timeout_s: input.bash_timeout_s.max(1) },
        turn,
    ) {
        Ok(j) => j,
        Err(e) => return turn_error(format!("{e:#}"), None),
    };
    r.set_jobs(&jobs);
    let _sweep = jobs.sweep().guard();
    let armed = jobs.sweep().clone();
    let mut tools = match session_tools(&input.permission, runtime.as_ref(), &input.workspace, input.bash_timeout_s.max(1) as f64, &jobs) {
        Ok(t) => t,
        Err(e) => return turn_error_after(format!("{e:#}"), None, Some(&armed)),
    };
    tools.extend(extra_tools);
    // A steer left by an earlier turn is delivered at the start of this one. It is read
    // before the harness opens the file, so the queue and the view agree.
    let pending_steers = match read_pending_steers(path).await {
        Ok(p) => p,
        Err(e) => return turn_error_after(format!("transcript: {e:#}"), None, Some(&armed)),
    };
    let proxy = gateway.proxy().to_owned();
    let fake_url = fake_model_url();
    let (proxy, bearer) = match &fake_url {
        Some(url) => (url.clone(), "fake".to_owned()),
        None => (proxy, token.to_owned()),
    };
    // The web tools need no sandbox, so every permission gets them, the read-only session
    // included. The session's vision flag is the catalogue's, read when the turn was built.
    tools.extend(crate::web::web_tools(crate::web::WebAccess::new(&proxy, &bearer, input.vision)));
    // The output-token limit, thinking format and effort map the model's provider declares,
    // read from the gateway's catalogue with this turn's token. The hook answers no
    // catalogue: a fake model keeps the defaults.
    let settings = match &fake_url {
        Some(_) => crate::services::ModelSettings::default(),
        None => gateway.model_settings(&input.model, token).await,
    };
    let model = gateway_model(&input.model, &proxy, input.vision, &settings);
    let trace = crate::request::CallTrace::open(input.history, turn);
    let http = match crate::http::client_with_timeout(Some(Duration::from_secs(600))) {
        Ok(h) => h,
        Err(e) => return turn_error_after(format!("http client: {e}"), None, Some(&armed)),
    };
    let provider = gateway_provider(model.clone(), &settings, &bearer, http, Some(trace.clone()));
    let system_prompt = match input.role_prompt.as_deref().filter(|p| !p.trim().is_empty()) {
        Some(role) => format!("{}\n\n{}", input.preamble.trim(), role.trim()),
        None => input.preamble.trim().to_owned(),
    };
    let context_edit = crate::tools::ContextEditState::new(input.history);
    context_edit.measure(history::estimate_tokens(&system_prompt), model.context_window as usize);
    tools.push(context_edit.tool());
    let fixed_tokens = fixed_part_tokens(&system_prompt, &tools);
    context_edit.set_trace(&trace);
    // A harness left open by a killed serve leaves its writer lock behind. Take that lock
    // over before opening the file, then record this turn as the live owner.
    prepare_transcript_writer(path, turn);
    // A fresh harness per turn. It resumes the same JSONL file (the branch path is the
    // conversation), and writes every message and tool call through rpi-harness.
    let storage = match open_transcript_writer(path, &input.workspace).await {
        Ok(s) => s,
        Err(e) => return turn_error_after(format!("{e:#}"), None, Some(&armed)),
    };
    let hs = HarnessSession::new(Arc::new(storage), None);
    r.set_writer(&hs);
    context_edit.set_session(&hs);
    // The session's history policy, recomputed from the transcript every turn: on a resumed
    // session the window is measured again from the file, never remembered from the process
    // that wrote it (261204-iS1F). `read_plan` reads the same file the harness is about to
    // resume; a file it cannot read leaves the whole conversation in the context, as before.
    let policy = input.history;
    let (measured, plan) = match history::read_plan_entries(path, &policy).await {
        Ok(measured) => measured,
        Err(e) => {
            eprintln!("[turn] cannot measure the history window of {}: {e:#}", path.display());
            (Vec::new(), history::Plan { window_tokens: policy.window_tokens, ..Default::default() })
        }
    };
    let prior_calls = assistant_calls(&measured);
    trace.summary_of(&measured);
    let frame = match crate::request::latest_answered(&measured) {
        Some((_, answered)) => crate::budget::Frame::of(fixed_tokens, None).anchored(answered),
        None => crate::budget::Frame::of(fixed_tokens, crate::budget::handed_over_calibration(&measured)),
    };
    let frame = match crate::request::latest_turn_pin(&measured) {
        Some(pin) => frame.with_pin(pin),
        None => frame,
    };
    context_edit.set_budget(frame.clone());
    let thinking = thinking_level(&input.thinking);
    let (emitter, mut rx) = BroadcastEmitter::new(2048);
    let waits = Arc::new(Waits::new(Arc::new(emitter)));
    let summary_system_prompt = Some(system_prompt.clone());
    let harness = match AgentHarness::create(AgentHarnessOptions {
        model: model.clone(),
        thinking_level: thinking,
        tools: tools.into_iter().map(HarnessTool::new).collect(),
        system_prompt: Some(system_prompt),
        session: hs,
        models: vec![provider.clone()],
        allow_existing_session: true,
        entry_projectors: history::entry_projectors(),
        entry_transforms: vec![history::rolling_window(policy)],
        transform_context: Some(Arc::new({
            let state = Arc::clone(&context_edit);
            move |messages: Vec<rpi_agent::AgentMessage>, _signal: tokio_util::sync::CancellationToken| {
                let state = Arc::clone(&state);
                Box::pin(async move { state.project(messages).await }) as std::pin::Pin<Box<dyn std::future::Future<Output = Vec<rpi_agent::AgentMessage>> + Send>>
            }
        })),
        agent_emitter: Some(waits.clone()),
        ..Default::default()
    })
    .await
    {
        Ok(h) => h,
        Err(e) => return turn_error_after(format!("harness: {e}"), None, Some(&armed)),
    };
    r.set_harness(&harness);
    context_edit.set_harness(&harness);
    waits.set_harness(&harness);
    if !trace.attach(harness.clone()).await {
        eprintln!("[turn] the model calls of {} will not be recorded in its transcript", path.display());
    }
    if r.stop.load(std::sync::atomic::Ordering::SeqCst) {
        let _ = harness.stop_preserving_queue();
    }
    // The working-tree summary is the system-like custom entry the harness replays on resume.
    // It carries the permission the turn runs under too, so the transcript records it for
    // every turn (the reader puts it on the turn's assistant row).
    if let Err(e) = harness
        .append_custom_entry(CONTEXT_ENTRY_TYPE, Some(json!({
            "intro": CONTEXT_INTRO,
            "summary": input.context,
            "attachments": input.attachments,
            "permission": input.permission,
            "budget": frame.data(),
        })))
        .await
    {
        return turn_error_after(format!("context entry: {e}"), None, Some(&armed));
    }
    // What fell out of the window is summarised here, once, before this turn's first model
    // call: the model reads the summary as the head of its context (`history::rolling_window`
    // drops what it covers), and the transcript keeps the messages it describes. A summary
    // that cannot be written is not a failed turn: the window is still applied, without it.
    let mut summarised_tokens = plan.summarised_tokens as u64;
    if plan.needs_summary && !plan.to_summarise.is_empty() {
        match summarise(&plan, provider.clone(), model.clone(), thinking, &trace, summary_system_prompt).await {
            Ok(summary) => {
                if let Err(e) = harness.append_custom_entry(history::HISTORY_ENTRY_TYPE, Some(summary.data(&policy, plan.refresh))).await {
                    eprintln!("[turn] cannot write the history summary of {}: {e}", path.display());
                } else {
                    summarised_tokens = summary.summarised_tokens as u64;
                }
            }
            Err(e) => eprintln!("[turn] cannot summarise what fell out of {}: {e}", path.display()),
        }
    }
    // A queued steer the old turn could not deliver is an ordinary message at the start of
    // this turn. Mark it delivered here (so the session view stops calling it queued) and
    // cancel any harness queue record it still has, so it cannot arrive a second time.
    for steer in &pending_steers {
        let _ = harness.cancel_queued(&steer.entry_id).await;
        let _ = harness.append_custom_entry(STEER_ENTRY_TYPE, Some(json!({
            "entry_id": steer.entry_id,
            "text": steer.text,
            "status": "delivered",
        }))).await;
    }
    if let Some(source) = input.source.as_ref().filter(|s| is_wake_source(s)) {
        if let Err(e) = harness.append_custom_entry(WAKE_ENTRY_TYPE, Some(source.clone())).await {
            return turn_error_after(format!("wake entry: {e}"), None, Some(&armed));
        }
    }
    let images = if input.vision { store.image_blocks(data_dir, &session.kind, &session.project, &session.id, &input.attachments) } else { Vec::new() };
    let prompt_text = input.text.clone();
    let mut prompts: Vec<rpi_agent::AgentMessage> = pending_steers
        .iter()
        .map(|steer| rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text(steer.text.clone()), now_ms())))
        .collect();
    let content = if images.is_empty() {
        UserContent::Text(prompt_text)
    } else {
        let mut blocks: Vec<Content> = Vec::with_capacity(images.len() + 1);
        blocks.push(Content::text(prompt_text));
        blocks.extend(images.into_iter().map(Content::Image));
        UserContent::Blocks(blocks)
    };
    prompts.push(rpi_agent::AgentMessage::User(UserMessage::new(content, now_ms())));
    let h = harness.clone();
    // `None` while the runner waits for a job with no run in flight.
    let mut run: Option<RunHandle> = Some(tokio::spawn(async move { h.prompt_messages(prompts).await }));
    let mut state = Loop { prior_calls, window_tokens: settings.context_window, summarised_tokens, ..Loop::default() };
    let mut changes = jobs.subscribe();
    let stall_s = input.stall_s.max(1);
    let stall = tokio::time::sleep(Duration::from_secs(stall_s));
    tokio::pin!(stall);
    let mut stop_tick = tokio::time::interval(STOP_TICK);
    stop_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    stop_tick.tick().await;
    let mut stall_reason: Option<String> = None;
    let mut joined: Option<Result<HarnessResult<rpi_harness::agent_harness::RunResult>, tokio::task::JoinError>> = None;
    loop {
        let mut progress = false;
        let mut run_ended = false;
        let mut job_changed = false;
        let mut stopped_while_waiting = false;
        tokio::select! {
            result = await_run(run.as_mut()), if run.is_some() => {
                joined = Some(result);
                run_ended = true;
            }
            _ = &mut stall, if run.is_some() => {
                stall_reason = Some(crate::types::stall_reason(stall_s));
                let _ = harness.stop_preserving_queue();
                match tokio::time::timeout(Duration::from_secs(10), await_run(run.as_mut())).await {
                    Ok(result) => { joined = Some(result); run_ended = true; }
                    Err(_) => {}
                }
            }
            _ = Jobs::wait_change(&mut changes) => {
                job_changed = true;
            }
            _ = stop_tick.tick(), if run.is_none() => {
                if r.stop.load(std::sync::atomic::Ordering::SeqCst) {
                    stopped_while_waiting = true;
                }
            }
            ev = rx.recv() => match ev {
                Ok(ev) => progress = state.on_event(r, ev, on_event),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
        if run_ended {
            run = None;
            waits.flush().await;
        } else if stall_reason.is_some() {
            // The run would not end in ten seconds: abort it, as the stall asks.
            if let Some(h) = run.take() {
                h.abort();
                joined = Some(h.await);
            }
        }
        if stopped_while_waiting {
            break;
        }
        if run_ended {
            // The run future winning the select must not skip events it already emitted:
            // drain them through the same paths so the text, tool rows and per-call usage
            // stay complete.
            while let Ok(ev) = rx.try_recv() {
                progress |= state.on_event(r, ev, on_event);
            }
            if stall_reason.is_some() || r.stop.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            // The model stopped. A job that still runs keeps the turn open (the model is not
            // held: it is told when the job ends); an exit or a steer queued for the loop
            // starts the continuation that delivers it.
            match settle_after_run(&harness, &jobs, &mut state.job_exits, on_event).await {
                After::Run => {
                    // The continuation is a run of its own: the stall clock starts over for it.
                    run = Some(continue_run(&harness));
                    stall.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(stall_s));
                }
                After::Wait => {}
                After::Ended => break,
            }
        } else if job_changed {
            if run.is_some() {
                // An exit arrived while the model works: it is queued for its next step.
                deliver_exits(&harness, &jobs, &mut state.job_exits, on_event).await;
                progress = true;
            } else {
                match settle_after_run(&harness, &jobs, &mut state.job_exits, on_event).await {
                    After::Run => {
                        run = Some(continue_run(&harness));
                        stall.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(stall_s));
                    }
                    After::Wait => {}
                    After::Ended => break,
                }
            }
        }
        if progress {
            stall.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(stall_s));
        }
    }
    // A break with the run still in flight (the event stream closed under it): wait for the
    // run itself, as before jobs; the transcript is never released under a running loop.
    if joined.is_none() {
        if let Some(h) = run.take() {
            joined = Some(h.await);
        }
    }
    jobs.set_waiting(false);
    if let Err(e) = context_edit.flush().await {
        eprintln!("[turn] cannot record the last context edit of {}: {e:#}", path.display());
    }
    waits.flush().await;
    let figures = waits.figures();
    // The turn is over. A job still running is stopped (the turn ended under it: a stop, a
    // stall or an error); an exit the loop never took is an ordinary queued message for the
    // next turn, like a steer the turn ended under.
    close_jobs(&harness, &jobs, std::mem::take(&mut state.job_exits), if r.stop.load(std::sync::atomic::Ordering::SeqCst) { "the turn was stopped" } else { "the turn ended" }, on_event).await;
    let processes_stopped = jobs.sweep().stopped();
    let stopped = r.stop.load(std::sync::atomic::Ordering::SeqCst);
    // A steer the turn ended under has not been delivered. It becomes an ordinary queued
    // message for the next turn: the harness queue record is cancelled, the transcript says
    // `queued`, and the stream clears the person's "Steering…" line.
    let undelivered: Vec<(String, String)> = std::mem::take(&mut *r.steered.lock().unwrap()).into_iter().collect();
    for (entry_id, text) in undelivered {
        let _ = harness.cancel_queued(&entry_id).await;
        let _ = harness.append_custom_entry(STEER_ENTRY_TYPE, Some(json!({
            "entry_id": entry_id,
            "text": text,
            "status": "queued",
        }))).await;
        on_event(StreamEvent::Queued(text));
    }
    trace.settle().await;
    let result = joined;
    let mut outcome = TurnOutcome {
        status: if stopped { "stopped".into() } else { "done".into() },
        text: if state.last_text.is_empty() { state.streamed.clone() } else { state.last_text.clone() },
        turns: state.turns,
        usage: None,
        // The history policy this turn ran under, and how many messages fell out of its window
        // (the transcript keeps them; the session view says how much was summarised).
        history_cap: Some(policy.window_tokens as i64),
        history_dropped: Some(plan.dropped_messages as i64),
        waits: figures,
        processes_stopped: Some(processes_stopped),
        selection: context_edit.selection(),
        ..Default::default()
    };
    if let Some(reason) = stall_reason {
        outcome.status = "stopped".into();
        outcome.error = Some(reason);
    } else {
        match result {
            Some(Ok(Ok(result))) => match result.outcome {
                HarnessRunOutcome::Completed { .. } => {}
                HarnessRunOutcome::Aborted { .. } => outcome.status = "stopped".into(),
                HarnessRunOutcome::Failed { error, .. } => {
                    outcome.status = "error".into();
                    outcome.error = Some(format!("agent: {}", error.message));
                }
                HarnessRunOutcome::Suspended { .. } => {
                    outcome.status = "error".into();
                    outcome.error = Some("agent: the run suspended".into());
                }
            },
            Some(Ok(Err(e))) => {
                outcome.status = "error".into();
                outcome.error = Some(format!("agent: {e}"));
            }
            Some(Err(e)) => {
                outcome.status = "error".into();
                outcome.error = Some(format!("agent: {e}"));
            }
            None => {
                outcome.status = "error".into();
                outcome.error = Some("agent: the run did not finish".into());
            }
        }
    }
    if stopped {
        outcome.status = "stopped".into();
        if outcome.text.is_empty() {
            outcome.text = state.streamed.clone();
        }
    }
    if let Some(overflow) = context_edit.overflow() {
        outcome.status = "context_full".into();
        outcome.error = Some(overflow.message());
    }
    outcome
}

/// `usage` on a message: the gateway's numbers, in the model's `tokens` shape.
impl TurnOutcome {
    pub fn usage_value(&self) -> Value {
        self.usage.clone().unwrap_or(Value::Null)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rpi_agent::AgentToolResult;

    fn result(text: &str, details: Value) -> AgentToolResult {
        AgentToolResult { content: vec![TextContentOrImage::text(text)], details, ..Default::default() }
    }

    #[test]
    fn a_tool_end_summary_carries_the_result_text_not_a_status_word() {
        assert_eq!(tool_end_summary(&result("first line\nsecond line", Value::Null), false), "first line\nsecond line");
        assert_eq!(tool_end_summary(&result("", json!({"exit_code": 0})), false), "", "an empty success leaves the argument on the row");
    }

    #[test]
    fn a_failed_tool_end_summary_puts_the_exit_code_and_the_error_text_first() {
        let failed = result("Traceback (most recent call last):\n  File \"calc.py\", line 3, in <module>\nValueError: empty", json!({"exit_code": 1, "failure_kind": "command_failed"}));
        let summary = tool_end_summary(&failed, true);
        assert!(summary.starts_with("exit code: 1\nTraceback (most recent call last):"), "{summary}");
        assert!(summary.contains("calc.py\", line 3"), "the file:line stays intact: {summary}");

        // A tool that failed without a shell exit code still gets an error line, never `error` alone.
        let plain = tool_end_summary(&result("the path is outside the workspace", Value::Null), true);
        assert_eq!(plain, "error: the path is outside the workspace");
        assert_ne!(tool_end_summary(&result("", Value::Null), true), "error", "a bare error says nothing");
    }

    #[test]
    fn a_long_tool_result_is_carried_whole_as_the_transcript_keeps_it() {
        let long = "é".repeat(450);
        let summary = tool_end_summary(&result(&long, Value::Null), false);
        assert_eq!(summary.chars().count(), 450, "the event carries the whole result");
    }

    #[test]
    fn a_tool_start_names_the_description_the_model_gave_and_whole_arguments() {
        let args = json!({ "command": "grep -rn tool_row ui/src/ui/chat\n  | head", "description": "  Find where the chat draws a tool row  " });
        assert_eq!(tool_description("bash", &args).as_deref(), Some("Find where the chat draws a tool row"));
        assert_eq!(tool_summary("bash", &args), "grep -rn tool_row ui/src/ui/chat | head");
        assert_eq!(tool_description("context_edit", &json!({ "reason": "  drop the build log  " })).as_deref(), Some("drop the build log"));
        assert_eq!(tool_description("read", &json!({ "path": "a.rs" })), None);
        assert_eq!(tool_description("bash", &json!({ "command": "ls", "description": "   " })), None);
        assert_eq!(tool_description("open_task", &json!({ "title": "Sort the rail", "description": "Make the rail sort its rows by the task's age" })), None, "the opened task's brief is not a description of the call");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_starter_that_loses_the_claim_waits_for_the_release_and_claims_at_once() {
        let turns = RunningTurns::default();
        let first = turns.claim("s", "p").await.unwrap();
        assert!(turns.claim("s", "p").await.is_err(), "one turn at a time");
        assert!(turns.claim_after("s", "p", Duration::from_millis(100)).await.is_none(), "a bounded wait ends without a claim while the turn runs");
        assert_eq!(turns.ids().await, vec!["s".to_owned()], "the waiting starter claimed nothing");
        let waiting = tokio::spawn({
            let turns = turns.clone();
            async move { turns.claim_when_free("s", "p").await }
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!waiting.is_finished(), "the starter waits while the first turn runs");
        first.finished.store(true, std::sync::atomic::Ordering::SeqCst);
        turns.release("s").await;
        let second = tokio::time::timeout(Duration::from_secs(2), waiting).await.expect("the release wakes the waiting starter").unwrap();
        assert_eq!(turns.get("s").await.map(|r| Arc::ptr_eq(&r.stop, &second.stop)), Some(true), "the second turn is the one in the registry now");
        assert!(!second.finished.load(std::sync::atomic::Ordering::SeqCst), "a fresh claim, not the finished one");
        turns.release("s").await;
        assert!(turns.ids().await.is_empty());
        assert!(turns.claim_after("s", "p", Duration::from_millis(1)).await.is_some(), "a free session is claimed at once");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_start_that_gives_up_before_its_turn_gives_the_claim_back() {
        let turns = RunningTurns::default();
        let first = turns.claim("s", "p").await.unwrap();
        let waiting = tokio::spawn({
            let turns = turns.clone();
            async move { turns.run_under_claim("s", "p", None, |_| async {}).await }
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!waiting.is_finished(), "the queued start waits for the running turn");
        assert_eq!(turns.ids().await, vec!["s".to_owned()], "and claims nothing while it waits");
        first.finished.store(true, std::sync::atomic::Ordering::SeqCst);
        turns.release("s").await;
        tokio::time::timeout(Duration::from_secs(2), waiting).await.expect("the release wakes the queued start").unwrap();
        assert!(turns.ids().await.is_empty(), "a start whose body ended without a turn released the claim");
        let won = turns.claim("s", "p").await.ok();
        assert!(won.is_some());
        let registered = turns.clone();
        let seen = turns.run_under_claim("s", "p", won, move |running| async move { Arc::ptr_eq(&running.stop, &registered.get("s").await.map(|r| r.stop).unwrap()) }).await;
        assert!(seen, "the body runs under the claim it was given, which is the one in the registry");
        assert!(turns.ids().await.is_empty(), "and the claim it was given goes back when the body ends");
        assert!(turns.claim_after("s", "p", Duration::from_millis(1)).await.is_some(), "the next starter claims at once");
    }

    #[test]
    fn a_summary_must_have_more_than_headings_and_not_refuse_an_absent_history() {
        assert!(validate_summary("## Goal\nKeep going").is_ok());
        assert!(validate_summary("## Goal\n## Progress").is_err());
        assert!(validate_summary("There is no conversation to summarize. Please provide the conversation.").is_err());
    }
}

