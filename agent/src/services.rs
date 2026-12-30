//! What the runtime needs from the control plane, as three small traits and one bundle.
//!
//! The control plane keeps its store and its gateway client. A round or a turn asks for the
//! few operations it performs on them; `control::store::Store` and `control::gateway::Gateway`
//! implement the traits in `control::agent_runtime`, and the control plane builds a [`Ctx`]
//! from its own values, so nothing here knows about SQLite, HTTP or Temporal.
#![allow(unreachable_pub)]
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rpi_ai::types::ImageContent;
use serde_json::Value;

use crate::transcript::SessionMessageRow;

/// The facts a turn needs from one session row. The store's own row keeps more (title,
/// timestamps, the API token hash); none of it is the runtime's business.
#[derive(Debug, Clone, Default)]
pub struct SessionInfo {
    pub id: String,
    pub project: String,
    /// chat | task | review | agent: what the transcript file holds.
    pub kind: String,
    pub model: String,
    /// The session's thinking level (`off`, `low`, `medium`, `high`, `max`, ...).
    pub thinking: String,
    /// The transcript file; absent only on an un-migrated old session.
    pub path: Option<String>,
    /// The session's history policy: the rolling window the model is given and how much must
    /// fall out of it before the summary is refreshed (261204-iS1F).
    pub history: crate::history::HistoryPolicy,
    pub bot: Option<String>,
}

/// The store operations a round or a session turn performs.
///
/// Every method is one existing `control::store::Store` method (or a pair of them); the
/// implementation in the control plane calls them unchanged.
pub trait SessionStore {
    /// One session row's runtime facts.
    fn session_info(&self, id: &str) -> anyhow::Result<Option<SessionInfo>>;
    /// The sessions of one kind that predate transcripts (no `path` yet).
    fn sessions_without_path(&self, kind: &str) -> anyhow::Result<Vec<SessionInfo>>;
    /// The project's workspace directory: the cwd of a transcript created for a session.
    fn project_workspace(&self, project: &str) -> Option<PathBuf>;
    /// A session's stored messages (the old rows, for a session with no transcript).
    fn session_messages(&self, id: &str) -> anyhow::Result<Vec<SessionMessageRow>>;
    /// Mark the file rpi-harness writes as this session's transcript.
    fn set_session_path(&self, id: &str, path: &str) -> anyhow::Result<()>;
    /// Remember the gateway token one turn was issued.
    fn set_session_token(&self, id: &str, token: &str) -> anyhow::Result<()>;
    /// Record the model a session's next turn uses.
    fn set_session_model(&self, id: &str, model: &str) -> anyhow::Result<()>;
    /// A session's attachments as image blocks, for the model's vision input.
    fn image_blocks(&self, data_dir: &Path, kind: &str, project: &str, session_id: &str, ids: &[String]) -> Vec<ImageContent>;
    /// Index one task round's transcript. The agent rounds share the task's row
    /// (`kind = task`); a review round has its own id and a `kind = review` row.
    fn upsert_task_round_transcript(&self, id: &str, task: &str, project: &str, role: &str, model: &str, kind: &str, path: &str, agent_session: &str) -> anyhow::Result<()>;
    /// Index one developer round's transcript on the task's own row.
    fn upsert_task_transcript(&self, task: &str, project: &str, role: &str, model: &str, path: &str, agent_session: &str) -> anyhow::Result<()>;
    fn task_record(&self, task: &str) -> anyhow::Result<Value>;
}

#[derive(Debug, Clone)]
pub struct IssuedToken {
    pub id: String,
    pub token: String,
    pub expires_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenStanding {
    Live,
    Expired,
    Revoked,
}

/// What the gateway's catalogue says about one model: the output-token limit, the wire
/// format its provider uses for thinking, and the provider's thinking-level -> wire-value
/// map. The defaults are what a model the catalogue does not list gets: the control plane's
/// output limit, no declared format (the runtime's own) and no map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelSettings {
    pub max_output_tokens: u64,
    pub context_window: u64,
    pub thinking_format: Option<String>,
    pub reasoning_efforts: BTreeMap<String, String>,
}

impl Default for ModelSettings {
    fn default() -> Self {
        ModelSettings { max_output_tokens: crate::model::DEFAULT_MAX_OUTPUT_TOKENS, context_window: crate::model::DEFAULT_CONTEXT_WINDOW, thinking_format: None, reasoning_efforts: BTreeMap::new() }
    }
}

/// The model gateway as a round or a session turn uses it. The client stays in the control
/// plane; this is the calls the runtime makes.
#[async_trait::async_trait]
pub trait Gateway {
    /// The proxy's base URL the model requests go to.
    fn proxy(&self) -> &str;
    /// The output-token limit the gateway's catalogue declares for this model, else the
    /// control plane's default.
    async fn max_output_tokens(&self, model_id: &str, token: &str) -> u64;
    /// Everything the catalogue says about this model's request shaping.
    async fn model_settings(&self, model_id: &str, token: &str) -> ModelSettings;
    /// Issue a token bound to a task or a session, for a number of seconds.
    async fn issue(&self, task_id: &str, project: &str, ttl_s: u64, bot: Option<&str>) -> anyhow::Result<IssuedToken>;
    /// The gateway's measured usage for one token.
    async fn usage(&self, token_id: &str) -> anyhow::Result<Value>;
    async fn token_standing(&self, id: &str) -> anyhow::Result<TokenStanding>;
}

/// An activity heartbeat: the round reports its progress, and the control plane sends it on
/// the activity's own heartbeat from a dedicated task, never from the round's task. `step` is
/// the round's model turn (1-based), carried so a lost heartbeat can say which step it was
/// lost at.
#[async_trait::async_trait]
pub trait Heartbeat: Send + Sync {
    async fn record_heartbeat(&self, state: &str, step: i64) -> anyhow::Result<()>;
}

/// What a round takes: the store, the gateway and the control plane's data directory (the
/// task transcripts live under it). Generic over the two services so the control plane passes
/// its real values and this crate's tests pass the same real values through the dev-only
/// dependency on the control plane.
#[derive(Clone)]
pub struct Ctx<S: SessionStore, G: Gateway> {
    pub store: S,
    pub gateway: G,
    pub data_dir: PathBuf,
}

impl<S: SessionStore, G: Gateway> Ctx<S, G> {
    pub fn new(store: S, gateway: G, data_dir: PathBuf) -> Ctx<S, G> {
        Ctx { store, gateway, data_dir }
    }
}
