//! The session's task tools: `open_task`, `list_tasks` and `show_task`. They call the
//! control plane in process, with the session's identity (`created_by = session:<id>`),
//! through the same creation and listing functions the HTTP endpoints use. No task command,
//! no file and no session token are involved.
//!
//! The same module holds the session's other control-plane tools: the subscription tools a bot
//! schedules itself with, and `bot_action`, the conversational controls a person drives a bot
//! with (261205-t0so).
#![allow(unreachable_pub)]
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use rpi_agent::{AgentError, AgentTool, AgentToolResult, ToolResultPartial};
use rpi_ai::types::{Schema, Tool};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::api::{ApiFault, ApiState};
use crate::project::LoadedProject;
use crate::store::{SessionRow, TaskRow};

/// The task operations a tool may call. Production uses [`ControlTasks`]; tests can supply
/// a recording double and exercise the tool surface without a Temporal client.
#[async_trait]
pub trait TaskApi: Send + Sync {
    async fn open(&self, title: &str, description: &str, workflow: Option<&str>, repos: Vec<String>) -> Result<Value, ApiFault>;
    async fn open_with_jira(&self, title: &str, description: &str, workflow: Option<&str>, repos: Vec<String>, _jira: Option<String>) -> Result<Value, ApiFault> {
        self.open(title, description, workflow, repos).await
    }
    async fn set_jira(&self, _id: &str, _jira: &str) -> Result<Value, ApiFault> {
        Err(ApiFault::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "task-refused", "task_jira is not available for this session".to_owned()))
    }
    async fn list(&self, limit: usize) -> Result<Value, ApiFault>;
    async fn show(&self, id: &str) -> Result<Value, ApiFault>;
}

/// The control plane itself, with the session whose identity the calls carry.
#[derive(Clone)]
pub struct ControlTasks {
    api: Arc<ApiState>,
    session: SessionRow,
}

#[async_trait]
impl TaskApi for ControlTasks {
    async fn open(&self, title: &str, description: &str, workflow: Option<&str>, repos: Vec<String>) -> Result<Value, ApiFault> {
        crate::api::open_task_as_session(&self.api, &self.session, title, description, workflow, repos).await
    }

    async fn open_with_jira(&self, title: &str, description: &str, workflow: Option<&str>, repos: Vec<String>, jira: Option<String>) -> Result<Value, ApiFault> {
        crate::api::open_task_as_session_jira(&self.api, &self.session, title, description, workflow, repos, jira).await
    }

    async fn set_jira(&self, id: &str, jira: &str) -> Result<Value, ApiFault> {
        let clean = crate::pr_tracking::validate_jira(jira).map_err(|e| ApiFault::new(axum::http::StatusCode::BAD_REQUEST, "task-refused", e))?;
        let t = self.api.store.task(id).map_err(|e| ApiFault::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()))?.ok_or_else(|| ApiFault::new(axum::http::StatusCode::NOT_FOUND, "task-not-found", format!("task {id:?} does not exist")))?;
        if t.project != self.session.project {
            return Err(ApiFault::new(axum::http::StatusCode::FORBIDDEN, "task-in-another-project", format!("task {id} belongs to another project")));
        }
        crate::pr_tracking::apply_task_jira_change(&self.api.store, id, clean).map_err(|e| ApiFault::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "store", format!("{e:#}")))
    }

    async fn list(&self, limit: usize) -> Result<Value, ApiFault> {
        crate::api::list_tasks_as_session(&self.api, &self.session, limit).await
    }

    async fn show(&self, id: &str) -> Result<Value, ApiFault> {
        crate::api::show_task_as_session(&self.api, &self.session, id).await
    }
}

/// The session-bound task API handed to the agent's tools.
#[derive(Clone)]
pub struct SessionToolContext {
    pub tasks: Arc<dyn TaskApi>,
}

impl SessionToolContext {
    pub fn control(api: Arc<ApiState>, session: SessionRow) -> Self {
        Self { tasks: Arc::new(ControlTasks { api, session }) }
    }
}

fn tool(name: &str, description: &str, parameters: Value) -> Tool {
    Tool {
        name: name.into(),
        description: description.into(),
        parameters: Schema::new(parameters),
        constrained_sampling: None,
    }
}

fn result(value: Value) -> AgentToolResult {
    let text = serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
    AgentToolResult {
        content: vec![rpi_agent::TextContentOrImage::text(text)],
        details: value,
        usage: None,
        added_tool_names: Vec::new(),
        terminate: false,
    }
}

fn refusal(fault: ApiFault) -> AgentError {
    AgentError::tool(format!("{}: {}", fault.code, fault.message))
}

#[derive(Deserialize)]
struct OpenTaskArgs {
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    workflow: Option<String>,
    #[serde(default)]
    repos: Vec<String>,
    #[serde(default)]
    jira: Option<String>,
}

struct OpenTask {
    schema: Tool,
    tasks: Arc<dyn TaskApi>,
}

#[async_trait]
impl AgentTool for OpenTask {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "open_task"
    }
    async fn execute(
        &self,
        _id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let args: OpenTaskArgs = serde_json::from_value(params).map_err(|e| AgentError::tool(format!("open_task arguments do not match the schema: {e}")))?;
        let value = self.tasks.open_with_jira(&args.title, &args.description, args.workflow.as_deref(), args.repos, args.jira).await.map_err(refusal)?;
        Ok(result(value))
    }
}

#[derive(Deserialize, Default)]
struct ListTasksArgs {
    #[serde(default)]
    limit: Option<usize>,
}

struct ListTasks {
    schema: Tool,
    tasks: Arc<dyn TaskApi>,
}

#[async_trait]
impl AgentTool for ListTasks {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "list_tasks"
    }
    async fn execute(
        &self,
        _id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let args: ListTasksArgs = serde_json::from_value(params).map_err(|e| AgentError::tool(format!("list_tasks arguments do not match the schema: {e}")))?;
        let value = self.tasks.list(args.limit.unwrap_or(100).min(1000)).await.map_err(refusal)?;
        Ok(result(value))
    }
}

#[derive(Deserialize)]
struct ShowTaskArgs {
    id: String,
}

struct ShowTask {
    schema: Tool,
    tasks: Arc<dyn TaskApi>,
}

#[async_trait]
impl AgentTool for ShowTask {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "show_task"
    }
    async fn execute(
        &self,
        _id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let args: ShowTaskArgs = serde_json::from_value(params).map_err(|e| AgentError::tool(format!("show_task arguments do not match the schema: {e}")))?;
        let value = self.tasks.show(&args.id).await.map_err(refusal)?;
        Ok(result(value))
    }
}

/// The three task tools, bound to this session.
pub fn task_tools(ctx: SessionToolContext) -> Vec<Arc<dyn AgentTool>> {
    let open_schema = tool(
        "open_task",
        "Open a tracked task for this project when the person asks for work to be done. Returns the task id and state. The description is the task's brief and must not be empty for the quickdev workflow. If the project defines several workflows, pass the workflow key. Pass repos only when the ticket is known to need them: the task opens its home repository (the project's first) and every id listed here; a round can open another later with repo_open. A small hand edit (docs, a prompt, a README — a change no verification would cover) needs no full round: edit the files in the workspace, then open the task with the `land-only` workflow and a title and description of what changed and why; the control plane commits the uncommitted changes in the declared repositories' main checkouts — for a bot onto `bot/<name>`, never onto the project's branch — closes the task with a record that no checks were run, and a bot goes on to open the merge ticket for its branch. Never commit on the project's branch from the shell (a main checkout's `.git` is read-only to a bot); anything with logic in it still goes through a quickdev task with its review and verifications.",
        json!({
            "type": "object",
            "properties": {
                "title": {"type": "string", "description": "A clear English title."},
                "description": {"type": "string", "description": "The task's brief: what to do, in clear English."},
                "workflow": {"type": ["string", "null"], "description": "The workflow key, when the project defines several."},
                "repos": {"type": "array", "items": {"type": "string"}, "description": "Repository ids the ticket pre-declares besides its home, in declaration order."},
                "jira": {"type": "string", "description": "Optional Jira key such as PROJ-123 to put in the pull request title; extracted from title or description when omitted."}
            },
            "required": ["title", "description"],
            "additionalProperties": false
        }),
    );
    let list_schema = tool(
        "list_tasks",
        "List this project's open tasks, newest first, with id, title, state and who opened each one.",
        json!({
            "type": "object",
            "properties": {"limit": {"type": ["integer", "null"], "minimum": 1, "maximum": 1000}},
            "additionalProperties": false
        }),
    );
    let show_schema = tool(
        "show_task",
        "Show one task of this project by id: state, close_state and the latest reason.",
        json!({
            "type": "object",
            "properties": {"id": {"type": "string", "description": "The task id."}},
            "required": ["id"],
            "additionalProperties": false
        }),
    );
    let jira_schema = tool(
        "task_jira",
        "Set or change the Jira key of one task (e.g. PROJ-123); pass an empty string to clear it. Updates open pull request titles without touching the rest of the title.",
        json!({
            "type": "object",
            "properties": {
                "task": {"type": "string", "description": "The task id."},
                "jira": {"type": "string", "description": "Jira key like PROJ-123, or empty string to clear."}
            },
            "required": ["task", "jira"],
            "additionalProperties": false
        }),
    );
    vec![
        Arc::new(OpenTask { schema: open_schema, tasks: ctx.tasks.clone() }),
        Arc::new(ListTasks { schema: list_schema, tasks: ctx.tasks.clone() }),
        Arc::new(ShowTask { schema: show_schema, tasks: ctx.tasks.clone() }),
        Arc::new(TaskJira { schema: jira_schema, tasks: ctx.tasks }),
    ]
}

struct TaskJira {
    schema: Tool,
    tasks: Arc<dyn TaskApi>,
}

#[async_trait]
impl AgentTool for TaskJira {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "task_jira"
    }
    async fn execute(&self, _id: &str, params: Value, _signal: CancellationToken, _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>) -> Result<AgentToolResult, AgentError> {
        let args: Value = params;
        let task = args.get("task").and_then(Value::as_str).unwrap_or("").trim().to_owned();
        let jira = args.get("jira").and_then(Value::as_str).unwrap_or("").to_owned();
        if task.is_empty() {
            return Err(AgentError::tool("task_jira needs a non-empty task id"));
        }
        let value = self.tasks.set_jira(&task, &jira).await.map_err(refusal)?;
        Ok(result(value))
    }
}

/// The subscription operations a session's tools may call. Production uses
/// [`ControlSubscriptions`]; the API and the scheduler share the same `subscriptions`
/// functions, so a refusal a person gets and a refusal the bot gets are the same sentence.
#[async_trait]
pub trait SubscriptionApi: Send + Sync {
    async fn subscribe(&self, source: Value, condition: Value, prompt: String, once: bool, expires_at: Option<String>) -> Result<Value, ApiFault>;
    async fn list(&self) -> Result<Value, ApiFault>;
    async fn unsubscribe(&self, id: &str) -> Result<Value, ApiFault>;
}

/// The control plane itself, with the session the tools belong to.
#[derive(Clone)]
pub struct ControlSubscriptions {
    api: Arc<ApiState>,
    session: SessionRow,
}

#[async_trait]
impl SubscriptionApi for ControlSubscriptions {
    async fn subscribe(&self, source: Value, condition: Value, prompt: String, once: bool, expires_at: Option<String>) -> Result<Value, ApiFault> {
        // A bot's tool carries the bot's name; a person's session carries `host`. The
        // authority rule in `subscriptions::create` refuses a bot naming another session.
        let created_by = self.session.bot_name.clone().unwrap_or_else(|| "host".into());
        let req = crate::subscriptions::CreateRequest { source, condition, prompt, created_by, expires_at, once };
        let (store, session) = (self.api.store.clone(), self.session.clone());
        let now = chrono::Utc::now();
        let made = store
            .blocking()
            .run(move |store| {
                let cfg = crate::subscriptions::config_for(store, &session.project);
                crate::subscriptions::create(store, &session, &cfg, now, req)
            })
            .await
            .map_err(|e| ApiFault::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()))?;
        made.map(|row| crate::subscriptions::view(&row))
            .map_err(|m| ApiFault::new(axum::http::StatusCode::BAD_REQUEST, "subscription-refused", m))
    }
    async fn list(&self) -> Result<Value, ApiFault> {
        let (store, session_id) = (self.api.store.clone(), self.session.id.clone());
        let rows = store
            .blocking()
            .run(move |store| store.subscriptions_of(&session_id))
            .await
            .map_err(|e| ApiFault::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()))?
            .map_err(|e| ApiFault::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()))?;
        Ok(json!(rows.iter().map(crate::subscriptions::view).collect::<Vec<_>>()))
    }
    async fn unsubscribe(&self, id: &str) -> Result<Value, ApiFault> {
        let (store, session_id, id) = (self.api.store.clone(), self.session.id.clone(), id.to_owned());
        store
            .blocking()
            .run(move |store| -> Result<Value, ApiFault> {
                let row = store.subscription(&id).map_err(|e| ApiFault::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()))?;
                let Some(row) = row else { return Err(ApiFault::new(axum::http::StatusCode::NOT_FOUND, "subscription-not-found", format!("subscription {id:?} does not exist"))) };
                if row.session_id != session_id {
                    return Err(ApiFault::new(axum::http::StatusCode::FORBIDDEN, "subscription-owned-by-another-session", format!("subscription {id:?} belongs to session {}", row.session_id)));
                }
                store.delete_subscription(&id).map_err(|e| ApiFault::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()))?;
                Ok(json!({"id": id, "removed": true}))
            })
            .await
            .map_err(|e| ApiFault::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()))?
    }
}

/// The session-bound subscription API handed to the agent's tools.
#[derive(Clone)]
pub struct SubscriptionToolContext {
    pub subs: Arc<dyn SubscriptionApi>,
}

impl SubscriptionToolContext {
    pub fn control(api: Arc<ApiState>, session: SessionRow) -> Self {
        Self { subs: Arc::new(ControlSubscriptions { api, session }) }
    }
}

#[derive(Deserialize)]
struct SubscribeArgs {
    source: String,
    condition: Value,
    prompt: String,
    #[serde(default)]
    once: bool,
    #[serde(default)]
    expires_at: Option<String>,
}

fn whole_number(given: &Value) -> Option<Value> {
    let from_float = |f: f64| {
        if !f.is_finite() || f.fract() != 0.0 {
            return None;
        }
        if f >= 0.0 && f <= u64::MAX as f64 {
            Some(Value::from(f as u64))
        } else if f < 0.0 && f >= i64::MIN as f64 {
            Some(Value::from(f as i64))
        } else {
            None
        }
    };
    match given {
        Value::Number(n) => n.as_u64().map(Value::from).or_else(|| n.as_i64().map(Value::from)).or_else(|| n.as_f64().and_then(from_float)),
        Value::String(s) => {
            let s = s.trim();
            s.parse::<u64>().ok().map(Value::from).or_else(|| s.parse::<i64>().ok().map(Value::from)).or_else(|| s.parse::<f64>().ok().and_then(from_float))
        }
        _ => None,
    }
}

fn whole_time_numbers(source: &str, condition: Value) -> Result<Value, ApiFault> {
    if source != "time" {
        return Ok(condition);
    }
    let Some(map) = condition.as_object() else {
        return Ok(condition);
    };
    let mut whole: Vec<(&str, Value)> = Vec::new();
    for field in ["seconds", "hour", "minute"] {
        let Some(given) = map.get(field) else { continue };
        let Some(number) = whole_number(given) else {
            return Err(ApiFault::new(
                axum::http::StatusCode::BAD_REQUEST,
                "subscription-refused",
                format!("`{field}` must be a whole number, as a number: the call sent {given}"),
            ));
        };
        whole.push((field, number));
    }
    let mut condition = condition;
    for (field, number) in whole {
        condition[field] = number;
    }
    Ok(condition)
}

struct Subscribe {
    schema: Tool,
    subs: Arc<dyn SubscriptionApi>,
}

#[async_trait]
impl AgentTool for Subscribe {
    fn schema(&self) -> &Tool { &self.schema }
    fn label(&self) -> &str { "subscribe" }
    fn prepare_arguments(&self, args: Value) -> Result<Value, AgentError> {
        let source = args.get("source").and_then(Value::as_str).unwrap_or_default().to_owned();
        let Some(condition) = args.get("condition").cloned() else { return Ok(args) };
        let mut args = args;
        args["condition"] = whole_time_numbers(&source, condition).map_err(refusal)?;
        Ok(args)
    }
    async fn execute(&self, _id: &str, params: Value, _signal: CancellationToken, _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>) -> Result<AgentToolResult, AgentError> {
        let args: SubscribeArgs = serde_json::from_value(params).map_err(|e| AgentError::tool(format!("subscribe arguments do not match the schema: {e}")))?;
        let condition = whole_time_numbers(&args.source, args.condition).map_err(refusal)?;
        let source = json!({ "kind": args.source });
        let value = self.subs.subscribe(source, condition, args.prompt, args.once, args.expires_at).await.map_err(refusal)?;
        Ok(result(value))
    }
}

struct ListSubscriptions {
    schema: Tool,
    subs: Arc<dyn SubscriptionApi>,
}

#[async_trait]
impl AgentTool for ListSubscriptions {
    fn schema(&self) -> &Tool { &self.schema }
    fn label(&self) -> &str { "list_subscriptions" }
    async fn execute(&self, _id: &str, _params: Value, _signal: CancellationToken, _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>) -> Result<AgentToolResult, AgentError> {
        let value = self.subs.list().await.map_err(refusal)?;
        Ok(result(value))
    }
}

#[derive(Deserialize)]
struct UnsubscribeArgs {
    id: String,
}

struct Unsubscribe {
    schema: Tool,
    subs: Arc<dyn SubscriptionApi>,
}

#[async_trait]
impl AgentTool for Unsubscribe {
    fn schema(&self) -> &Tool { &self.schema }
    fn label(&self) -> &str { "unsubscribe" }
    async fn execute(&self, _id: &str, params: Value, _signal: CancellationToken, _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>) -> Result<AgentToolResult, AgentError> {
        let args: UnsubscribeArgs = serde_json::from_value(params).map_err(|e| AgentError::tool(format!("unsubscribe arguments do not match the schema: {e}")))?;
        let value = self.subs.unsubscribe(&args.id).await.map_err(refusal)?;
        Ok(result(value))
    }
}

/// The subscription tools, bound to this session. They are how a bot schedules itself; the
/// authority rule (own session only, no faster than the floor) is in the control function.
pub fn subscription_tools(ctx: SubscriptionToolContext) -> Vec<Arc<dyn AgentTool>> {
    let subscribe_schema = tool(
        "subscribe",
        "Wake this session when a time comes or a task event happens. A subscription is source + condition + one prompt. A bot may subscribe only its own session and may not fire faster than the project allows. A bot session already gets default landed and verification_red notifications (owned_only) for its own tasks and can add or remove others with subscribe and unsubscribe.",
        json!({
            "type": "object",
            "properties": {
                "source": {"type": "string", "enum": ["time", "task"]},
                "condition": {
                    "type": "object",
                    "description": "time: {mode: delay|interval|daily, seconds|hour+minute}; task: {event: waiting|verification_red|landed, owned_only?}",
                    "properties": {
                        "seconds": {"type": "integer", "description": "delay and interval: the whole number of seconds, as a number."},
                        "hour": {"type": "integer", "description": "daily: the hour of the day, 0 to 23, as a number."},
                        "minute": {"type": "integer", "description": "daily: the minute of the hour, 0 to 59, as a number."}
                    }
                },
                "prompt": {"type": "string", "description": "The one line the waking round gets."},
                "once": {"type": "boolean"},
                "expires_at": {"type": ["string", "null"], "description": "RFC 3339; omitted uses the project's lifetime."}
            },
            "required": ["source", "condition", "prompt"],
            "additionalProperties": false
        }),
    );
    let list_schema = tool(
        "list_subscriptions",
        "List this session's subscriptions with their source, condition, prompt, expiry and next due time.",
        json!({"type": "object", "properties": {}, "additionalProperties": false}),
    );
    let unsubscribe_schema = tool(
        "unsubscribe",
        "Remove one of this session's subscriptions by id.",
        json!({"type": "object", "properties": {"id": {"type": "string"}}, "required": ["id"], "additionalProperties": false}),
    );
    vec![
        Arc::new(Subscribe { schema: subscribe_schema, subs: ctx.subs.clone() }),
        Arc::new(ListSubscriptions { schema: list_schema, subs: ctx.subs.clone() }),
        Arc::new(Unsubscribe { schema: unsubscribe_schema, subs: ctx.subs }),
    ]
}

// ---- bot_action: the conversational controls (261205-t0so) --------------------
//
// The design's "怎么指挥它：和它说话" (knowledge/design/bots-v0.md): a person tells the bot
// "make this the goal", "take these tasks over", "give it back", "land this", and the bot
// does it instead of needing a button. One tool, `bot_action`, with four actions. Two rules
// hold it, each in one place:
//
//   - the authority rule (`RoundStarter::relay`): a round may relay a person's authority only
//     when a person's message started it; a round the bot woke itself with may not;
//   - the boundary table (`bot_action_plan`): what each action may touch, refused by name.
//
// Each action then goes through the call the HTTP path uses (`subscriptions::set_goal`,
// `owner_change_plan` + `apply_owner_change`, `create_task`), so a bot's action and a person's
// button write the same record, and `BotActionToolContext::record` writes the one system line
// in the bot's own session that says who authorized it and what happened. An instruction the
// bot does not act on is refused before any of that and leaves nothing behind.

/// Who started the round a `bot_action` runs in. The control plane sets it where it builds the
/// turn: `Person` in `POST /v1/sessions/{id}/messages`, `Itself` in the scheduler's wake-up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoundStarter {
    /// A person's message.
    Person,
    /// The bot woke itself: a subscription's wake-up, a round it scheduled.
    Itself,
}

impl RoundStarter {
    /// The refusal's words, verbatim.
    pub const NOT_STARTED_BY_A_PERSON: &'static str = "this round was not started by a person; ask one";

    pub fn of_source(source: Option<&serde_json::Value>) -> RoundStarter {
        match source.and_then(|s| s.get("kind")).and_then(serde_json::Value::as_str) {
            Some("time" | "task") => RoundStarter::Itself,
            _ => RoundStarter::Person,
        }
    }

    /// The one place that decides whether this round may act on a person's word (261205-t0so).
    ///
    /// A round relays a person's authority only when a person's message started it. A round
    /// the bot woke itself with (a subscription wake-up, a self-scheduled round) carries the
    /// bot's own and is refused by name. The rule is mechanical: it reads who started the round,
    /// never the person's words — nobody matches what was said against the action. It is
    /// attribution, not authentication (the spec says so, `knowledge/specs/bots.md`): the
    /// control plane knows which round a person's message started, not what was said in it, so
    /// the record names the person who started the round and the bot that relayed it.
    pub fn relay(&self, action: &str, bot: &str) -> Result<&'static str, ApiFault> {
        match self {
            RoundStarter::Person => Ok("host"),
            RoundStarter::Itself => Err(ApiFault::new(
                axum::http::StatusCode::FORBIDDEN,
                "bot-action-needs-a-person",
                format!(
                    "{action} refused for bot {bot}: {}. A bot relays a person's word only in a round a person's message started; a wake-up round the bot scheduled is its own doing, and nothing it asks for here is done. This rule is attribution, not authentication: it says who started the round, never what was said in it.",
                    Self::NOT_STARTED_BY_A_PERSON
                ),
            )),
        }
    }
}

/// The arguments of one `bot_action` call, after the union's shape was checked: one action
/// with only its own fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BotActionArgs {
    SetGoal { goal: String },
    TakeTask { task: String },
    GiveTaskBack { task: String },
    Land { title: String, description: String, workflow: Option<String> },
    Approve { task: String },
    HandOver { task: String, reason: String },
    Continue { task: String },
    ResolveRebase { task: String },
    Cancel { task: String },
    Front { task: String },
    OpenMergeTicket { jira: Option<String> },
}

fn is_own(action: &str) -> bool {
    matches!(action, "approve" | "cancel" | "front" | "hand_over" | "continue" | "resolve_rebase" | "open_merge_ticket")
}

fn shape_refused(message: impl Into<String>) -> ApiFault {
    ApiFault::new(axum::http::StatusCode::BAD_REQUEST, "bot-action-refused", message)
}

impl BotActionArgs {
    pub const ACTIONS: [&'static str; 11] = ["set_goal", "take_task", "give_task_back", "land", "approve", "hand_over", "cancel", "continue", "resolve_rebase", "front", "open_merge_ticket"];

    /// The fields an action takes: its name, whether it is required, and what it is.
    fn fields(action: &str) -> &'static [(&'static str, bool, &'static str)] {
        match action {
            "set_goal" => &[("goal", true, "the one-line goal; an empty string clears it")],
            "take_task" => &[("task", true, "the id of the open task the person hands over")],
            "give_task_back" => &[("task", true, "the id of the task the person takes back")],
            "approve" => &[("task", true, "the id of the task this bot signs")],
            "cancel" => &[("task", true, "the id of this bot's own open task to close canceled")],
            "continue" => &[("task", true, "the id of this bot's own task whose stopped round continues")],
            "resolve_rebase" => &[("task", true, "the id of this bot's own task whose conflicted rebase is finished")],
            "front" => &[("task", true, "the id of this bot's own task waiting in a queue, to move to the front of its line")],
            "open_merge_ticket" => &[("jira", false, "optional Jira key override for the merge ticket and its batch pull request titles; by default inherited from the most recently landed batch member that has one")],
            "hand_over" => &[
                ("task", true, "the id of the task this bot gives back"),
                ("reason", true, "one line of why the task is a person's now; the person reads it where the task waits"),
            ],
            "land" => &[
                ("title", true, "the landing's title, written from the diff"),
                ("description", true, "what the diff does, written from it"),
                ("workflow", false, "the key of the project's land-only workflow, when the project declares it under a key of its own"),
            ],
            _ => &[],
        }
    }

    /// The actions a field belongs to.
    fn owners_of(field: &str) -> Vec<&'static str> {
        Self::ACTIONS.iter().copied().filter(|a| Self::fields(a).iter().any(|(n, _, _)| *n == field)).collect()
    }

    pub fn action(&self) -> &'static str {
        match self {
            BotActionArgs::SetGoal { .. } => "set_goal",
            BotActionArgs::TakeTask { .. } => "take_task",
            BotActionArgs::GiveTaskBack { .. } => "give_task_back",
            BotActionArgs::Land { .. } => "land",
            BotActionArgs::Approve { .. } => "approve",
            BotActionArgs::HandOver { .. } => "hand_over",
            BotActionArgs::Continue { .. } => "continue",
            BotActionArgs::ResolveRebase { .. } => "resolve_rebase",
            BotActionArgs::Cancel { .. } => "cancel",
            BotActionArgs::Front { .. } => "front",
            BotActionArgs::OpenMergeTicket { .. } => "open_merge_ticket",
        }
    }

    /// The union checked in words, before anything is done. A field that does not belong to the
    /// chosen action, a missing required field, a field that is not a string, or an unknown
    /// action is refused with the action named, so the model is told exactly what was wrong.
    /// The schema says the same thing; this runs first (`prepare_arguments`), because a
    /// `oneOf` error from the loop's validator names neither the action nor the field.
    pub fn parse(params: &Value) -> Result<Self, ApiFault> {
        let Some(map) = params.as_object() else {
            return Err(shape_refused(format!("the arguments must be an object with an `action`; the actions are {}", Self::ACTIONS.join(", "))));
        };
        let action = match map.get("action") {
            Some(Value::String(a)) => a.trim().to_owned(),
            None | Some(Value::Null) => return Err(shape_refused(format!("`action` is required; the actions are {}", Self::ACTIONS.join(", ")))),
            Some(_) => return Err(shape_refused(format!("`action` must be a string; the actions are {}", Self::ACTIONS.join(", ")))),
        };
        if action.is_empty() {
            return Err(shape_refused(format!("`action` is required; the actions are {}", Self::ACTIONS.join(", "))));
        }
        if !Self::ACTIONS.contains(&action.as_str()) {
            return Err(shape_refused(format!("unknown action {action:?}; the actions are {}", Self::ACTIONS.join(", "))));
        }
        let fields = Self::fields(&action);
        for key in map.keys().filter(|k| k.as_str() != "action") {
            if fields.iter().any(|(n, _, _)| n == key) {
                continue;
            }
            let mut said = format!("`{key}` does not belong to {action}");
            match Self::owners_of(key).as_slice() {
                [] => {}
                [one] => said.push_str(&format!("; `{key}` is for {one}")),
                many => said.push_str(&format!("; `{key}` is for {}", many.join(" and "))),
            }
            if action == "set_goal" {
                said.push_str("; set_goal changes this bot's own goal, whose name is the session's and never a parameter");
            }
            return Err(shape_refused(said));
        }
        let mut given: Vec<(&'static str, Option<String>)> = Vec::new();
        for (name, required, what) in fields {
            let value = match map.get(*name) {
                Some(Value::String(s)) => Some(s.clone()),
                None | Some(Value::Null) if !*required => None,
                None | Some(Value::Null) => return Err(shape_refused(format!("{action} needs `{name}`: {what}"))),
                Some(_) => return Err(shape_refused(format!("`{name}` of {action} must be a string: {what}"))),
            };
            given.push((name, value));
        }
        let text = |name: &str| given.iter().find(|(n, _)| *n == name).and_then(|(_, v)| v.clone());
        Ok(match action.as_str() {
            "set_goal" => BotActionArgs::SetGoal { goal: text("goal").unwrap_or_default() },
            "take_task" | "give_task_back" | "approve" | "cancel" | "front" | "hand_over" | "continue" | "resolve_rebase" => {
                let task = text("task").unwrap_or_default().trim().to_owned();
                if task.is_empty() {
                    return Err(shape_refused(format!("{action} needs `task`: the id of the task, not an empty one")));
                }
                if action == "hand_over" {
                    let reason = text("reason").unwrap_or_default().trim().to_owned();
                    if reason.is_empty() {
                        return Err(shape_refused("hand_over needs `reason`: one line of why, not an empty one".to_owned()));
                    }
                    return Ok(BotActionArgs::HandOver { task, reason });
                }
                match action.as_str() {
                    "take_task" => BotActionArgs::TakeTask { task },
                    "approve" => BotActionArgs::Approve { task },
                    "continue" => BotActionArgs::Continue { task },
                    "resolve_rebase" => BotActionArgs::ResolveRebase { task },
                    "cancel" => BotActionArgs::Cancel { task },
                    "front" => BotActionArgs::Front { task },
                    _ => BotActionArgs::GiveTaskBack { task },
                }
            }
            "land" => BotActionArgs::Land {
                title: text("title").unwrap_or_default(),
                description: text("description").unwrap_or_default(),
                workflow: text("workflow").map(|w| w.trim().to_owned()).filter(|w| !w.is_empty()),
            },
            "open_merge_ticket" => BotActionArgs::OpenMergeTicket { jira: text("jira").map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()) },
            _ => return Err(shape_refused(format!("unknown action {action:?}; the actions are {}", Self::ACTIONS.join(", ")))),
        })
    }
}

/// What a `bot_action` will do once the boundary table allowed it.
#[derive(Debug, Clone)]
pub(crate) enum BotActionPlan {
    SetGoal { goal: String },
    /// The task is already the bot's: nothing changes, nothing is written, nobody is told.
    AlreadyOwns(TaskRow),
    ChangeOwner { change: crate::api::OwnerChange },
    Approve { task: String },
    Land(crate::api::NewTask),
    Continue { task: String },
    Cancel { task: String },
    Front { task: String },
    ResolveRebase { task: String, pending: Vec<rebase::PendingRebase>, merge: bool },
    OpenMergeTicket { project: String, owner: String, jira: Option<String> },
}

fn own_task(store: &crate::store::Store, session: &SessionRow, action: &str, id: &str, bot: &str) -> Result<TaskRow, ApiFault> {
    let t = own_project_task(store, session, action, id, bot)?;
    if let Some(c) = &t.close_state {
        return Err(ApiFault::new(axum::http::StatusCode::CONFLICT, "task-closed", format!("{action} refused: task {} is already closed ({c})", t.id)));
    }
    if t.workflow == crate::types::MERGE_WORKFLOW_NAME {
        return match crate::api::merge_ticket_refusal(bot, t.owner.as_deref(), &t.id, action) {
            Some(fault) => Err(ApiFault::new(fault.status, fault.code, format!("{action} refused: {}", fault.message))),
            None => Ok(t),
        };
    }
    match t.owner.as_deref() {
        Some(owner) if owner == bot => Ok(t),
        Some(other) => Err(ApiFault::new(
            axum::http::StatusCode::FORBIDDEN,
            "task-owned-by-another-bot",
            format!("{action} refused: task {} is owned by bot {other}: the owner is {other}; a bot acts only on its own tasks", t.id),
        )),
        None => Err(ApiFault::new(
            axum::http::StatusCode::FORBIDDEN,
            "task-owned-by-nobody",
            format!("{action} refused: task {} is a person's task: the owner is nobody; a bot acts only on its own tasks", t.id),
        )),
    }
}

fn own_merge_ticket(t: &TaskRow, bot: &str, action: &str) -> Result<TaskRow, ApiFault> {
    if let Some(c) = &t.close_state {
        return Err(ApiFault::new(axum::http::StatusCode::CONFLICT, "task-closed", format!("{action} refused: merge ticket {} is already closed ({c})", t.id)));
    }
    let own = crate::types::bot_branch(bot);
    let sources: Vec<&str> = t.worktrees.as_array().map(|a| a.iter().filter_map(|w| w.get("merge_source").and_then(Value::as_str)).collect()).unwrap_or_default();
    match sources.iter().copied().find(|s| *s != own) {
        None if !sources.is_empty() => Ok(t.clone()),
        Some(other) => Err(ApiFault::new(
            axum::http::StatusCode::FORBIDDEN,
            "merge-ticket-owned-by-another-bot",
            format!("{action} refused: merge ticket {} is for the branch {other}; bot {bot} finishes only the rebase of a merge ticket for its own branch ({own})", t.id),
        )),
        _ => Err(ApiFault::new(
            axum::http::StatusCode::FORBIDDEN,
            "merge-ticket-needs-a-person",
            format!("{action} refused: merge ticket {} names no bot branch; a person finishes its rebase", t.id),
        )),
    }
}

/// The bot a `bot_action` acts for: this session's own name, never a parameter.
fn bot_name_of(session: &SessionRow) -> Result<&str, ApiFault> {
    match (session.kind.as_str(), session.bot_name.as_deref()) {
        ("bot", Some(name)) => Ok(name),
        _ => Err(ApiFault::new(
            axum::http::StatusCode::FORBIDDEN,
            "bot-action-not-a-bot",
            format!("bot_action is a bot's tool; session {} is not a bot session, so it has no goal, no tasks and no landing of its own", session.id),
        )),
    }
}

/// The task an action names, if it is one of the bot's own project's. A task of another
/// project is refused by name: a bot never touches another project's tasks.
fn own_project_task(store: &crate::store::Store, session: &SessionRow, action: &str, id: &str, bot: &str) -> Result<TaskRow, ApiFault> {
    let Some(t) = store.task(id).ok().flatten() else {
        return Err(ApiFault::new(axum::http::StatusCode::NOT_FOUND, "task-not-found", format!("task {id:?} does not exist in project {:?}", session.project)));
    };
    if t.project != session.project {
        return Err(ApiFault::new(
            axum::http::StatusCode::FORBIDDEN,
            "task-in-another-project",
            format!("{action} refused: task {} belongs to project {:?}; bot {bot} is a bot of project {:?} and never touches another project's tasks", t.id, t.project, session.project),
        ));
    }
    Ok(t)
}

/// The bot's own project, loaded, with the named refusals.
fn loaded_project_of(store: &crate::store::Store, session: &SessionRow, action: &str) -> Result<LoadedProject, ApiFault> {
    let Some(p) = store.project(&session.project).ok().flatten() else {
        return Err(ApiFault::new(axum::http::StatusCode::NOT_FOUND, "project-not-found", format!("{action} refused: project {:?} is not registered", session.project)));
    };
    crate::project::load_workspace(Path::new(&p.workspace))
        .map_err(|r| ApiFault::new(axum::http::StatusCode::BAD_REQUEST, "project-refused", format!("{action} refused: the project file can no longer be loaded: {r}")))
}

/// The key of the project's `land-only` workflow: the one asked for, when it is one; else the
/// only one the project declares. `land` opens a land-only task and nothing else.
pub(crate) fn land_only_key(loaded: &LoadedProject, asked: Option<&str>) -> Result<String, ApiFault> {
    let is_land_only = |k: &str| loaded.project.workflows.get(k).is_some_and(|w| w.definition == "builtin.land-only");
    // A blank is no key: the project's own land-only workflow is used.
    if let Some(k) = asked.map(str::trim).filter(|k| !k.is_empty()) {
        return if is_land_only(k) {
            Ok(k.to_owned())
        } else {
            Err(ApiFault::new(axum::http::StatusCode::BAD_REQUEST, "bot-action-refused", format!("land refused: workflow {k:?} is not this project's land-only workflow; land opens a land-only task only")))
        };
    }
    let mut keys: Vec<String> = loaded.project.workflows.iter().filter(|(_, w)| w.definition == "builtin.land-only").map(|(k, _)| k.clone()).collect();
    match keys.len() {
        1 => Ok(keys.remove(0)),
        0 => Err(ApiFault::new(axum::http::StatusCode::CONFLICT, "no-land-only-workflow", format!("land refused: project {:?} declares no land-only workflow, so there is nothing to open", loaded.name))),
        _ => Err(ApiFault::new(
            axum::http::StatusCode::BAD_REQUEST,
            "bot-action-refused",
            format!("land refused: project {:?} declares several land-only workflows ({}); name one in `workflow`", loaded.name, keys.join(", ")),
        )),
    }
}

enum PlanStep {
    Done(BotActionPlan),
    Continue { task: TaskRow, bot: String },
}

/// The boundary table, enforced in this one place and refused by name (261205-t0so):
///
/// | action | may touch | never |
/// |---|---|---|
/// | `set_goal` | the calling bot's own goal (its name is the session's) | another bot's goal, a budget, a role, a permission |
/// | `take_task` | an open task of the calling bot's own project | a merge ticket, a closed task, another bot's task, another project |
/// | `land` | the bot's own project, through its land-only workflow | another project, any other workflow |
///
/// The state rules a task has regardless of who asks (closed, a merge ticket, a `land-only`
/// task handed to a bot) are the person's own: `owner_change_plan` refuses them with the same
/// words the HTTP endpoint answers. `by` is who authorizes the action — the person who started
/// the round (`RoundStarter::relay`), so the record is the person's.
pub(crate) async fn bot_action_plan(
    store: &crate::store::Store,
    session: &SessionRow,
    by: &str,
    args: &BotActionArgs,
    continuing: &dyn TaskContinuing,
) -> Result<BotActionPlan, ApiFault> {
    let (plan_store, plan_session, plan_by, plan_args) = (store.clone(), session.clone(), by.to_owned(), args.clone());
    let step = plan_store
        .blocking()
        .run(move |store| bot_action_plan_now(store, &plan_session, &plan_by, &plan_args))
        .await
        .map_err(|e| ApiFault::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()))??;
    let (task, bot) = match step {
        PlanStep::Done(plan) => return Ok(plan),
        PlanStep::Continue { task, bot } => (task, bot),
    };
    let run_says = continuing.run_says(&task).await;
    let (decide_store, task_id) = (plan_store.clone(), task.id.clone());
    decide_store
        .blocking()
        .run(move |store| crate::api::continue_refusal(store, &task_id, &bot, run_says))
        .await
        .map_err(|e| ApiFault::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()))??;
    Ok(BotActionPlan::Continue { task: task.id })
}

fn bot_action_plan_now(
    store: &crate::store::Store,
    session: &SessionRow,
    by: &str,
    args: &BotActionArgs,
) -> Result<PlanStep, ApiFault> {
    let bot = bot_name_of(session)?;
    match args {
        BotActionArgs::SetGoal { goal } => Ok(PlanStep::Done(BotActionPlan::SetGoal { goal: goal.clone() })),
        BotActionArgs::TakeTask { task } => {
            let t = own_project_task(store, session, "take_task", task, bot)?;
            if let Some(other) = t.owner.as_deref().filter(|o| *o != bot) {
                return Err(ApiFault::new(
                    axum::http::StatusCode::FORBIDDEN,
                    "task-owned-by-another-bot",
                    format!("take_task refused: task {} is owned by bot {other}; bot {bot} never takes over another bot's task", t.id),
                ));
            }
            let loaded = loaded_project_of(store, session, "take_task")?;
            match crate::api::owner_change_plan(store, &loaded, &t.id, by, Some(bot.to_owned()))? {
                Some(change) => Ok(PlanStep::Done(BotActionPlan::ChangeOwner { change })),
                None => Ok(PlanStep::Done(BotActionPlan::AlreadyOwns(t))),
            }
        }
        BotActionArgs::GiveTaskBack { task } => {
            let t = own_project_task(store, session, "give_task_back", task, bot)?;
            match t.owner.as_deref() {
                Some(owner) if owner == bot => {}
                Some(other) => {
                    return Err(ApiFault::new(
                        axum::http::StatusCode::FORBIDDEN,
                        "task-owned-by-another-bot",
                        format!("give_task_back refused: task {} is owned by bot {other}; bot {bot} does not own it, so there is nothing for it to give back", t.id),
                    ));
                }
                None => {
                    return Err(ApiFault::new(
                        axum::http::StatusCode::FORBIDDEN,
                        "task-owned-by-nobody",
                        format!("give_task_back refused: task {} is owned by nobody; bot {bot} does not own it, so there is nothing for it to give back", t.id),
                    ));
                }
            }
            let loaded = loaded_project_of(store, session, "give_task_back")?;
            match crate::api::owner_change_plan(store, &loaded, &t.id, by, None)? {
                Some(change) => Ok(PlanStep::Done(BotActionPlan::ChangeOwner { change })),
                None => Ok(PlanStep::Done(BotActionPlan::AlreadyOwns(t))),
            }
        }
        BotActionArgs::Approve { task } => {
            let t = own_project_task(store, session, "approve", task, bot)?;
            crate::api::bot_sign_refusal(store, &t.id, bot)?;
            Ok(PlanStep::Done(BotActionPlan::Approve { task: t.id }))
        }
        BotActionArgs::HandOver { task, reason } => {
            let t = own_project_task(store, session, "hand_over", task, bot)?;
            let loaded = loaded_project_of(store, session, "hand_over")?;
            match crate::api::hand_back_plan(store, &loaded, &t.id, bot, reason)? {
                Some(change) => Ok(PlanStep::Done(BotActionPlan::ChangeOwner { change })),
                None => Err(ApiFault::new(
                    axum::http::StatusCode::FORBIDDEN,
                    "task-owned-by-nobody",
                    format!("hand_over refused: task {} is owned by nobody; bot {bot} does not own it, so there is nothing for it to give back", t.id),
                )),
            }
        }
        BotActionArgs::Land { title, description, workflow } => {
            let loaded = loaded_project_of(store, session, "land")?;
            let key = land_only_key(&loaded, workflow.as_deref())?;
            let every = loaded.project.repositories.iter().map(|r| r.id.clone()).collect();
            Ok(PlanStep::Done(BotActionPlan::Land(crate::api::NewTask { jira: None,
                project: session.project.clone(),
                title: title.clone(),
                desc: description.clone(),
                spec_files: Vec::new(),
                tags: Vec::new(),
                model_overrides: Value::Null,
                workflow: Some(key),
                repos: every,
                created_by: by.to_owned(),
                owner: None,
            })))
        }
        BotActionArgs::Continue { task } => {
            let t = own_task(store, session, "continue", task, bot)?;
            Ok(PlanStep::Continue { task: t, bot: bot.to_owned() })
        }
        BotActionArgs::Cancel { task } => {
            let t = own_task(store, session, "cancel", task, bot)?;
            Ok(PlanStep::Done(BotActionPlan::Cancel { task: t.id }))
        }
        BotActionArgs::Front { task } => {
            let t = own_task(store, session, "front", task, bot)?;
            Ok(PlanStep::Done(BotActionPlan::Front { task: t.id }))
        }
        BotActionArgs::ResolveRebase { task } => {
            let t = own_project_task(store, session, "resolve_rebase", task, bot)?;
            let merge = t.workflow == crate::types::MERGE_WORKFLOW_NAME;
            let t = if merge { own_merge_ticket(&t, bot, "resolve_rebase")? } else { own_task(store, session, "resolve_rebase", task, bot)? };
            let loaded = loaded_project_of(store, session, "resolve_rebase")?;
            let pending = rebase::rebase_plan(&loaded, &t, "resolve_rebase")?;
            Ok(PlanStep::Done(BotActionPlan::ResolveRebase { task: t.id, pending, merge }))
        }
        BotActionArgs::OpenMergeTicket { jira } => {
            let loaded = loaded_project_of(store, session, "open_merge_ticket")?;
            crate::api::open_merge_ticket_plan(store, &loaded, bot, &crate::types::bot_branch(bot))?;
            Ok(PlanStep::Done(BotActionPlan::OpenMergeTicket { project: session.project.clone(), owner: bot.to_owned(), jira: jira.clone() }))
        }
    }
}

/// The land-only creation a `land` action goes through. Production is `create_task`, the call
/// `POST /v1/tasks` uses; a test doubles it, since a real one needs a live Temporal client.
#[async_trait]
pub(crate) trait LandCreation: Send + Sync {
    async fn create(&self, new: crate::api::NewTask) -> Result<Value, ApiFault>;
}

struct ControlLand(Arc<ApiState>);

#[async_trait]
impl LandCreation for ControlLand {
    async fn create(&self, new: crate::api::NewTask) -> Result<Value, ApiFault> {
        crate::api::create_task(&self.0, new).await
    }
}

#[async_trait]
pub(crate) trait TaskSigning: Send + Sync {
    async fn approve(&self, id: &str, actor: &str) -> Result<Value, ApiFault>;
}

struct ControlSigning(Arc<ApiState>);

#[async_trait]
impl TaskSigning for ControlSigning {
    async fn approve(&self, id: &str, actor: &str) -> Result<Value, ApiFault> {
        crate::api::approve_as(&self.0, id, actor).await
    }
}

#[async_trait]
pub(crate) trait TaskContinuing: Send + Sync {
    async fn continue_round(&self, id: &str, actor: &str) -> Result<Value, ApiFault>;
    async fn run_says(&self, t: &TaskRow) -> Option<crate::types::WaitKind>;
}

struct ControlContinuing(Arc<ApiState>);

#[async_trait]
impl TaskContinuing for ControlContinuing {
    async fn continue_round(&self, id: &str, actor: &str) -> Result<Value, ApiFault> {
        crate::api::continue_as(&self.0, id, actor).await
    }

    async fn run_says(&self, t: &TaskRow) -> Option<crate::types::WaitKind> {
        crate::api::said_by_the_run(&self.0, t).await
    }
}

#[async_trait]
pub(crate) trait MergeOpening: Send + Sync {
    async fn open(&self, project: &str, owner: &str, jira: Option<String>) -> Result<Value, ApiFault>;
}

struct ControlMergeOpening(Arc<ApiState>);

#[async_trait]
impl MergeOpening for ControlMergeOpening {
    async fn open(&self, project: &str, owner: &str, jira: Option<String>) -> Result<Value, ApiFault> {
        crate::api::open_merge(&self.0, project, owner, None, owner, jira.as_deref()).await
    }
}

#[async_trait]
pub(crate) trait MergeResolution: Send + Sync {
    async fn resolved(&self, ticket: &str, resolved: &crate::types::RebaseResolved) -> Result<(), ApiFault>;
}

struct ControlMergeResolution(Arc<ApiState>);

#[async_trait]
impl MergeResolution for ControlMergeResolution {
    async fn resolved(&self, ticket: &str, resolved: &crate::types::RebaseResolved) -> Result<(), ApiFault> {
        crate::api::merge_rebase_resolved(&self.0, ticket, resolved).await
    }
}

/// The control plane as a bot's `bot_action` sees it: the store, the data directory its
/// transcript is under, the event log the person's button feeds, the bot's own row, who
/// started the round, and the land-only creation.
#[derive(Clone)]
pub struct BotActionToolContext {
    store: crate::store::Store,
    data_dir: std::path::PathBuf,
    events: crate::events::EventLog,
    session: SessionRow,
    starter: RoundStarter,
    land: Arc<dyn LandCreation>,
    signing: Arc<dyn TaskSigning>,
    continuing: Arc<dyn TaskContinuing>,
    cancelling: Arc<dyn cancel::TaskCancelling>,
    fronting: Arc<dyn front::TaskFronting>,
    merging: Arc<dyn MergeOpening>,
    resolving: Arc<dyn MergeResolution>,
}

/// The sentence a `bot_action` leaves in the bot's own session: who authorized it and what
/// happened, at the local time it did — "host had nightwatch take 261205-DX8x over, 19:03".
pub(crate) fn bot_action_line(by: &str, bot: &str, happened: &str, at: chrono::DateTime<chrono::Local>) -> String {
    format!("{by} had {bot} {happened}, {}", at.format("%H:%M"))
}

pub(crate) fn bot_own_line(bot: &str, happened: &str, at: chrono::DateTime<chrono::Local>) -> String {
    format!("{bot} {happened}, {}", at.format("%H:%M"))
}

impl BotActionToolContext {
    /// `starter` is the one fact the authority rule reads: `Person` for a turn a person's message
    /// started, `Itself` for a wake-up round the scheduler started.
    pub fn control(api: Arc<ApiState>, session: SessionRow, starter: RoundStarter) -> Self {
        Self {
            store: api.store.clone(),
            data_dir: api.data_dir.clone(),
            events: api.events.clone(),
            session,
            starter,
            land: Arc::new(ControlLand(api.clone())),
            signing: Arc::new(ControlSigning(api.clone())),
            continuing: Arc::new(ControlContinuing(api.clone())),
            cancelling: Arc::new(cancel::ControlCancelling(api.clone())),
            fronting: Arc::new(front::ControlFronting(api.clone())),
            merging: Arc::new(ControlMergeOpening(api.clone())),
            resolving: Arc::new(ControlMergeResolution(api)),
        }
    }

    /// The one place a `bot_action` is recorded: one system line in the bot's own session. A
    /// transcript that cannot be written is reported back (`Err`), never hidden — the change
    /// itself is already written by then.
    async fn record(&self, by: &str, bot: &str, happened: &str) -> Result<String, String> {
        let line = bot_action_line(by, bot, happened, chrono::Local::now());
        self.append(line).await
    }

    async fn record_own(&self, bot: &str, happened: &str) -> Result<String, String> {
        let line = bot_own_line(bot, happened, chrono::Local::now());
        self.append(line).await
    }

    async fn append(&self, line: String) -> Result<String, String> {
        crate::sessions::append_notice(&self.store, &self.data_dir, &crate::agent_runtime::SessionInfo::from(&self.session), &line)
            .await
            .map_err(|e| format!("the change is written but its line could not be added to the session: {e}"))?;
        Ok(line)
    }

    /// One `bot_action`, end to end: the authority rule, the boundary table, the underlying
    /// call the HTTP path uses, and the record. A refusal comes back before anything is written.
    pub(crate) async fn run(&self, args: &BotActionArgs) -> Result<Value, ApiFault> {
        let action = args.action();
        let bot = bot_name_of(&self.session)?.to_owned();
        let own = is_own(action);
        let by: String = if own { bot.clone() } else { self.starter.relay(action, &bot)?.to_owned() };
        match bot_action_plan(&self.store, &self.session, &by, args, self.continuing.as_ref()).await? {
            BotActionPlan::SetGoal { goal } => {
                let (goal_store, goal_session, goal_by, asked) = (self.store.clone(), self.session.clone(), by.clone(), goal.clone());
                let goal = goal_store
                    .blocking()
                    .run(move |store| crate::subscriptions::set_goal(store, &goal_session, &asked, &goal_by))
                    .await
                    .map_err(|e| ApiFault::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()))?
                    .map_err(|m| ApiFault::new(axum::http::StatusCode::FORBIDDEN, "goal-refused", m))?;
                self.events.push(&self.session.id, "session", json!({"state": "goal", "goal": &goal, "by": &by}));
                let happened = match &goal {
                    Some(g) => format!("set its goal: {g}"),
                    None => "clear its goal".to_owned(),
                };
                let line = self.record(&by, &bot, &happened).await;
                let mut v = json!({"action": action, "bot": bot, "goal": goal, "by": by});
                recorded(&mut v, line);
                Ok(v)
            }
            BotActionPlan::AlreadyOwns(t) => Ok(json!({
                "action": action, "task": t.id, "owner": t.owner, "changed": false,
                "note": format!("task {} is already {}'s; nothing changed", t.id, bot),
            })),
            BotActionPlan::ChangeOwner { change } => {
                let (change_store, planned) = (self.store.clone(), change.clone());
                let act = change_store
                    .blocking()
                    .run(move |store| crate::api::apply_owner_change(store, &planned))
                    .await
                    .map_err(|e| ApiFault::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()))?
                    .map_err(|e| ApiFault::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()))?;
                let id = change.task.id.clone();
                let (gate_store, gate_change, gate_project) = (self.store.clone(), change.clone(), self.session.project.clone());
                let queued = gate_store
                    .blocking()
                    .run(move |store| {
                        let ws = store.project(&gate_project).ok().flatten().map(|p| std::path::PathBuf::from(p.workspace)).unwrap_or_default();
                        let max = crate::subscriptions::config_for(store, &gate_project).max_running_tasks;
                        crate::api::hand_over_takes_the_slot(store, &ws, &gate_change, max)
                    })
                    .await
                    .map_err(|e| ApiFault::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()))?
                    .map_err(|e| ApiFault::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "store", format!("task {id} changed owner but its round could not be given a slot: {e}")))?;
                let mut event = json!({"state": "owner", "owner": change.to, "from": change.from, "actor": change.actor, "activity_id": act});
                if let Some(why) = &change.why {
                    event["reason"] = json!(why);
                }
                self.events.push(&id, "task", event);
                let happened = match (&change.why, change.to.is_some()) {
                    (Some(why), _) => format!("gave {id} back to a person: {why}"),
                    (None, true) => format!("take {id} over"),
                    (None, false) => format!("give {id} back"),
                };
                let line = if own { self.record_own(&bot, &happened).await } else { self.record(&by, &bot, &happened).await };
                let row = self.store.blocking().task(&id).await.ok().flatten();
                let lands_on: Vec<&str> = row.as_ref().and_then(|t| t.worktrees.as_array()).map(|a| a.iter().filter_map(|w| w.get("branch").and_then(Value::as_str)).collect()).unwrap_or_default();
                let mut v = json!({
                    "action": action, "task": id, "owner": change.to, "lands_on": lands_on,
                    "line": change.line, "why": change.why, "by": by, "activity_id": act,
                });
                if let Some(slot) = &queued {
                    v["slot"] = json!({"started": slot.started, "waiting": !slot.started, "reason": slot.reason, "running": slot.running, "max": slot.max, "place": slot.place});
                }
                recorded(&mut v, line);
                Ok(v)
            }
            BotActionPlan::Approve { task } => {
                let view = self.signing.approve(&task, &bot).await?;
                let happened = format!("signed {task}");
                let mut v = json!({"action": action, "bot": bot, "task": task, "signed_by": bot, "by": by, "view": view});
                recorded(&mut v, self.record_own(&bot, &happened).await);
                Ok(v)
            }
            BotActionPlan::Land(new) => {
                let created = self.land.create(new.clone()).await?;
                let happened = match created.get("id").and_then(Value::as_str) {
                    Some(id) => format!("land {id}: {}", new.title),
                    None => format!("open a land-only task: {}", new.title),
                };
                let mut v = json!({"action": action, "bot": bot, "task": created, "by": by});
                recorded(&mut v, self.record(&by, &bot, &happened).await);
                Ok(v)
            }
            BotActionPlan::Continue { task } => {
                let view = self.continuing.continue_round(&task, &bot).await?;
                let merge = self.store.blocking().task(&task).await.ok().flatten().is_some_and(|t| t.workflow == crate::types::MERGE_WORKFLOW_NAME);
                let happened = if merge {
                    format!("continued merge ticket {task}: the ticket goes on from where it waited, a person's to approve as ever")
                } else {
                    format!("continued {task}: the next round runs from the work the stopped one left")
                };
                let mut v = json!({"action": action, "bot": bot, "task": task, "continued_by": bot, "by": by, "view": view});
                recorded(&mut v, self.record_own(&bot, &happened).await);
                Ok(v)
            }
            BotActionPlan::Cancel { task } => cancel::run(self, &task, &bot).await,
            BotActionPlan::Front { task } => front::run(self, &task, &bot).await,
            BotActionPlan::ResolveRebase { task, pending, merge } => {
                let mut repos: Vec<Value> = Vec::new();
                for p in &pending {
                    let one = |r: &crate::activities::rebase::SyncResult| {
                        let mut v = json!({
                            "repo": p.repo, "worktree": p.worktree, "outcome": r.outcome.as_str(), "onto": r.onto.as_str(),
                            "old_commit": r.old_commit.as_str(), "new_commit": r.new_commit.as_deref(), "conflicts": r.conflicts, "reason": r.reason.as_deref(),
                        });
                        if r.outcome == "rebased" {
                            v["head_descends_from_onto"] = json!(r.new_commit.as_deref().and_then(|h| crate::activities::rebase::is_descendant(&p.worktree, &r.onto, h).ok()).unwrap_or(false));
                        }
                        v
                    };
                    let said = match crate::activities::rebase::finish_stopped(&p.worktree, p.stopped_at.as_deref()) {
                        Ok(r) => {
                            if r.outcome == "rebased" {
                                self.store.set_worktree_base(&task, &p.repo, &r.onto).map_err(|e| ApiFault::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "store", format!("the rebase of task {task} for repository {} finished but its base was not recorded: {e}", p.repo)))?;
                            }
                            one(&r)
                        }
                        Err(e) => json!({"repo": p.repo, "worktree": p.worktree, "outcome": "error", "onto": Value::Null, "old_commit": Value::Null, "new_commit": Value::Null, "conflicts": [], "reason": e.to_string()}),
                    };
                    repos.push(said);
                }
                let happened = format!("continued the rebase of {task}: {}", repos.iter().map(rebase_said).collect::<Vec<_>>().join("; "));
                let outcome = |word: &str| repos.iter().all(|r| r["outcome"] == word);
                let outcome = if outcome("rebased") { "rebased" } else if repos.iter().any(|r| r["outcome"] == "error") { "error" } else { "conflict" };
                let mut v = json!({"action": action, "bot": bot, "task": task, "outcome": outcome, "worktrees": repos, "by": by});
                if merge {
                    let resolved = crate::types::RebaseResolved { outcome: outcome.to_owned(), repos: v["worktrees"].as_array().cloned().unwrap_or_default() };
                    if let Err(e) = self.resolving.resolved(&task, &resolved).await {
                        v["ticket_error"] = json!(format!("the rebase is finished but the merge ticket was not told: {}", e.message));
                    }
                    v["merge_ticket"] = json!(true);
                }
                recorded(&mut v, self.record_own(&bot, &happened).await);
                Ok(v)
            }
            BotActionPlan::OpenMergeTicket { project, owner, jira } => {
                let opened = self.merging.open(&project, &owner, jira).await?;
                let id = opened.get("id").and_then(Value::as_str).unwrap_or("");
                let branch = opened.get("branch").and_then(Value::as_str).unwrap_or(".");
                let candidate = opened.get("candidate").and_then(Value::as_array).map(|a| a.iter().map(merge_candidate_words).collect::<Vec<_>>()).unwrap_or_default();
                let happened = if candidate.is_empty() {
                    format!("opened merge ticket {id} for {branch}; a person approves it")
                } else {
                    format!("opened merge ticket {id} for {branch}, candidate {}; tasks of this bot go on running and land after the ticket is decided; a person approves it", candidate.join(", "))
                };
                let mut v = json!({"action": action, "bot": bot, "task": opened, "by": by});
                recorded(&mut v, self.record_own(&bot, &happened).await);
                Ok(v)
            }
        }
    }
}

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(12)]
}

fn merge_candidate_words(c: &Value) -> String {
    let commit = c.get("commit").and_then(Value::as_str).unwrap_or("");
    format!("{} {}", c.get("repo").and_then(Value::as_str).unwrap_or("?"), if commit.is_empty() { "at no recorded commit".to_owned() } else { format!("at {}", short(commit)) })
}

fn rebase_said(r: &Value) -> String {
    let repo = r["repo"].as_str().unwrap_or("?");
    let paths = |v: &Value| v.as_array().map(|a| a.iter().filter_map(|p| p.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    match r["outcome"].as_str().unwrap_or_default() {
        "rebased" => format!("{repo} ran to its end (HEAD {} on top of {})", short(r["new_commit"].as_str().unwrap_or("")), short(r["onto"].as_str().unwrap_or(""))),
        "conflict" => format!("{repo} stopped again at a conflict in {}", paths(&r["conflicts"])),
        _ => format!("{repo} was not continued ({})", r["reason"].as_str().unwrap_or("")),
    }
}

/// The record half of an answer: the line that was written, or the error that says it could not
/// be — never silence about it (the change itself is already written by then).
fn recorded(v: &mut Value, line: Result<String, String>) {
    match line {
        Ok(line) => {
            v["recorded"] = json!(line);
            v["line_error"] = Value::Null;
        }
        Err(e) => {
            v["recorded"] = Value::Null;
            v["line_error"] = json!(e);
        }
    }
}

struct BotAction {
    schema: Tool,
    ctx: BotActionToolContext,
}

#[async_trait]
impl AgentTool for BotAction {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "bot_action"
    }
    /// One change at a time: two calls in one turn ("take these two over") land in order, and
    /// their lines in the session do too.
    fn execution_mode(&self) -> rpi_agent::ToolExecutionMode {
        rpi_agent::ToolExecutionMode::Sequential
    }
    /// The union is checked here first, before the loop's generic schema validation, so a wrong
    /// shape is refused in words that name the action and the field.
    fn prepare_arguments(&self, args: Value) -> Result<Value, AgentError> {
        BotActionArgs::parse(&args).map_err(refusal)?;
        Ok(args)
    }
    async fn execute(
        &self,
        _id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let args = BotActionArgs::parse(&params).map_err(refusal)?;
        let value = self.ctx.run(&args).await.map_err(refusal)?;
        Ok(result(value))
    }
}

pub(crate) const BOT_ACTION_DESCRIPTION: &str = r#"Do what a person has just told this bot to do in conversation, and, on the tasks this bot owns and the branch they land on, the seven decisions a bot makes itself. set_goal, take_task, give_task_back and land act only on a person's instruction, in a round a person's message started: in a round the bot woke itself with they are refused ("this round was not started by a person; ask one"), and a bot never calls them on its own initiative — it may suggest, a person decides. approve, hand_over, cancel, front, continue, resolve_rebase and open_merge_ticket are the bot's own decisions, in any round.
set_goal {goal}: set this bot's own goal to the one line (an empty string clears it).
  Only when a person says so; the goal is never another bot's.
take_task {task}: an open task of this project becomes this bot's to decide; the branch it lands on was fixed when it was opened and does not change, and a task a person opened lands on the project's branch.
  Only when a person hands it over; never a merge ticket, a closed task or another bot's task.
give_task_back {task}: a task this bot owns goes back to the person, and the bot cannot touch it afterwards.
  Only when a person takes it back; on the merge ticket this bot keeps, it is how a person takes the ticket from the bot.
land {title, description, workflow?}: open the project's land-only task with the title and description you wrote from the diff, so the work left uncommitted in the main checkout of every repository the project declares is committed as the person's landing; the task opens no worktree and no branch, and commits only the checkouts that changed.
  Only when a person says to land; the refusal says when the project is not quiet yet.
approve {task}: sign this bot's own task in this bot's own name, where it waits at its landing approval with nothing blocking and every declared check green; the work then lands where the task does: on bot/<name> for a task this bot opened, or on the project's branch for a task a person opened and handed over.
  The bot's own decision, in any round: the control plane already signs a bot's clean task at its gate by itself, so this is for a wait it did not sign (a landing that failed and waits again); the refusal names what still blocks, and a merge ticket is never a bot's to approve: that refusal names what the bot does have on the merge ticket it keeps (`continue`, `resolve_rebase`, `hand_over`).
hand_over {task, reason}: give a task this bot owns back to a person, with one line of why; the task then waits for that person, who reads the reason.
  The bot's own decision, in any round: for a wait this bot cannot settle — a question only a person can answer, or the same wait back after this bot's answer. On the merge ticket this bot keeps it is the same: the ticket stays the ticket for the branch and becomes a person's, and the bot cannot continue it afterwards.
cancel {task}: close this bot's own open task canceled, at any state and in any round: as `POST /v1/tasks/{id}/cancel` does, the task's run is stopped and cancelled, the task closes `canceled` with its work kept on its branch and its history written, and the bot is the actor on the record.
  The bot's own decision, in any round: for a task this bot no longer wants run. Refused by name when the task is not this bot's (another bot's, or a person's), on a merge ticket (a person's to close), on a closed task and on one that has not started; never from inside a task's round, where the token is refused.
front {task}: move this bot's own task that waits in a queue to the front of its line, as `POST /v1/tasks/{id}/front` does: it starts before the tasks it passed, its slot records the move with the bot as the actor, and the line of every task it passed is written again.
  The bot's own decision, in any round: for a task that should have gone first. Refused by name when the task is not this bot's (another bot's, or a person's), when it is not waiting in a queue (a round that runs or waits, a task waiting for its merge ticket, a closed task, one that has not started); never from inside a task's round, where the token is refused.
continue {task}: start the next round of this bot's own task where its round stopped or its landing went red (interrupted three times, a stall, a failure, the rework limit, a verification still red after the landing, a landing's rebase conflict); the round runs from the work the task kept: the worktree as it is, a fix this bot committed or left there outside a round included. On the merge ticket this bot keeps, the same call asks the ticket to go on from where it waited on the bot: a red candidate at the fix limit, or a fix task of yours handed back — the branch is brought up to date and the verifications run again; a rebase that stopped, or ran out of resolution rounds — it is tried again, or given one more resolution round.
  The bot's own decision, in any round: refused by name when the task is not this bot's, when nothing is waiting to be continued, and while a round of the task is already running; on a merge ticket, for one another bot keeps, for one a bot handed to a person, while a verification of the ticket is running, and at a ticket's approval wait (nothing is stopped there: a person approves).
resolve_rebase {task}: finish a rebase of this bot's own task that stopped on a conflict: this bot resolves the conflicting files in the worktree and stages them itself with `git add <those files>`, and with the resolution so staged the control plane runs `git rebase --continue` and reports the outcome (rebased, or stopped again at the paths it names); the round then goes on as after any rebase. On the merge ticket for this bot's own branch it finishes the ticket's rebase the same way, and the ticket goes on from what it reports.
  The bot's own decision, in any round: a rebase that is already under way is finished and never started; refused by name when the task is not this bot's, when no worktree of it is mid-rebase, and when paths are still unmerged or not staged. The control plane does every commit; the bot never merges main, never pushes, never touches another branch.
open_merge_ticket (optional field jira, the Jira key prefix for the batch pull request titles, inherited from the batch's most recently landed member that has one when omitted): open the merge ticket for this bot's own branch (bot/<name>) when the branch is ahead of the project's branch and no merge ticket for it is open, whether or not this bot's tasks are still running. The candidate is the branch as it stands: the ticket brings the branch up to date, pins that tip as its candidate (the answer's `candidate` names it), runs the project's verifications on that commit (a red candidate becomes this bot's fix task), and a person approves that commit — never this bot, at any point. A task still in flight is no part of the candidate: while the ticket is open, a task of this bot that turns green lands only after the ticket is approved or closed (its landing is queued behind the ticket, so the candidate cannot move under it), and the tasks themselves go on running. Refused by name otherwise, and never for another bot's branch.
  The bot's own decision, in any round: open it whenever the branch is worth merging as it stands; a person approves it.
One action per call, with only that action's fields: a field of another action, a missing field or an unknown action is refused by name. A refusal names the rule: tell the person, do not work around it."#;

/// The `bot_action` schema: a discriminated union on `action`, each branch with the smallest
/// possible fields and nothing else. A union is easier to fill wrongly than four named tools,
/// so the schema tells the model what each branch takes.
pub(crate) fn bot_action_schema() -> Value {
    json!({
        "type": "object",
        "description": "One action, with only its own fields.",
        "properties": {
            "action": {"type": "string", "enum": BotActionArgs::ACTIONS, "description": "What the person asked for."},
            "goal": {"type": "string", "description": "set_goal: the one-line goal; an empty string clears it."},
            "task": {"type": "string", "description": "take_task, give_task_back, approve, hand_over, cancel, front, continue, resolve_rebase: the task id."},
            "title": {"type": "string", "description": "land: the title, written from the diff."},
            "description": {"type": "string", "description": "land: what the diff does."},
            "workflow": {"type": "string", "description": "land: the key of the project's land-only workflow, when the project declares it under a key of its own."},
            "reason": {"type": "string", "description": "hand_over: one line of why the task is a person's now; the person reads it where the task waits."},
            "jira": {"type": "string", "description": "open_merge_ticket: optional Jira key prefix for the batch pull request titles."}
        },
        "required": ["action"],
        "additionalProperties": false,
        "oneOf": [
            {"type": "object", "properties": {"action": {"const": "set_goal"}, "goal": {"type": "string"}}, "required": ["action", "goal"], "additionalProperties": false},
            {"type": "object", "properties": {"action": {"const": "take_task"}, "task": {"type": "string", "minLength": 1}}, "required": ["action", "task"], "additionalProperties": false},
            {"type": "object", "properties": {"action": {"const": "give_task_back"}, "task": {"type": "string", "minLength": 1}}, "required": ["action", "task"], "additionalProperties": false},
            {"type": "object", "properties": {"action": {"const": "land"}, "title": {"type": "string"}, "description": {"type": "string"}, "workflow": {"type": "string"}}, "required": ["action", "title", "description"], "additionalProperties": false},
            {"type": "object", "properties": {"action": {"const": "approve"}, "task": {"type": "string", "minLength": 1}}, "required": ["action", "task"], "additionalProperties": false},
            {"type": "object", "properties": {"action": {"const": "hand_over"}, "task": {"type": "string", "minLength": 1}, "reason": {"type": "string", "minLength": 1}}, "required": ["action", "task", "reason"], "additionalProperties": false},
            {"type": "object", "properties": {"action": {"const": "cancel"}, "task": {"type": "string", "minLength": 1}}, "required": ["action", "task"], "additionalProperties": false},
            {"type": "object", "properties": {"action": {"const": "continue"}, "task": {"type": "string", "minLength": 1}}, "required": ["action", "task"], "additionalProperties": false},
            {"type": "object", "properties": {"action": {"const": "resolve_rebase"}, "task": {"type": "string", "minLength": 1}}, "required": ["action", "task"], "additionalProperties": false},
            {"type": "object", "properties": {"action": {"const": "front"}, "task": {"type": "string", "minLength": 1}}, "required": ["action", "task"], "additionalProperties": false},
            {"type": "object", "properties": {"action": {"const": "open_merge_ticket"}, "jira": {"type": "string"}}, "required": ["action"], "additionalProperties": false}
        ]
    })
}

/// The `bot_action` tool, bound to this session.
pub fn bot_action_tools(ctx: BotActionToolContext) -> Vec<Arc<dyn AgentTool>> {
    vec![Arc::new(BotAction { schema: tool("bot_action", BOT_ACTION_DESCRIPTION, bot_action_schema()), ctx })]
}

mod cancel;
mod front;
mod rebase;

#[cfg(test)]
mod tests;
