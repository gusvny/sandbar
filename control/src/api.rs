//! The HTTP API under `/v1`, JSON, bound to 127.0.0.1 only: status, projects, tasks (open,
//! list, show, stop, cancel, approve, continue, reject, reopen, diff, activities), bots,
//! merge tickets and events.
//!
//! Stop and cancel are two actions. Stop is a person stopping the running agent or review
//! round: the work is kept and the task waits for a person with the reason "stopped by a
//! person". Cancel closes the task as canceled: the round is stopped, the work is kept on
//! its branch, the history is written and the task is closed.
//!
//! Approve, continue, reject and cancel race for one task: the first claim wins in this
//! process (`decided`, checked and set atomically) and the workflow honours the first signal
//! only; the others answer 409 with a named reason.
//!
//! Approve and continue are two actions too (261203-AWwZ). One Approve button used to mean
//! "continue" after a round stopped and "land" after a clean review, and the workflow could
//! not tell which the person meant: an approve on a stalled round closed the task. Now the
//! workflow says what its wait is for (`waiting_for`) and each decision is accepted only
//! where it means something: `approve` lands, and only after a review with no blocking
//! finding; `continue` starts the next round from the kept worktree, and only where a round
//! stopped or the rework limit was reached. Elsewhere each answers 409 with a named message.
//!
//! What the wait is for is read from the task's rows, not from the run's word alone
//! (261203-cYsS, `waiting_for`): an execution that began before the continue rule reports
//! every wait as an approval one, so the rounds of four tasks that died on a provider's 429
//! read as clean reviews waiting to be landed — their continue was refused and an approve
//! would have gone on to land a round that never reported. The latest agent or review row of
//! the open wait says whether a round stopped.
#![allow(unreachable_pub)]
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use axum::extract::{DefaultBodyLimit, Extension, Path as AxumPath, Query, Request, State};
use axum::http::{HeaderMap, StatusCode, header::AUTHORIZATION};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, delete, get, patch, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use temporalio_client::{Client, UntypedQuery, UntypedSignal, UntypedWorkflow, WorkflowCancelOptions, WorkflowDescribeOptions};

use crate::events::EventLog;
use crate::project::{self, LoadedProject};
use crate::store::{ProjectRow, Store, TaskRow};
use crate::types::{ApprovalView, Decision, RebaseResolved, RoundCause, StopCause, TaskInput, WaitKind, stop_cause};

/// The close reason for a cancel that arrives after the landing branch already carries the
/// task's work. The task is recorded completed, never canceled, and the history says why.
const CANCEL_AFTER_LANDING_NOTE: &str = "cancelled after the landing had moved main; recorded as landed";

pub struct ApiState {
    pub store: Store,
    pub events: EventLog,
    pub temporal: Client,
    pub gateway_ok: Arc<std::sync::atomic::AtomicBool>,
    pub version: &'static str,
    pub build: &'static str,
    pub gateway_proxy: String,
    /// Tasks whose approval, rejection or cancellation was claimed first and is under way.
    pub decided: Arc<std::sync::Mutex<BTreeSet<String>>>,
    /// Session turns in flight (12-sessions): the one-turn-per-session arbiter and `stop`.
    pub running: crate::sessions::RunningTurns,
    /// The gateway's admin API (session tokens, usage).
    pub gateway: crate::gateway::Gateway,
    /// The data directory: session image attachments live under `<data_dir>/attachments`.
    pub data_dir: PathBuf,
    pub work_cache: Arc<std::sync::Mutex<WorkCache>>,
    pub guide: sandbar_agent::guide::Guide,
}

pub struct WorkCache {
    shared: BTreeMap<String, (std::time::Instant, Arc<WorkShared>)>,
    refreshing: std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>,
    build_gate: Arc<tokio::sync::Semaphore>,
    computations: std::sync::atomic::AtomicUsize,
}

impl Default for WorkCache {
    fn default() -> Self {
        Self {
            shared: BTreeMap::new(),
            refreshing: std::collections::HashMap::new(),
            build_gate: Arc::new(tokio::sync::Semaphore::new(4)),
            computations: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

impl WorkCache {
    pub fn clear(&mut self) {
        self.shared.clear();
    }

    #[cfg(test)]
    pub fn computation_count(&self) -> usize {
        self.computations.load(std::sync::atomic::Ordering::Relaxed)
    }
}

struct WorkShared {
    project: Option<ProjectRow>,
    declared: Vec<project::Repository>,
    repos: std::collections::HashMap<String, WorkRepo>,
    tasks: Vec<crate::store::BotWorkTask>,
    red_lands: std::collections::HashMap<String, Vec<(String, String)>>,
    task_uncommitted: std::collections::HashMap<String, u64>,
    as_of: String,
}

#[derive(Default, Clone)]
struct WorkRepo {
    uncommitted: u64,
    branches: std::collections::HashMap<String, Option<WorkBranch>>,
}

#[derive(Clone)]
struct WorkBranch {
    behind: u64,
    ahead: u64,
    commits: Vec<(i64, String)>,
}

type CommitGraph = std::collections::HashMap<String, GraphCommit>;

struct GraphCommit {
    at: i64,
    parents: Vec<String>,
    order: usize,
}

/// The workflow handle of a task's run, untyped: every built-in workflow answers the `state`
/// query and `land-only`/`quickdev` share the result shape.
fn handle(c: &Client, wf_id: &str) -> temporalio_client::WorkflowHandle<Client, UntypedWorkflow> {
    c.get_workflow_handle::<UntypedWorkflow>(wf_id)
}

/// Ask a running workflow its `state` query (what every built-in workflow answers).
async fn query_state(c: &Client, wf_id: &str) -> Option<Value> {
    // The handler takes `()`: its input is the JSON `null`, exactly what the typed call sent.
    let input = temporalio_common::data_converters::RawValue::from_value(&(), &temporalio_common::data_converters::PayloadConverter::default());
    let raw = handle(c, wf_id).query(UntypedQuery::new("state"), input, temporalio_client::WorkflowQueryOptions::default()).await.ok()?;
    Some(raw.to_value::<Value>(&temporalio_common::data_converters::PayloadConverter::default()))
}

/// A task's state as a word, with the workflow's own view. `closed` for a closed row;
/// `pending` before a run exists; the ledger when Temporal cannot answer.
fn ledger_state(last: Option<&crate::store::ActivityRow>) -> &'static str {
    match last.map(|a| (a.kind.as_str(), a.status.as_deref())) {
        None => "pending",
        Some((k, _)) if k == "close" => "closed",
        Some((k, None)) if k.starts_with("verify") => "verifying",
        Some((k, None)) if k == "agent" => "running",
        Some((k, None)) if k == "slot" => "queued",
        Some((k, _)) if k.starts_with("verify") => "verifying",
        Some((k, Some(_))) if k == "land" => "landed",
        _ => "running",
    }
}

async fn derive_state(s: &Arc<ApiState>, t: &TaskRow) -> (String, Option<Value>) {
    derive_state_acts(s, t, None).await
}

async fn derive_state_acts(s: &Arc<ApiState>, t: &TaskRow, acts: Option<&[crate::store::ActivityRow]>) -> (String, Option<Value>) {
    if t.close_state.is_some() {
        return ("closed".into(), None);
    }
    let Some(wf) = &t.workflow_id else { return ("pending".into(), None) };
    match query_state(&s.temporal, wf).await {
        Some(v) => {
            let st = v.get("state").and_then(Value::as_str).unwrap_or("running").to_owned();
            (st, Some(v))
        }
        None => {
            let owned;
            let rows = match acts {
                Some(rows) => rows,
                None => {
                    owned = s.store.blocking().activities_of(&t.id).await.unwrap_or_default();
                    &owned
                }
            };
            (ledger_state(rows.last()).to_owned(), None)
        }
    }
}

pub fn router(state: Arc<ApiState>) -> Router {
    Router::new()
        .route("/v1/status", get(status))
        .route("/v1/projects", get(list_projects).post(post_project))
        .route("/v1/projects/{id}", get(get_project).delete(delete_project))
        .route("/v1/tasks", post(post_task).get(list_tasks))
        .route("/v1/tasks/{id}", get(get_task).patch(patch_task))
        .route("/v1/tasks/{id}/notes", post(post_note))
        .route("/v1/tasks/{id}/stop", post(stop_task))
        .route("/v1/tasks/{id}/cancel", post(cancel_task))
        .route("/v1/tasks/{id}/approve", post(approve_task))
        .route("/v1/tasks/{id}/continue", post(continue_task))
        .route("/v1/tasks/{id}/reject", post(reject_task))
        .route("/v1/tasks/{id}/reopen", post(reopen_task))
        .route("/v1/tasks/{id}/front", post(front_task))
        .route("/v1/tasks/{id}/diff", get(get_diff))
        .route("/v1/tasks/{id}/activities", get(get_activities))
        .route("/v1/tasks/{id}/usage", get(usage::task_usage))
        .route("/v1/bots", post(post_bot).get(list_bots))
        .route("/v1/bots/{name}", get(get_bot).patch(patch_bot))
        .route("/v1/bots/{name}/delivery", post(patch_bot))
        .route("/v1/merges", post(post_merge).get(list_merges))
        .route("/v1/merges/{id}", get(get_merge))
        .route("/v1/agent/tasks", post(agent_post_task).get(agent_list_tasks))
        .route("/v1/agent/tasks/{id}", get(agent_get_task))
        .route("/v1/agent", any(agent_unknown_endpoint))
        .route("/v1/agent/{*rest}", any(agent_unknown_endpoint))
        .route("/v1/sessions", post(post_session).get(list_sessions))
        .route("/v1/sessions/{id}", get(get_session).post(change_session).patch(change_session).delete(delete_session))
        .route("/v1/sessions/{id}/messages", post(post_message))
        .route("/v1/sessions/{id}/queue", get(get_queue).post(post_queue).patch(patch_queue).delete(delete_queue))
        .route("/v1/sessions/{id}/queue/{qid}", patch(patch_queued).delete(delete_queued))
        .route("/v1/sessions/{id}/queue/{qid}/send", post(post_queued_send))
        .route("/v1/sessions/{id}/attachments", post(post_attachment).layer(DefaultBodyLimit::max(crate::attachments::MAX_BODY_BYTES)))
        .route("/v1/sessions/{id}/attachments/{attachment_id}", get(get_attachment).delete(delete_attachment))
        .route("/v1/sessions/{id}/stop", post(stop_session))
        .route("/v1/sessions/{id}/end", post(end_session))
        .route("/v1/sessions/{id}/reopen", post(reopen_session))
        .route("/v1/sessions/{id}/subscriptions", get(list_subscriptions).post(post_subscription))
        .route("/v1/sessions/{id}/subscriptions/{sub}", delete(delete_subscription))
        .route("/v1/bots/{name}/goal", post(post_bot_goal))
        .route("/v1/settings", get(get_settings).patch(patch_settings))
        .route("/v1/models", get(list_gateway_models))
        .route("/v1/gateway/reports/health", get(gateway_health_report))
        .route("/v1/gateway/reports/usage", get(gateway_usage_report))
        .route("/v1/gateway/reports/latency", get(gateway_latency_report))
        .route("/v1/projects/{id}/files", get(list_files))
        .route("/v1/projects/{id}/file", get(get_file))
        .route("/v1/projects/{id}/picture", get(get_picture))
        .route("/v1/projects/{id}/knowledge", get(project_knowledge))
        .route("/v1/projects/{id}/status", get(project_status))
        .route("/v1/guide", get(crate::guide::index_response))
        .route("/v1/guide/{topic}", get(crate::guide::topic_response))
        .route("/v1/events", get(events))
        .layer(middleware::from_fn_with_state(state.clone(), session_token_guard))
        .with_state(state)
}

pub(crate) fn err(status: StatusCode, code: &str, msg: impl Into<String>) -> Response {
    let msg = msg.into();
    (status, Json(json!({ "error": code, "message": msg }))).into_response()
}

/// A named refusal from a control-plane function that both the HTTP handlers and the
/// session's in-process task tools use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiFault {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
}

impl ApiFault {
    pub(crate) fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self { status, code, message: message.into() }
    }

    pub(crate) fn response(self) -> Response {
        err(self.status, self.code, self.message)
    }
}

macro_rules! api_fail {
    ($status:expr, $code:expr, $msg:expr) => {
        return Err(ApiFault::new($status, $code, $msg))
    };
}

/// The sentence an approval returns immediately: the decision is in, landing is under way,
/// and the outcome is followed through the events and `GET /v1/tasks/{id}`.
pub const APPROVAL_IN_PROGRESS: &str = "Landing is in progress; the outcome arrives through the events and on GET /v1/tasks/{id}.";

/// The sentence a continue returns immediately: the decision is in, the next round is
/// starting from the kept worktree, and the round is followed the same way.
pub const CONTINUE_IN_PROGRESS: &str = "The next round is starting from the work the stopped one left; it arrives through the events and on GET /v1/tasks/{id}.";

/// The 409 an approve gets where nothing reviewed and clean can land (261203-AWwZ): the
/// round stopped before any review, so there is nothing to approve yet.
pub const NOT_REVIEWED: &str = "the agent round has not been reviewed: continue it (POST /v1/tasks/{id}/continue) or reject it";

/// The 409 an approve gets at the rework limit: the review still blocks.
pub const REVIEW_STILL_BLOCKING: &str = "the review still has a blocking finding or a verification is still red, so nothing lands on an approve: continue it (POST /v1/tasks/{id}/continue) for another round of rework, or reject it";

/// The 409 a continue gets at the approval gate: the review is clean, approve is the way on.
pub const NOT_STOPPED_AT_APPROVAL: &str = "the task waits for approval after a clean review: approve it (POST /v1/tasks/{id}/approve) or reject it";

pub const MERGE_TICKET_WAITS_FOR_APPROVAL: &str = "the merge ticket waits for a person's approval, its verifications green; nothing is stopped and no bot continues it — a person approves or rejects";

pub const WHAT_A_BOT_HAS_ON_ITS_MERGE_TICKET: &str = "what a bot has on the merge ticket it keeps is `continue`, to keep it going, `resolve_rebase`, to finish the rebase of its own branch, and `hand_over`, to give it to a person; a person approves";

pub const CHECKS_STILL_RED: &str = "a declared verification is still red, so nothing lands on an approve: continue it (bot_action continue) for another round of rework";

/// The 409 an approve gets at a rebase-conflict wait (261204-f1WE): the approved work cannot
/// land through the conflict, so continue (not approve) starts a round that resolves it.
pub const REBASE_CONFLICT_NOT_APPROVAL: &str = "the landing's rebase conflicts with main: continue it (POST /v1/tasks/{id}/continue) to start a round that resolves the conflict, or reject it";

pub const NOTE_TAKES_EFFECT: &str = "The note is recorded; it takes effect from the next round. The round that is running now is not changed.";

/// Who claims to be acting. `--as` travels as `X-Sandbar-Actor`; without it the caller is
/// `host`, a person (261204-xLfa). This is ATTRIBUTION, not authentication: the API is
/// localhost and unauthenticated, so the control plane enforces the ownership rule on the
/// claim and records it, but a caller can lie about its name. Binding the actor to the
/// session's own token is a later ticket.
fn actor_from_headers(headers: &HeaderMap) -> String {
    headers.get("x-sandbar-actor").and_then(|v| v.to_str().ok()).map(str::trim).filter(|a| !a.is_empty()).unwrap_or("host").to_owned()
}

pub(crate) fn authority_refusal(actor: &str, owner: Option<&str>, is_merge: bool, task_id: &str, action: &str) -> Option<ApiFault> {
    if actor == "host" {
        return None;
    }
    if is_merge {
        return merge_ticket_refusal(actor, owner, task_id, action);
    }
    match owner {
        Some(o) if o == actor => None,
        Some(o) => Some(ApiFault::new(StatusCode::FORBIDDEN, "task-owned-by-another-bot", format!("task {task_id} is owned by bot {o}; {actor} may not {action} it"))),
        None => Some(ApiFault::new(StatusCode::FORBIDDEN, "task-owned-by-nobody", format!("task {task_id} is owned by nobody; {actor} may not {action} it"))),
    }
}

pub(crate) fn merge_ticket_refusal(actor: &str, owner: Option<&str>, task_id: &str, action: &str) -> Option<ApiFault> {
    if !matches!(action, "continue" | "hand_over") {
        let said = match action {
            "approve" => format!("a merge ticket is approved by a person, not a bot; bot {actor} may not approve task {task_id}"),
            "reject" => format!("a merge ticket is rejected by a person, not a bot; bot {actor} may not reject task {task_id}"),
            _ => format!("task {task_id} is a merge ticket; bot {actor} may not {action} it"),
        };
        return Some(ApiFault::new(StatusCode::FORBIDDEN, "merge-ticket-needs-a-person", format!("{said}; {WHAT_A_BOT_HAS_ON_ITS_MERGE_TICKET}")));
    }
    match owner.map(str::trim).filter(|o| !o.is_empty()) {
        Some(o) if o == actor => None,
        Some(o) => Some(ApiFault::new(StatusCode::FORBIDDEN, "merge-ticket-owned-by-another-bot", format!("merge ticket {task_id} is owned by bot {o}; bot {actor} may not {action} it"))),
        None => Some(ApiFault::new(
            StatusCode::FORBIDDEN,
            "merge-ticket-needs-a-person",
            format!("merge ticket {task_id} is a person's now, not bot {actor}'s to keep; bot {actor} may not {action} it"),
        )),
    }
}

/// Load a task and apply the authority matrix. Every mutating endpoint uses this before it
/// claims a decision or writes anything.
fn authorized_task(store: &Store, id: &str, actor: &str, action: &str) -> Result<TaskRow, ApiFault> {
    let Some(t) = store.task(id).ok().flatten() else {
        return Err(ApiFault::new(StatusCode::NOT_FOUND, "task-not-found", format!("task {id:?} does not exist")));
    };
    if let Some(fault) = authority_refusal(actor, t.owner.as_deref(), t.workflow == crate::types::MERGE_WORKFLOW_NAME, &t.id, action) {
        return Err(fault);
    }
    Ok(t)
}

/// The bearer token of a request, when it has one.
fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(AUTHORIZATION)?.to_str().ok()?.trim();
    let (scheme, token) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("Bearer") {
        return None;
    }
    let token = token.trim();
    (!token.is_empty()).then_some(token)
}

/// Resolve a session API token to its open session. Missing, unknown and ended tokens are
/// all 401s, each with its own named reason.
async fn authenticate_session(store: &Store, token: Option<&str>) -> Result<crate::store::SessionRow, Response> {
    let Some(token) = token else {
        return Err(err(StatusCode::UNAUTHORIZED, "session-token-missing", "the Authorization: Bearer <session token> header is required"));
    };
    let hash = crate::sessions::api_token_hash(token);
    match store.blocking().session_by_api_token_hash(&hash).await {
        Ok(Some(row)) if row.ended_at.is_none() => Ok(row),
        Ok(Some(row)) => Err(err(StatusCode::UNAUTHORIZED, "session-token-ended", format!("the token of session {} has ended", row.id))),
        Ok(None) => Err(err(StatusCode::UNAUTHORIZED, "session-token-invalid", "the session token is unknown")),
        Err(e) => Err(err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string())),
    }
}

/// The token gate of the whole API: `/v1/agent/*` needs a live session token; every other
/// endpoint refuses one by name (only people approve, reject, cancel and stop). Requests
/// without a token keep using the ordinary endpoints exactly as before.
async fn session_token_guard(State(s): State<Arc<ApiState>>, mut req: Request, next: Next) -> Response {
    let token = bearer_token(req.headers()).map(str::to_owned);
    if req.uri().path().starts_with("/v1/agent/") || req.uri().path() == "/v1/agent" {
        let session = match authenticate_session(&s.store, token.as_deref()).await {
            Ok(session) => session,
            Err(r) => return r,
        };
        req.extensions_mut().insert(session);
        return next.run(req).await;
    }
    if let Some(token) = token {
        let hash = crate::sessions::api_token_hash(&token);
        if let Ok(Some(_)) = s.store.blocking().session_by_api_token_hash(&hash).await {
            return err(StatusCode::FORBIDDEN, "session-token-refused", "a session token may only use /v1/agent/tasks; it never approves, rejects, cancels or stops a task: a bot signs and cancels a task it owns through `bot_action` in its own session, and a person decides the rest");
        }
    }
    next.run(req).await
}


// Keep names used by the macro-generated code.
#[allow(unused_imports)]
use crate::workflow::{LandOnly, Merge, Quickdev};
#[allow(dead_code)]
fn _p(_: &ProjectRow) {}


mod status;
mod shared;
mod projects;
mod tasks;
mod task_view;
mod bots;
pub(crate) mod merges;
mod agent_tasks;
mod stop_cancel;
mod decisions;
mod reopen;
mod ownership;
mod queue;
mod diff;
mod models;
mod reports;
mod usage;
mod sessions;
mod session_queue;
mod settings;
mod sink;
mod subscriptions;
mod files;
mod events;

use self::status::{status};
pub(crate) use self::shared::{open_task_or_refusal};
use self::shared::{Projects, claim, close_input_of, ctx_of, load_project, on_store_anyhow, on_store_fault, release};
use self::projects::{admit_fault, admitted, delete_project, get_project, list_projects, post_project};
#[cfg(test)]
use self::projects::{list_projects_response, project_view, removal_refusal};
pub use self::tasks::{history_for_task, reattach_input};
pub(crate) use self::tasks::{NewTask, create_task, history_location, prepare_task, quickdev_key};
use self::tasks::{PostNote, list_tasks, post_task};
#[cfg(test)]
use self::tasks::{ListQuery, choose_workflow, create_worktrees, creation_refusal, empty_desc_refusal, task_roles};
pub use self::task_view::{approval_view, waiting_for};
pub(crate) use self::task_view::{MODEL_CHAIN_KEY, red_after_landing, said_by_the_run};
use self::task_view::{RowView, get_activities, get_task, open_wait, post_note, said_by_run, task_view, task_view_acts_with_prs};
#[cfg(test)]
pub(crate) use self::task_view::{decision_from_activities, live_round, worktree_state};
#[cfg(test)]
use self::task_view::{row_view, stopped_cause, waiting_round};
use self::bots::{BotQuery, get_bot, list_bots, patch_bot, post_bot, post_bot_goal};
#[cfg(test)]
pub(crate) use self::bots::{change_goal};
#[cfg(test)]
use self::bots::{BOT_WORK_TTL, PostBot, bot_view, bot_view_with_work, bot_work, bot_work_value, default_bot_role, new_bot};
pub(crate) use self::merges::{fix_tasks_of, merge_candidate, merge_description_of, merge_owner_line, merge_rebase_resolved, merge_tickets_on, open_merge, open_merge_ticket_plan};
use self::merges::{get_merge, list_merges, merge_branches, merge_load_at, post_merge};
#[cfg(test)]
pub(crate) use self::merges::{branch_is_ahead, merge_candidates, merge_load, merge_rule, merge_tickets_for_branch, merge_tickets_open};
#[cfg(test)]
use self::merges::{landing_reds, merge_view};
pub(crate) use self::agent_tasks::{bot_name_refusal, handed_back_line, land_wait_step, list_tasks_as_session, open_task_as_session, open_task_as_session_jira, show_task_as_session, task_reason};
use self::agent_tasks::{agent_get_task, agent_list_tasks, agent_post_task, agent_unknown_endpoint};
#[cfg(test)]
pub(crate) use self::agent_tasks::{session_task_identity};
#[cfg(test)]
use self::agent_tasks::{session_task_row, session_task_view, task_detail};
pub(crate) use self::stop_cancel::{cancel_as, write_stop_marker};
use self::stop_cancel::{cancel_task, stop_task};
#[cfg(test)]
use self::stop_cancel::{close_after_cancel, landed_changes, stop_round, stop_round_for_cancel, stops_a_round};
pub(crate) use self::decisions::{approve_as, bot_sign_refusal, continue_as, continue_refusal};
use self::decisions::{approve_task, continue_task, reject_task};
#[cfg(test)]
pub(crate) use self::decisions::{decision_refusal};
#[cfg(test)]
use self::decisions::{approval_in_progress, decision_precheck, not_waiting_refusal, red_items};
use self::reopen::{reopen_task};
#[cfg(test)]
use self::reopen::{record_reopen, reopen_plan};
pub(crate) use self::ownership::{OwnerChange, apply_owner_change, hand_back_plan, hand_over_takes_the_slot, merge_ticket_branch, owner_change_plan};
use self::ownership::{patch_task};
#[cfg(test)]
use self::ownership::{announce_owner_change, owner_asked};
pub(crate) use self::queue::{front_as};
use self::queue::front_task;
use self::diff::{get_diff};
use self::models::{gateway_catalog, list_gateway_models, model_ids, models_available};
use self::reports::{gateway_health_report, gateway_latency_report, gateway_usage_report};
pub use self::sessions::{start_session_round, start_session_round_as};
pub use self::sink::SessionSink;
use self::settings::{get_settings, patch_settings};
use self::sessions::{change_session, delete_attachment, delete_session, end_session, get_attachment, get_session, list_sessions, load_session, post_attachment, post_message, post_session, reopen_session, session_project, stop_session};
#[cfg(test)]
pub(crate) use self::sessions::{round_input};
#[cfg(test)]
use self::sessions::{PostMessage, SessionPageQuery, SessionsQuery, attachments_view};
use self::session_queue::{delete_queued, delete_queue, get_queue, patch_queued, patch_queue, post_queued_send, post_queue};
use self::subscriptions::{delete_subscription, list_subscriptions, post_subscription};
use self::files::{get_file, get_picture, list_files, project_knowledge, project_status};
#[cfg(test)]
use self::files::{root_path};
use self::events::{events};

#[cfg(test)]
mod tests;
