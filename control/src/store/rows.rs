use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskRow {
    pub id: String,
    pub project: String,
    pub created_by: String,
    #[serde(default)]
    pub owner: Option<String>,
    pub created_at: String,
    pub tags: Value,
    pub title: String,
    pub desc: String,
    pub spec_files: Value,
    pub model_overrides: Value,
    pub workflow: String,
    pub workflow_id: Option<String>,
    pub worktrees: Value,
    pub rounds: i64,
    pub close_state: Option<String>,
    pub modified_at: String,
    #[serde(default)]
    pub interrupts: i64,
    #[serde(default)]
    pub bases: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskNoteRow {
    pub id: i64,
    pub task_id: String,
    pub actor: String,
    pub at: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivityRow {
    pub id: i64,
    pub task_id: String,
    pub kind: String,
    pub round: Option<i64>,
    pub started_at: String,
    pub elapsed_s: Option<f64>,
    pub tokens: Option<Value>,
    pub turns: Option<i64>,
    pub status: Option<String>,
    pub result: Option<Value>,
    pub attempts: Option<i64>,
    pub reason: Option<String>,
    pub attempt: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectRow {
    pub id: String,
    pub workspace: String,
    pub created_at: String,
    pub last_opened_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handover {
    pub text: String,
    pub at: String,
    pub from_session: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRow {
    pub id: String,
    pub project: String,
    pub role: String,
    pub title: String,
    pub model: String,
    #[serde(default = "default_session_thinking")]
    pub thinking: String,
    #[serde(default = "default_session_permission")]
    pub permission: String,
    pub created_at: String,
    pub ended_at: Option<String>,
    pub agent_session: Option<String>,
    pub gateway_token_id: Option<String>,
    #[serde(default = "default_session_kind")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_goal: Option<String>,
    #[serde(skip_serializing)]
    pub api_token_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_window: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_refresh: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reopened_as: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handover: Option<Handover>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_goal_at: Option<String>,
}

pub use sandbar_agent::transcript::SessionMessageRow;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscriptionRow {
    pub id: String,
    pub session_id: String,
    pub source: Value,
    pub condition: Value,
    pub prompt: String,
    pub created_by: String,
    pub created_at: String,
    pub expires_at: Option<String>,
    pub once: bool,
    pub active: bool,
    pub next_due_at: Option<String>,
    pub last_event_id: i64,
    #[serde(default)]
    pub open_event_ids: Vec<i64>,
    pub coalesced: i64,
    pub coalesced_text: Option<String>,
    pub state: String,
    pub last_fired_at: Option<String>,
    #[serde(default)]
    pub looked_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscriptionLogRow {
    pub id: i64,
    pub subscription_id: Option<String>,
    pub session_id: String,
    pub at: String,
    pub outcome: String,
    pub detail: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TaskEventRow {
    pub id: i64,
    pub task_id: String,
    pub kind: String,
    pub status: Option<String>,
    pub owner: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedWaitRow {
    pub id: i64,
    pub task_id: String,
    pub project: String,
    pub owner: String,
    pub workflow: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttachmentRow {
    pub id: String,
    pub session_id: String,
    pub name: String,
    pub media_type: String,
    pub bytes: i64,
    pub created_at: String,
    #[serde(default = "default_attachment_from")]
    pub from: String,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
}

fn default_attachment_from() -> String {
    crate::attachments::PERSON.to_owned()
}

fn default_session_kind() -> String { "chat".to_owned() }

fn default_session_thinking() -> String { sandbar_agent::model::DEFAULT_THINKING.to_owned() }

fn default_session_permission() -> String { sandbar_agent::types::default_session_permission() }
