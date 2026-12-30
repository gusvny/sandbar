//! A typed client of the control plane API (`control/src/api.rs`). Blocking (ureq); every
//! call is meant to run off the window thread. A refusal is returned whole: status, the
//! named code and the server's message, so the UI can show the name.

use crate::bot::Subscription;
use crate::gateway::{Cut, LatencyReport, UsageReport};
use crate::model::*;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::time::Duration;

pub const DEFAULT_API: &str = "http://127.0.0.1:8790/v1";

/// The build kind embedded by `ui/core/build.rs`; a release cut builds both binaries with
/// SANDBAR_BUILD=release.
pub const BUILD: &str = env!("SANDBAR_BUILD");

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub enum ApiError {
    /// Nothing answered (no server, wrong port, network).
    Unreachable(String),
    /// The server answered with a named refusal (`{error, message}`) or another 4xx/5xx.
    Refused { status: u16, code: String, message: String },
    /// The server answered but not what the contract says.
    Bad(String),
}

impl ApiError {
    pub fn code(&self) -> &str {
        match self {
            ApiError::Unreachable(_) => "unreachable",
            ApiError::Refused { code, .. } => code,
            ApiError::Bad(_) => "bad-response",
        }
    }

    pub fn message(&self) -> String {
        match self {
            ApiError::Unreachable(m) => m.clone(),
            ApiError::Refused { message, .. } => message.clone(),
            ApiError::Bad(m) => m.clone(),
        }
    }

    pub fn is_refusal(&self, code: &str) -> bool {
        matches!(self, ApiError::Refused { code: c, .. } if c == code)
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Unreachable(m) => write!(f, "unreachable: {m}"),
            ApiError::Refused { status, code, message } => write!(f, "{status} {code}: {message}"),
            ApiError::Bad(m) => write!(f, "bad response: {m}"),
        }
    }
}

/// What a message sent while a turn runs became: steered into it, or (the turn had just
/// ended) an ordinary new turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SteerReply {
    /// 202: queued into the running loop; the stream carries `steered` when it is delivered.
    Steered,
    /// The turn had ended: the server sent it as an ordinary turn and its stream was read.
    Sent,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
pub struct QueueView {
    #[serde(default)]
    pub queue: Vec<Queued>,
    #[serde(default)]
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum QueuedFrame {
    Began,
    Event(StreamEvent),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueuedReply {
    Steered,
    Sent,
    Gone(Box<QueueView>),
}

#[derive(Clone)]
pub struct Client {
    pub base: String,
    /// Short calls: a stuck server must not freeze the UI.
    fast: std::sync::Arc<ureq::Agent>,
    /// Calls that are allowed to wait: the event long-poll (25 s) and a session turn.
    patient: std::sync::Arc<ureq::Agent>,
}

impl Client {
    pub fn new(base: impl Into<String>) -> Client {
        let mut base = base.into();
        while base.ends_with('/') {
            base.pop();
        }
        let fast = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .new_agent();
        let patient = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(None)
            .build()
            .new_agent();
        Client { base, fast: std::sync::Arc::new(fast), patient: std::sync::Arc::new(patient) }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    fn get(&self, path: &str) -> Result<http::Response<ureq::Body>, ApiError> {
        self.fast.get(self.url(path)).call().map_err(|e| self.wrap(e))
    }

    fn post(&self, path: &str, body: serde_json::Value) -> Result<http::Response<ureq::Body>, ApiError> {
        self.fast.post(self.url(path)).send_json(body).map_err(|e| self.wrap(e))
    }

    fn patch(&self, path: &str, body: serde_json::Value) -> Result<http::Response<ureq::Body>, ApiError> {
        self.fast.patch(self.url(path)).send_json(body).map_err(|e| self.wrap(e))
    }

    fn wrap(&self, e: ureq::Error) -> ApiError {
        match e {
            ureq::Error::StatusCode(s) => ApiError::Refused { status: s, code: String::new(), message: String::new() },
            other => ApiError::Unreachable(other.to_string()),
        }
    }

    /// Read a response: 2xx parses as JSON, anything else is the named refusal.
    fn json<T: DeserializeOwned>(&self, resp: http::Response<ureq::Body>) -> Result<T, ApiError> {
        let status = resp.status().as_u16();
        let text = resp.into_body().read_to_string().map_err(body_read_error)?;
        if !(200..300).contains(&status) {
            return Err(refusal_of(status, &text));
        }
        serde_json::from_str(&text).map_err(|e| ApiError::Bad(format!("{}: {e} (body {})", status, cut(&text, 200))))
    }

    fn text(&self, resp: http::Response<ureq::Body>) -> Result<String, ApiError> {
        let status = resp.status().as_u16();
        let text = resp.into_body().read_to_string().map_err(body_read_error)?;
        if !(200..300).contains(&status) {
            return Err(refusal_of(status, &text));
        }
        Ok(text)
    }

    fn post_empty(&self, path: &str) -> Result<http::Response<ureq::Body>, ApiError> {
        self.post(path, serde_json::json!({}))
    }

    // ---- endpoints ---------------------------------------------------------

    pub fn status(&self) -> Result<Status, ApiError> {
        self.json(self.get("/status")?)
    }

    pub fn status_raw(&self) -> Result<String, ApiError> {
        self.text(self.get("/status")?)
    }

    pub fn answers(&self, timeout: Duration) -> bool {
        let Ok(agent) = ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(timeout)).build().new_agent().get(self.url("/status")).call() else {
            return false;
        };
        agent.status().is_success()
    }

    /// `GET /v1/projects`: the registered projects, in id order, with the row fields the
    /// endpoint returns (`id`, `workspace`, `created_at`, `last_opened_at`). The project file
    /// itself comes from `GET /v1/projects/{id}`.
    pub fn list_projects(&self) -> Result<Vec<Project>, ApiError> {
        self.json(self.get("/projects")?)
    }

    /// Alias kept for callers that used the list under its old name.
    pub fn projects(&self) -> Result<Vec<Project>, ApiError> {
        self.list_projects()
    }

    pub fn project(&self, id: &str) -> Result<Project, ApiError> {
        self.json(self.get(&format!("/projects/{}", enc(id)))?)
    }

    pub fn add_project(&self, workspace: &str) -> Result<Project, ApiError> {
        self.json(self.post("/projects", json!({ "workspace": workspace }))?)
    }

    /// Remove a project: `DELETE /v1/projects/{id}`. Without `force` the control plane
    /// refuses while the project has open tasks; with it, they are canceled without history
    /// first and then the project is removed.
    pub fn remove_project(&self, id: &str, force: bool) -> Result<Value, ApiError> {
        let path = if force { format!("/projects/{}?force=true", enc(id)) } else { format!("/projects/{}", enc(id)) };
        let resp = self.fast.delete(self.url(&path)).call().map_err(|e| self.wrap(e))?;
        self.json(resp)
    }

    pub fn tasks(&self, project: &str) -> Result<Vec<Task>, ApiError> {
        self.json(self.get(&format!("/tasks?project={}", enc(project)))?)
    }

    pub fn task(&self, id: &str) -> Result<TaskDetail, ApiError> {
        self.json(self.get(&format!("/tasks/{}", enc(id)))?)
    }

    pub fn new_task(&self, project: &str, title: &str, desc: &str, workflow: Option<&str>) -> Result<Task, ApiError> {
        let mut body = json!({ "project": project, "title": title, "desc": desc });
        if let Some(w) = workflow {
            body["workflow"] = json!(w);
        }
        self.json(self.post("/tasks", body)?)
    }

    pub fn cancel_task(&self, id: &str) -> Result<Value, ApiError> {
        self.json(self.post_empty(&format!("/tasks/{}/cancel", enc(id)))?)
    }

    pub fn front_task(&self, id: &str) -> Result<Value, ApiError> {
        self.json(self.post_empty(&format!("/tasks/{}/front", enc(id)))?)
    }

    /// Waits for the landing (seconds). The server answers with the task.
    pub fn approve(&self, id: &str) -> Result<TaskDetail, ApiError> {
        self.json(self.patient.post(self.url(&format!("/tasks/{}/approve", enc(id)))).send_json(json!({})).map_err(|e| self.wrap(e))?)
    }

    /// Start the next round of a task whose round stopped, from the work it left. The
    /// server answers once the wait is over (not when the round ends).
    pub fn continue_task(&self, id: &str) -> Result<TaskDetail, ApiError> {
        self.json(self.patient.post(self.url(&format!("/tasks/{}/continue", enc(id)))).send_json(json!({})).map_err(|e| self.wrap(e))?)
    }

    pub fn reject(&self, id: &str, reason: &str) -> Result<TaskDetail, ApiError> {
        self.json(self.post(&format!("/tasks/{}/reject", enc(id)), json!({ "reason": reason }))?)
    }

    /// The unified diff of one repository of a task, `text/plain`.
    pub fn diff(&self, id: &str, repo: &str) -> Result<String, ApiError> {
        self.text(self.get(&format!("/tasks/{}/diff?repo={}", enc(id), enc(repo)))?)
    }

    pub fn activities(&self, id: &str) -> Result<Vec<Activity>, ApiError> {
        self.json(self.get(&format!("/tasks/{}/activities", enc(id)))?)
    }

    pub fn usage(&self, id: &str) -> Result<crate::usage::TaskUsage, ApiError> {
        self.json(self.get(&format!("/tasks/{}/usage", enc(id)))?)
    }

    pub fn sessions(&self, project: &str) -> Result<Vec<Session>, ApiError> {
        self.json(self.get(&format!("/sessions?project={}", enc(project)))?)
    }

    /// `GET /v1/bots?project=`: the project's bots. An older control plane has no such
    /// route and answers 404; the caller then offers no `New bot` and no hand-over.
    pub fn bots(&self, project: &str) -> Result<Vec<Bot>, ApiError> {
        self.json(self.get(&format!("/bots?project={}", enc(project)))?)
    }

    /// `POST /v1/bots {project, role, name, goal, model?}`: a bot session. The server
    /// refuses a name already used in the project with `bot-name-taken`; the sheet shows
    /// its message as it came.
    pub fn new_bot(&self, project: &str, role: &str, name: &str, goal: &str, model: &str) -> Result<Bot, ApiError> {
        let mut body = json!({ "project": project, "role": role, "name": name, "goal": goal });
        if !model.trim().is_empty() {
            body["model"] = json!(model);
        }
        self.json(self.post("/bots", body)?)
    }

    /// `PATCH /v1/tasks/{id} {"owner": <bot name> | null}`: hand a task to a bot, or take it
    /// back. The answer is the task as the detail reads it.
    pub fn set_task_owner(&self, id: &str, owner: Option<&str>) -> Result<TaskDetail, ApiError> {
        self.json(self.patch(&format!("/tasks/{}", enc(id)), json!({ "owner": owner }))?)
    }

    /// Whether this control plane has `PATCH /v1/tasks/{id}` (the hand-over call), asked
    /// once before the task menus offer it. The probe takes back an id no task can have — a
    /// well-formed hand-over body, `{"owner": null}` — so a server with the route answers
    /// `task-not-found` (404) whether it reads the body before the task or after it; one
    /// without it answers `405 Method Not Allowed` (or, with no such path at all, a bare 404).
    /// Nothing is changed either way.
    pub fn owner_change_supported(&self) -> Result<bool, ApiError> {
        match self.json::<Value>(self.patch("/tasks/__sandbar-owner-probe__", json!({ "owner": null }))?) {
            Ok(_) => Ok(true),
            Err(ApiError::Refused { status: 404 | 405, code, .. }) if code == "task-not-found" => Ok(true),
            Err(ApiError::Refused { status: 404 | 405, .. }) => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub fn session(&self, id: &str) -> Result<Session, ApiError> {
        self.json(self.get(&format!("/sessions/{}", enc(id)))?)
    }

    pub fn session_page(&self, id: &str, before: i64) -> Result<Session, ApiError> {
        self.json(self.get(&format!("/sessions/{}?before={}", enc(id), before))?)
    }

    pub fn subscriptions(&self, session: &str) -> Result<Vec<Subscription>, ApiError> {
        self.json(self.get(&format!("/sessions/{}/subscriptions", enc(session)))?)
    }

    pub fn new_session(&self, project: &str, role: &str) -> Result<Session, ApiError> {
        self.json(self.post("/sessions", json!({ "project": project, "role": role }))?)
    }

    pub fn stop_session(&self, id: &str) -> Result<Value, ApiError> {
        self.json(self.post_empty(&format!("/sessions/{}/stop", enc(id)))?)
    }

    /// Rename a session: `PATCH /v1/sessions/{id} {"title": ...}`. An older control plane
    /// answers 404/405 (no such route); the caller keeps the name locally then.
    pub fn rename_session(&self, id: &str, title: &str) -> Result<Value, ApiError> {
        self.json(self.patch(&format!("/sessions/{}", enc(id)), json!({ "title": title }))?)
    }

    /// Set the model a session's next turn uses: `PATCH /v1/sessions/{id} {"model": ...}`.
    pub fn set_model(&self, id: &str, model: &str) -> Result<Value, ApiError> {
        self.json(self.patch(&format!("/sessions/{}", enc(id)), json!({ "model": model }))?)
    }

    /// Set the thinking level a session's next turn runs at:
    /// `POST /v1/sessions/{id} {"thinking": ...}`.
    pub fn set_thinking(&self, id: &str, thinking: &str) -> Result<Value, ApiError> {
        self.json(self.post(&format!("/sessions/{}", enc(id)), json!({ "thinking": thinking }))?)
    }

    /// Set the permission a session's next turn runs under (`read-only`, `workspace-write`,
    /// `full-access`): `PATCH /v1/sessions/{id} {"permission": ...}`. The answer is the
    /// session view, whose `permission` is what the server now holds.
    pub fn set_permission(&self, id: &str, permission: &str) -> Result<Value, ApiError> {
        self.json(self.patch(&format!("/sessions/{}", enc(id)), json!({ "permission": permission }))?)
    }

    /// `GET /v1/models`: what the gateway serves. An entry is a model id today and may
    /// become `{id, provider}`; `parse_models` reads both.
    pub fn models(&self) -> Result<Vec<ModelEntry>, ApiError> {
        let v: Value = self.json(self.get("/models")?)?;
        parse_models(&v).ok_or_else(|| ApiError::Bad(format!("models: {}", cut(&v.to_string(), 200))))
    }

    pub fn gateway_health(&self) -> Result<crate::gateway::HealthReport, ApiError> {
        self.report(self.get("/gateway/reports/health")?)
    }

    pub fn gateway_usage(&self, cut: Cut, since: i64, until: i64) -> Result<UsageReport, ApiError> {
        self.report(self.get(&format!("/gateway/reports/usage?by={}&since={since}&until={until}", cut.name()))?)
    }

    pub fn gateway_latency(&self, since: i64, until: i64) -> Result<LatencyReport, ApiError> {
        self.report(self.get(&format!("/gateway/reports/latency?since={since}&until={until}"))?)
    }

    fn report<T: DeserializeOwned>(&self, resp: http::Response<ureq::Body>) -> Result<T, ApiError> {
        let status = resp.status().as_u16();
        let text = resp.into_body().read_to_string().map_err(body_read_error)?;
        if !(200..300).contains(&status) {
            return Err(report_refusal(status, &text));
        }
        serde_json::from_str(&text).map_err(|e| ApiError::Bad(format!("{}: {e} (body {})", status, cut(&text, 200))))
    }

    pub fn end_session(&self, id: &str) -> Result<Value, ApiError> {
        self.json(self.post_empty(&format!("/sessions/{}/end", enc(id)))?)
    }

    pub fn delete_session(&self, id: &str) -> Result<Value, ApiError> {
        let resp = self.fast.delete(self.url(&format!("/sessions/{}", enc(id)))).call().map_err(|e| self.wrap(e))?;
        self.json(resp)
    }

    pub fn reopen_session(&self, id: &str) -> Result<Session, ApiError> {
        self.json(self.patient.post(self.url(&format!("/sessions/{}/reopen", enc(id)))).send_json(json!({})).map_err(|e| self.wrap(e))?)
    }

    pub fn clear_bot_goal(&self, project: &str, name: &str) -> Result<BotGoal, ApiError> {
        self.json(self.post(&format!("/bots/{}/goal", enc(name)), json!({ "goal": "", "project": project }))?)
    }

    pub fn set_bot_delivery(&self, name: &str, mode: &str) -> Result<String, ApiError> {
        let v: serde_json::Value = self.json(self.patch(&format!("/bots/{}/delivery", enc(name)), json!({ "delivery_mode": mode }))?)?;
        Ok(v.get("delivery_mode").and_then(|m| m.as_str()).unwrap_or(mode).to_owned())
    }

    pub fn settings(&self) -> Result<crate::settings::Settings, ApiError> {
        self.json(self.get("/settings")?)
    }

    pub fn set_settings(&self, patch: serde_json::Value) -> Result<crate::settings::Settings, ApiError> {
        self.json(self.patch("/settings", patch)?)
    }

    /// One turn, streamed as SSE. Every frame reaches `on_event` as it arrives; the call
    /// returns when the stream ends. A refusal before the stream starts is an error.
    pub fn stream_message(&self, id: &str, text: &str, on_event: &mut dyn FnMut(StreamEvent)) -> Result<SteerReply, ApiError> {
        self.stream_message_with(id, text, &[], on_event)
    }

    /// A turn with attachments (uploaded image ids; at most four): the body carries them.
    pub fn stream_message_with(&self, id: &str, text: &str, attachments: &[String], on_event: &mut dyn FnMut(StreamEvent)) -> Result<SteerReply, ApiError> {
        self.post_message(id, text, attachments, false, on_event)
    }

    pub fn stream_message_opened(&self, id: &str, text: &str, attachments: &[String], on_event: &mut dyn FnMut(StreamEvent)) -> Result<SteerReply, ApiError> {
        self.post_message(id, text, attachments, true, on_event)
    }

    fn post_message(&self, id: &str, text: &str, attachments: &[String], opened: bool, on_event: &mut dyn FnMut(StreamEvent)) -> Result<SteerReply, ApiError> {
        let resp = self.patient.post(self.url(&format!("/sessions/{}/messages", enc(id)))).send_json(crate::attach::message_body(text, attachments)).map_err(|e| self.wrap(e))?;
        let status = resp.status().as_u16();
        let is_stream = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).is_some_and(|c| c.starts_with("text/event-stream"));
        if !(200..300).contains(&status) {
            let body = resp.into_body().read_to_string().unwrap_or_default();
            return Err(refusal_of(status, &body));
        }
        if is_stream {
            if opened {
                on_event(StreamEvent::Opened);
            }
            self.read_stream(resp, on_event)?;
            return Ok(SteerReply::Sent);
        }
        let body = resp.into_body().read_to_string().map_err(|e| ApiError::Unreachable(e.to_string()))?;
        if is_steered(status, &body) {
            return Ok(SteerReply::Steered);
        }
        Err(ApiError::Bad(format!("message: {status} is neither a stream nor steered: {}", cut(&body, 200))))
    }

    /// Read an SSE response's frames into `on_event` until the stream ends.
    fn read_stream(&self, resp: http::Response<ureq::Body>, on_event: &mut dyn FnMut(StreamEvent)) -> Result<(), ApiError> {
        let mut body = resp.into_body();
        let reader = BufReader::new(body.as_reader());
        let mut event = String::new();
        let mut data = String::new();
        for line in reader.lines() {
            let line = line.map_err(|e| ApiError::Unreachable(e.to_string()))?;
            if line.is_empty() {
                if !event.is_empty() || !data.is_empty() {
                    on_event(parse_frame(&event, &data));
                }
                event.clear();
                data.clear();
                continue;
            }
            if let Some(v) = line.strip_prefix("event:") {
                event = v.trim().to_owned();
            } else if let Some(v) = line.strip_prefix("data:") {
                if !data.is_empty() {
                    data.push('\n');
                }
                data.push_str(v.strip_prefix(' ').unwrap_or(v));
            }
        }
        if !event.is_empty() || !data.is_empty() {
            on_event(parse_frame(&event, &data));
        }
        Ok(())
    }

    /// Steer a message into the running turn: `POST /v1/sessions/{id}/messages` while a
    /// turn runs answers 202 `{status: "steered"}` and the turn keeps its stream; the
    /// stream later carries `steered` when the agent picks the message up. A message that
    /// arrives after the turn ended is answered as an ordinary turn (an SSE stream), which
    /// this call consumes like `stream_message` and reports as `Sent`.
    pub fn steer_message(&self, id: &str, text: &str, attachments: &[String], on_event: &mut dyn FnMut(StreamEvent)) -> Result<SteerReply, ApiError> {
        self.post_message(id, text, attachments, false, on_event)
    }

    fn queue_view(&self, resp: http::Response<ureq::Body>) -> Result<QueueView, ApiError> {
        self.json(resp)
    }

    pub fn hold_message(&self, id: &str, text: &str, attachments: &[String]) -> Result<QueueView, ApiError> {
        self.queue_view(self.post(&format!("/sessions/{}/queue", enc(id)), crate::attach::message_body(text, attachments))?)
    }

    pub fn load_queue(&self, id: &str) -> Result<QueueView, ApiError> {
        self.queue_view(self.get(&format!("/sessions/{}/queue", enc(id)))?)
    }

    pub fn edit_queued(&self, id: &str, qid: u64, text: &str) -> Result<QueueView, ApiError> {
        self.queue_view(self.patch(&format!("/sessions/{}/queue/{}", enc(id), qid), json!({ "text": text }))?)
    }

    pub fn delete_queued(&self, id: &str, qid: u64) -> Result<QueueView, ApiError> {
        let resp = self.fast.delete(self.url(&format!("/sessions/{}/queue/{}", enc(id), qid))).call().map_err(|e| self.wrap(e))?;
        self.queue_view(resp)
    }

    pub fn order_queued(&self, id: &str, ids: &[u64]) -> Result<QueueView, ApiError> {
        self.queue_view(self.patch(&format!("/sessions/{}/queue", enc(id)), json!({ "order": ids }))?)
    }

    pub fn discard_queued(&self, id: &str) -> Result<QueueView, ApiError> {
        let resp = self.fast.delete(self.url(&format!("/sessions/{}/queue", enc(id)))).call().map_err(|e| self.wrap(e))?;
        self.queue_view(resp)
    }

    pub fn send_queued(&self, id: &str, qid: u64, on_frame: &mut dyn FnMut(QueuedFrame)) -> Result<QueuedReply, ApiError> {
        let resp = self.patient.post(self.url(&format!("/sessions/{}/queue/{}/send", enc(id), qid))).send_json(json!({})).map_err(|e| self.wrap(e))?;
        let status = resp.status().as_u16();
        let is_stream = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).is_some_and(|c| c.starts_with("text/event-stream"));
        if !(200..300).contains(&status) {
            let body = resp.into_body().read_to_string().unwrap_or_default();
            if let Ok(view) = serde_json::from_str::<QueueView>(&body) {
                if serde_json::from_str::<Value>(&body).ok().and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_owned)).as_deref() == Some("queue-row-missing") {
                    return Ok(QueuedReply::Gone(Box::new(view)));
                }
            }
            return Err(refusal_of(status, &body));
        }
        if is_stream {
            on_frame(QueuedFrame::Began);
            self.read_stream(resp, &mut |ev| on_frame(QueuedFrame::Event(ev)))?;
            return Ok(QueuedReply::Sent);
        }
        let body = resp.into_body().read_to_string().map_err(|e| ApiError::Unreachable(e.to_string()))?;
        if is_steered(status, &body) {
            return Ok(QueuedReply::Steered);
        }
        Err(ApiError::Bad(format!("queued message: {status} is neither a stream nor steered: {}", cut(&body, 200))))
    }

    /// Upload an image to a session before a message: `POST /v1/sessions/{id}/attachments
    /// {name, media_type, data}` → `{id, name, media_type, bytes}`.
    pub fn upload_attachment(&self, id: &str, name: &str, media_type: &str, data: &[u8]) -> Result<crate::attach::Uploaded, ApiError> {
        self.json(self.post(&format!("/sessions/{}/attachments", enc(id)), crate::attach::upload_body(name, media_type, data))?)
    }

    pub fn read_attachment(&self, id: &str, attachment: &str) -> Result<crate::attach::Picture, ApiError> {
        let answer: Value = self.json(self.get(&format!("/sessions/{}/attachments/{}", enc(id), enc(attachment)))?)?;
        crate::attach::picture_of(&answer).ok_or_else(|| ApiError::Bad(format!("attachment {attachment:?} of session {id:?} came without its data")))
    }

    /// Remove an uploaded attachment before the message goes out.
    pub fn delete_attachment(&self, id: &str, attachment: &str) -> Result<Value, ApiError> {
        let resp = self.fast.delete(self.url(&format!("/sessions/{}/attachments/{}", enc(id), enc(attachment)))).call().map_err(|e| self.wrap(e))?;
        self.json(resp)
    }

    /// The event long-poll: returns after up to 25 s with what happened after `since`.
    pub fn events(&self, since: u64) -> Result<EventsPage, ApiError> {
        let resp = self.patient.get(self.url(&format!("/events?since={since}"))).call().map_err(|e| self.wrap(e))?;
        self.json(resp)
    }

    pub fn repo_status(&self, project: &str, repo: &str) -> Result<RepoStatus, ApiError> {
        self.json(self.get(&format!("/projects/{}/status?repo={}", enc(project), enc(repo)))?)
    }

    /// A directory listing. An empty `repo` lists the project root itself (`path` is then
    /// root-relative); otherwise the path is relative to that repository.
    pub fn list_dir(&self, project: &str, repo: &str, path: &str) -> Result<Vec<FileEntry>, ApiError> {
        let mut url = if repo.is_empty() {
            format!("/projects/{}/files", enc(project))
        } else {
            format!("/projects/{}/files?repo={}", enc(project), enc(repo))
        };
        if !path.is_empty() {
            url.push_str(&format!("{}path={}", if repo.is_empty() { "?" } else { "&" }, enc(path)));
        }
        self.json(self.get(&url)?)
    }

    /// A file's text. An empty `repo` reads a root-relative path (outside any repository);
    /// otherwise the path is relative to that repository. A named notice for binary or
    /// too-large comes back as `Refused`.
    pub fn file(&self, project: &str, repo: &str, path: &str) -> Result<String, ApiError> {
        let url = if repo.is_empty() {
            format!("/projects/{}/file?path={}", enc(project), enc(path))
        } else {
            format!("/projects/{}/file?repo={}&path={}", enc(project), enc(repo), enc(path))
        };
        self.text(self.get(&url)?)
    }

    pub fn file_picture(&self, project: &str, repo: &str, path: &str) -> Result<crate::attach::Picture, ApiError> {
        let url = if repo.is_empty() {
            format!("/projects/{}/picture?path={}", enc(project), enc(path))
        } else {
            format!("/projects/{}/picture?repo={}&path={}", enc(project), enc(repo), enc(path))
        };
        let answer: Value = self.json(self.get(&url)?)?;
        crate::attach::picture_of(&answer).ok_or_else(|| ApiError::Bad(format!("{path:?} came without its data")))
    }

    /// `GET /v1/projects/{id}/knowledge`: the project's knowledge entries (its knowledge
    /// paths and its history path). An older control plane without the call answers 404.
    pub fn knowledge(&self, project: &str) -> Result<KnowledgeListing, ApiError> {
        let v: Value = self.json(self.get(&format!("/projects/{}/knowledge", enc(project)))?)?;
        let entries: Vec<KnowledgeEntry> = v.get("entries").and_then(Value::as_array).map(|a| a.iter().filter_map(|e| serde_json::from_value(e.clone()).ok()).collect()).ok_or_else(|| ApiError::Bad(format!("knowledge: {}", cut(&v.to_string(), 200))))?;
        let roots = v.get("roots").and_then(Value::as_array).map(|a| a.iter().filter_map(|r| serde_json::from_value(r.clone()).ok()).collect());
        Ok(KnowledgeListing { entries, roots })
    }
}

/// `GET /v1/models` as `{ "models": [...] }`, an entry a string or `{id, provider}`.
/// Anything else is `None` (a bad answer, not a crash).
pub fn parse_models(v: &Value) -> Option<Vec<ModelEntry>> {
    let list = v.as_array().or_else(|| v.get("models")?.as_array())?;
    Some(list.iter().filter_map(|e| match e {
        Value::String(id) => Some(ModelEntry { id: id.clone(), provider: None, health: None }),
        Value::Object(_) => e.get("id")?.as_str().map(|id| ModelEntry {
            id: id.to_owned(),
            provider: e.get("provider").and_then(Value::as_str).map(str::to_owned),
            health: e.get("health").and_then(|h| serde_json::from_value::<ModelHealth>(h.clone()).ok()),
        }),
        _ => None,
    }).collect())
}

/// One SSE frame as the API writes it (`event: <name>` + `data:` JSON).
pub fn parse_frame(event: &str, data: &str) -> StreamEvent {
    let v: Value = serde_json::from_str(data).unwrap_or(Value::Null);
    match event {
        "text" => StreamEvent::Text(v.as_str().unwrap_or("").to_owned()),
        "thinking" => StreamEvent::Thinking(v.as_str().unwrap_or("").to_owned()),
        "tool" => StreamEvent::Tool {
            phase: v.get("phase").and_then(Value::as_str).unwrap_or("").to_owned(),
            name: v.get("name").and_then(Value::as_str).unwrap_or("").to_owned(),
            summary: v.get("summary").and_then(Value::as_str).unwrap_or("").to_owned(),
            description: v.get("description").and_then(Value::as_str).map(str::to_owned),
            arguments: v.get("arguments").filter(|a| !a.is_null()).cloned(),
        },
        "session" => StreamEvent::Session(v.get("id").and_then(Value::as_str).unwrap_or("").to_owned()),
        "steered" => StreamEvent::Steered(v.get("text").and_then(Value::as_str).unwrap_or("").to_owned()),
        "queued" => StreamEvent::Queued(v.get("text").and_then(Value::as_str).unwrap_or("").to_owned()),
        "job" => StreamEvent::Job {
            id: v.get("id").and_then(Value::as_u64).unwrap_or(0),
            phase: v.get("phase").and_then(Value::as_str).unwrap_or("").to_owned(),
            summary: v.get("summary").and_then(Value::as_str).unwrap_or("").to_owned(),
            started_ms: v.get("started_ms").and_then(Value::as_i64).unwrap_or(0),
        },
        "context" => StreamEvent::Context(serde_json::from_value(v.clone()).unwrap_or_default()),
        "attachment" => StreamEvent::Attachment(serde_json::from_value(v.clone()).unwrap_or_default()),
        "done" => StreamEvent::Done(v),
        other => StreamEvent::Error(format!("{other}: {}", cut(data, 400))),
    }
}

fn is_steered(status: u16, body: &str) -> bool {
    status == 202 || serde_json::from_str::<Value>(body).ok().and_then(|v| v.get("status").and_then(Value::as_str).map(str::to_owned)).as_deref() == Some("steered")
}

fn body_read_error(e: ureq::Error) -> ApiError {
    match e {
        ureq::Error::BodyExceedsLimit(_) => ApiError::Refused {
            status: 413,
            code: "response-too-large".to_owned(),
            message: "the changes are too large to show".to_owned(),
        },
        other => ApiError::Unreachable(other.to_string()),
    }
}

fn refusal_of(status: u16, body: &str) -> ApiError {
    match serde_json::from_str::<Refusal>(body) {
        Ok(r) => ApiError::Refused { status, code: r.error, message: r.message },
        Err(_) => ApiError::Refused { status, code: format!("http-{status}"), message: cut(body, 400) },
    }
}

fn report_refusal(status: u16, body: &str) -> ApiError {
    let answer = serde_json::from_str::<Value>(body).ok();
    let error = answer.as_ref().and_then(|v| v.get("error"));
    let words = |v: Option<&Value>, fallback: &str| v.and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).unwrap_or(fallback).to_owned();
    match error {
        Some(Value::String(code)) => ApiError::Refused { status, code: code.clone(), message: words(answer.as_ref().and_then(|v| v.get("message")), code) },
        Some(Value::Object(refused)) => ApiError::Refused { status, code: words(refused.get("type"), ""), message: words(refused.get("message"), &cut(body, 400)) },
        _ => ApiError::Refused { status, code: format!("http-{status}"), message: cut(body, 400) },
    }
}

fn cut(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_owned()
    } else {
        let t: String = s.chars().take(n).collect();
        format!("{t}…")
    }
}

pub fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

// ---- discovery -------------------------------------------------------------

/// The data directory the control plane uses: `SANDBAR_HOME`, else the platform default
/// for this front-end's build kind (the `-dev` directory for a development build, the plain
/// directory for a release build).
pub fn data_dir() -> PathBuf {
    data_dir_for(BUILD)
}

pub fn data_dir_for(build: &str) -> PathBuf {
    if let Ok(h) = std::env::var("SANDBAR_HOME") {
        if !h.trim().is_empty() {
            return PathBuf::from(h);
        }
    }
    let home = std::env::var("HOME").unwrap_or_default();
    #[cfg(target_os = "macos")]
    let plain = PathBuf::from(home).join("Library/Application Support/sandbar");
    #[cfg(not(target_os = "macos"))]
    let plain = match std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        Some(x) => PathBuf::from(x).join("sandbar"),
        None => PathBuf::from(home).join(".local/share/sandbar"),
    };
    if build == "release" {
        return plain;
    }
    let mut name = plain.into_os_string();
    name.push("-dev");
    PathBuf::from(name)
}

/// Where the API is: explicit env, else the port `sandbar up` recorded, else the default.
pub fn discover_api() -> String {
    if let Ok(a) = std::env::var("SANDBAR_API") {
        if !a.trim().is_empty() {
            return a.trim().to_owned();
        }
    }
    let record = data_dir().join("run/serve.json");
    if let Ok(text) = std::fs::read_to_string(&record) {
        let r: ServeRecord = serde_json::from_str(&text).unwrap_or_default();
        if let Some(port) = r.api_port.or(r.port) {
            return format!("http://127.0.0.1:{port}/v1");
        }
    }
    DEFAULT_API.to_owned()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::testsupport::MockServer;
    use std::sync::Arc;

    fn client(m: &Arc<MockServer>) -> Client {
        Client::new(format!("http://{}/v1", m.addr()))
    }

    #[test]
    fn list_projects_reads_the_registered_rows() {
        let m = MockServer::start(|req| {
            assert_eq!(req.method, "GET");
            assert_eq!(req.path, "/v1/projects");
            (200, "application/json", r#"[{"id":"beta","workspace":"/workspaces/beta","created_at":"2026-01-01T00:00:00Z","last_opened_at":"2026-01-02T00:00:00Z"},{"id":"alpha","workspace":"/workspaces/alpha","created_at":"2026-01-03T00:00:00Z","last_opened_at":null}]"#.into())
        });
        let ps = client(&m).list_projects().unwrap();
        assert_eq!(ps.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), vec!["beta", "alpha"]);
        assert_eq!(ps[0].workspace, "/workspaces/beta");
        assert_eq!(ps[0].created_at, "2026-01-01T00:00:00Z");
        assert_eq!(ps[0].last_opened_at.as_deref(), Some("2026-01-02T00:00:00Z"));
        assert_eq!(ps[1].last_opened_at, None);
    }

    #[test]
    fn removing_a_project_carries_force_only_when_asked() {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen2 = seen.clone();
        let m = MockServer::start(move |req| {
            seen2.lock().unwrap().push(format!("{} {}", req.method, req.path));
            assert_eq!(req.method, "DELETE");
            (200, "application/json", r#"{"id":"demo","removed":true,"canceled":[],"without_history":[]}"#.into())
        });
        let c = client(&m);
        assert_eq!(c.remove_project("demo", false).unwrap()["removed"], true);
        assert_eq!(c.remove_project("demo", true).unwrap()["removed"], true);
        assert_eq!(seen.lock().unwrap().clone(), vec!["DELETE /v1/projects/demo", "DELETE /v1/projects/demo?force=true"], "force is in the query only when asked");
    }

    #[test]
    fn projects_parse_and_encode_the_path() {
        let m = MockServer::start(|req| {
            assert_eq!(req.method, "GET");
            assert_eq!(req.path, "/v1/projects");
            (200, "application/json", r#"[{"id":"sandbar","name":"sandbar","session_role":"reviewer","project":{"repositories":[{"id":"a"},{"id":"b"}],"roles":{"developer":{},"reviewer":{}},"workflows":{"quickdev":{"definition":"builtin.quickdev","approve":"landing"},"record":{"definition":"builtin.land-only"},"x":{"definition":"other"}},"verifications":[{"id":"tests","repo":"a"}]}}]"#.into())
        });
        let ps = client(&m).projects().unwrap();
        assert_eq!(ps[0].repositories(), vec!["a", "b"]);
        assert_eq!(ps[0].roles(), vec!["developer", "reviewer"]);
        // New session's role: the project's session role when it is a declared role, else the only one, else none
        assert_eq!(ps[0].new_session_role().as_deref(), Some("reviewer"));
        assert_eq!(ps[0].pickable_roles(), vec!["developer", "reviewer"]);
        assert_eq!(ps[0].bot_role(), "bot", "without [sessions] bot_role the built-in bot role is the one");
        assert_eq!(ps[0].bot_roles(), vec!["bot"], "the bot picker has exactly one entry");
        assert_eq!(ps[0].bot_role_origin(), crate::model::BotRoleSource::Builtin);
        let mut p = ps[0].clone();
        p.session_role = Some("ghost".into());
        assert_eq!(p.new_session_role(), None, "a session role that is not declared is ignored");
        p.project["roles"] = serde_json::json!({"developer": {}});
        assert_eq!(p.new_session_role().as_deref(), Some("developer"), "one role: it is the one");
        assert_eq!(p.pickable_roles(), vec!["developer"]);
        p.bot_role = Some("nightwatch".into());
        p.bot_role_source = Some("/work/sandbar.project".into());
        assert_eq!(p.bot_roles(), vec!["nightwatch"], "a declared bot role is the only entry");
        assert_eq!(p.bot_role_origin(), crate::model::BotRoleSource::ProjectFile("/work/sandbar.project".into()));
        p.bot_role = None;
        p.project["sessions"] = json!({"bot_role": "nightwatch"});
        p.file = "/work/sandbar.project".into();
        assert_eq!(p.bot_role(), "nightwatch", "an older project view without the field still reads the declaration");
        assert_eq!(p.bot_role_origin(), crate::model::BotRoleSource::ProjectFile("/work/sandbar.project".into()));
        let wfs = ps[0].workflows();
        assert_eq!(wfs.iter().map(|w| w.key.as_str()).collect::<Vec<_>>(), vec!["quickdev", "record"]);
        assert!(wfs[0].asks_approval() && !wfs[1].asks_approval());
        assert_eq!(ps[0].verifications(), vec![("tests".into(), "a".into())]);
    }

    #[test]
    fn merged_roles_come_from_the_top_level_in_the_servers_order() {
        let p: Project = serde_json::from_value(json!({
            "id": "demo",
            "session_role": "assistant",
            "roles": {"assistant": {}, "bot": {"builtin": true}, "developer": {}, "reviewer": {}},
            "project": {"roles": {"developer": {}, "reviewer": {}}}
        })).unwrap();
        assert_eq!(p.roles(), vec!["assistant", "bot", "developer", "reviewer"], "the merged view, not the declaration's roles");
        assert_eq!(p.new_session_role().as_deref(), Some("assistant"));
        assert_eq!(p.bot_role(), "bot");
        assert_eq!(p.bot_roles(), vec!["bot"]);
    }

    #[test]
    fn a_declared_bot_role_is_the_only_bot_role_the_sheet_offers() {
        let mut p: Project = serde_json::from_value(json!({
            "id": "demo",
            "roles": {"bot": {}, "nightwatch": {}},
            "project": {"sessions": {"bot_role": "nightwatch"}}
        })).unwrap();
        assert_eq!(p.bot_roles(), vec!["nightwatch"]);
        p.bot_role = Some("bot".into());
        assert_eq!(p.bot_role(), "bot");
    }

    #[test]
    fn a_response_over_the_body_limit_is_too_large_not_unreachable() {
        let big = "x".repeat(11 * 1024 * 1024);
        let server = MockServer::start(move |req| {
            if req.path.starts_with("/v1/tasks/t1/diff") {
                (200, "text/plain", big.clone())
            } else {
                (200, "application/json", format!("{{\"pad\":\"{big}\"}}"))
            }
        });
        let c = client(&server);
        let e = c.task("t1").unwrap_err();
        assert!(e.is_refusal("response-too-large"), "unexpected error: {e:?}");
        assert_eq!(e.code(), "response-too-large");
        assert_eq!(crate::state::plain_error(&e), "the changes are too large to show");
        let de = c.diff("t1", "app").unwrap_err();
        assert!(de.is_refusal("response-too-large"), "unexpected diff error: {de:?}");
    }

    #[test]
    fn a_refusal_keeps_its_name() {
        let m = MockServer::start(|_| (409, "application/json", r#"{"error":"session-busy","message":"a session turn is running against project demo (session 261201-abcd); land it after the turn ends"}"#.into()));
        let e = client(&m).new_task("demo", "t", "", Some("record")).unwrap_err();
        assert!(e.is_refusal("session-busy"));
        assert_eq!(e.message(), "a session turn is running against project demo (session 261201-abcd); land it after the turn ends");
        assert_eq!(e.to_string(), "409 session-busy: a session turn is running against project demo (session 261201-abcd); land it after the turn ends");
    }

    #[test]
    fn a_body_that_is_not_the_shape_is_bad() {
        let m = MockServer::start(|_| (200, "application/json", r#"{"nope":1}"#.into()));
        assert!(matches!(client(&m).projects(), Err(ApiError::Bad(_))));
    }

    #[test]
    fn models_read_both_entry_shapes_and_the_session_model_is_set() {
        let m = MockServer::start(move |req| match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/v1/models") => (200, "application/json", r#"{"models":["deepseek-v4-flash",{"id":"gpt-5","provider":"openai"},{"nope":1}]}"#.into()),
            ("PATCH", "/v1/sessions/s1") => {
                assert_eq!(serde_json::from_str::<Value>(&req.body).unwrap(), json!({"model": "gpt-5"}));
                (200, "application/json", r#"{"id":"s1","model":"gpt-5"}"#.into())
            }
            _ => (404, "application/json", "{}".into()),
        });
        let c = client(&m);
        let ms = c.models().unwrap();
        assert_eq!(ms.iter().map(|x| (x.id.as_str(), x.provider.as_deref())).collect::<Vec<_>>(), vec![("deepseek-v4-flash", None), ("gpt-5", Some("openai"))]);
        assert_eq!(c.set_model("s1", "gpt-5").unwrap()["model"], "gpt-5");
        assert!(parse_models(&json!("x")).is_none());
        assert!(parse_models(&json!(["a"])).is_some(), "a bare list is accepted too");
    }

    #[test]
    fn a_models_entry_reads_its_health_and_one_without_it_still_parses() {
        let m = MockServer::start(|req| {
            assert_eq!((req.method.as_str(), req.path.as_str()), ("GET", "/v1/models"));
            (200, "application/json", r#"{"models":[{"id":"glm-5.4","vision":true,"health":{"state":"degraded","routes":[{"route":"zai-a/glm-5.4","state":"healthy","marked_until":null},{"route":"zai-b/glm-5.4","state":"marked","marked_until":1797230180}]}},{"id":"zai-a/glm-5.4","vision":true,"health":{"state":"healthy","routes":[{"route":"zai-a/glm-5.4","state":"healthy","marked_until":null}]}},{"id":"old-shape","object":"model"},{"id":"odd-health","health":"not a report"},"plain"]}"#.into())
        });
        let ms = client(&m).models().unwrap();
        let ids: Vec<&str> = ms.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["glm-5.4", "zai-a/glm-5.4", "old-shape", "odd-health", "plain"]);
        let health = ms[0].health.as_ref().expect("the entry carries its health");
        assert_eq!(health.state, "degraded");
        assert_eq!(
            health.routes,
            vec![
                crate::gateway::RouteHealth { route: "zai-a/glm-5.4".into(), state: "healthy".into(), marked_until: None, last_call: None },
                crate::gateway::RouteHealth { route: "zai-b/glm-5.4".into(), state: "marked".into(), marked_until: Some(1_797_230_180), last_call: None },
            ],
            "the routes come as the answer gives them, a mark's end as epoch seconds"
        );
        assert_eq!(ms[1].health.as_ref().map(|h| h.state.as_str()), Some("healthy"));
        for (why, entry) in [("an entry without the key", &ms[2]), ("a health that is not a report", &ms[3]), ("a plain string entry", &ms[4])] {
            assert!(entry.health.is_none(), "{why} has no health: nothing is guessed");
        }
        assert_eq!((ms[2].id.as_str(), ms[4].id.as_str(), ms[3].provider.as_deref()), ("old-shape", "plain", None), "the rest of each entry reads as before");
    }

    #[test]
    fn the_three_reports_are_asked_with_their_fixed_parameters_and_a_refusal_keeps_the_gateway_s_words() {
        let m = MockServer::start(move |req| match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/v1/gateway/reports/health") => (200, "application/json", r#"{"now":1797230000,"sources":[{"source":"zai-a","routes":[{"route":"zai-a/glm-5.4","state":"healthy","marked_until":null,"failures_in_window":0,"last_call":null,"last_probe":null}]}]}"#.into()),
            ("GET", "/v1/gateway/reports/usage?by=model&since=1797143600&until=1797230000") => (400, "application/json", r#"{"error":{"message":"unknown parameter","type":"gateway_error"}}"#.into()),
            ("GET", "/v1/gateway/reports/latency?since=1797143600&until=1797230000") => (502, "application/json", r#"{"error":"gateway reports unreachable"}"#.into()),
            _ => (404, "application/json", r#"{"error":"no-such-route","message":"not asked for"}"#.into()),
        });
        let c = client(&m);
        let health = c.gateway_health().unwrap();
        assert_eq!(health.routes().map(|r| r.route.as_str()).collect::<Vec<_>>(), ["zai-a/glm-5.4"], "health takes no parameter");
        let refused = c.gateway_usage(Cut::Model, 1_797_143_600, 1_797_230_000).unwrap_err();
        assert!(matches!(&refused, ApiError::Refused { status: 400, code, message } if code == "gateway_error" && message == "unknown parameter"), "a 400 is the gateway's own error: {refused:?}");
        assert_eq!(crate::state::plain_error(&refused), "unknown parameter", "the words the block shows");
        let unreachable = c.gateway_latency(1_797_143_600, 1_797_230_000).unwrap_err();
        assert!(unreachable.is_refusal("gateway reports unreachable"), "a 502 is the control plane's sentence: {unreachable:?}");
        assert_eq!(crate::state::plain_error(&unreachable), "gateway reports unreachable");
        assert_eq!(c.gateway_usage(Cut::Bot, 1, 2).unwrap_err().message(), "not asked for", "any other answer keeps its own words");
        let odd = MockServer::start(|_| (418, "text/plain", "short and stout".into()));
        assert_eq!(client(&odd).gateway_health().unwrap_err().message(), "short and stout");
    }

    #[test]
    fn ending_a_session_posts_to_the_end_route_and_deleting_it_uses_the_delete_route() {
        let m = MockServer::start(move |req| match (req.method.as_str(), req.path.as_str()) {
            ("POST", "/v1/sessions/s1/end") => (200, "application/json", r#"{"id":"s1","ended":true,"ended_now":true}"#.into()),
            ("DELETE", "/v1/sessions/s1") => (200, "application/json", r#"{"id":"s1","deleted":true,"ended_now":false}"#.into()),
            _ => (404, "application/json", r#"{"error":"no-such-route","message":"no such route"}"#.into()),
        });
        let c = client(&m);
        let ended = c.end_session("s1").unwrap();
        assert_eq!((ended["ended"].clone(), ended["ended_now"].clone()), (json!(true), json!(true)), "End is its own route: it never deletes");
        assert_eq!(c.delete_session("s1").unwrap()["deleted"], json!(true));
        let refused = MockServer::start(|_| (500, "application/json", r#"{"error":"session-delete-failed","message":"session s1 has ended but is not deleted, and stays in the list: removing the transcript failed: cannot remove /d/s1"}"#.into()));
        let e = client(&refused).delete_session("s1").unwrap_err();
        assert!(e.is_refusal("session-delete-failed") && e.message().contains("removing the transcript failed"), "the refusal reaches the window whole: {e}");
    }

    #[test]
    fn setting_bot_delivery_patches_the_delivery_route_with_the_chosen_mode() {
        let m = MockServer::start(move |req| {
            assert_eq!((req.method.as_str(), req.path.as_str()), ("PATCH", "/v1/bots/night%20watch/delivery"));
            let body: Value = serde_json::from_str(&req.body).unwrap();
            assert_eq!(body, json!({"delivery_mode": "task-pr"}));
            (200, "application/json", r#"{"name":"night watch","delivery_mode":"task-pr"}"#.into())
        });
        assert_eq!(client(&m).set_bot_delivery("night watch", "task-pr").unwrap(), "task-pr");
    }

    #[test]
    fn clearing_a_goal_posts_an_empty_goal_to_the_bots_goal_route_and_names_the_project_alone() {
        let m = MockServer::start(move |req| {
            assert_eq!((req.method.as_str(), req.path.as_str()), ("POST", "/v1/bots/night%20watch/goal"), "the route is the CLI's, with the name in its path");
            let body: Value = serde_json::from_str(&req.body).unwrap();
            assert_eq!(body, json!({"goal": "", "project": "harbor"}), "an empty goal clears it; no actor is named, so the host is taken for the caller");
            (200, "application/json", r#"{"name":"night watch","session":"s1","goal":null}"#.into())
        });
        assert_eq!(client(&m).clear_bot_goal("harbor", "night watch").unwrap(), BotGoal { name: "night watch".into(), session: "s1".into(), goal: None });
        let refused = MockServer::start(|_| (409, "application/json", r#"{"error":"goal-refused","message":"bot nightwatch cannot change its own goal; a person sets it with sandbar bot goal"}"#.into()));
        let e = client(&refused).clear_bot_goal("harbor", "nightwatch").unwrap_err();
        assert!(e.is_refusal("goal-refused") && e.message().contains("cannot change its own goal"), "the refusal reaches the window whole: {e}");
        let old = MockServer::start(|_| (404, "application/json", r#"{"error":"no-such-route","message":"POST /v1/bots/nightwatch/goal"}"#.into()));
        assert!(client(&old).clear_bot_goal("harbor", "nightwatch").unwrap_err().is_refusal("no-such-route"), "an older control plane's missing route is said, not swallowed");
    }

    #[test]
    fn a_sessions_wakes_are_read_with_their_summary_and_their_times() {
        let m = MockServer::start(|req| {
            assert_eq!((req.method.as_str(), req.path.as_str()), ("GET", "/v1/sessions/s1/subscriptions"));
            (200, "application/json", r#"[{"id":"261208-sub1","session":"s1","source":{"kind":"time","name":"tick"},"condition":{"mode":"interval","seconds":600},"condition_summary":"every 600 s","prompt":"look","created_by":"host","active":true,"state":"open","next_due_at":"2026-12-10T03:00:00Z","last_fired_at":null,"coalesced":2},{"id":"261208-sub2","source":{"kind":"task"},"condition":{"event":"waiting","owned_only":true},"condition_summary":"a task stops and waits (my tasks)","prompt":"answer it","active":false,"state":"expired","coalesced":0}]"#.into())
        });
        let subs = client(&m).subscriptions("s1").unwrap();
        assert_eq!(subs.len(), 2);
        assert_eq!(subs[0].id, "261208-sub1");
        assert_eq!(subs[0].kind(), "time");
        assert_eq!(subs[0].condition_summary, "every 600 s");
        assert!(subs[0].active);
        assert_eq!(subs[0].next_due_at.as_deref(), Some("2026-12-10T03:00:00Z"));
        assert_eq!(subs[0].last_fired_at, None);
        assert_eq!(subs[0].coalesced, 2);
        assert_eq!(subs[1].kind(), "task");
        assert!(!subs[1].active);
        assert_eq!(subs[1].state, "expired");

        let old = MockServer::start(|_| (404, "application/json", r#"{"error":"no-such-route","message":"GET /v1/sessions/s1/subscriptions"}"#.into()));
        assert!(client(&old).subscriptions("s1").unwrap_err().is_refusal("no-such-route"), "an older control plane has no route, and the caller says nothing rather than guessing");
    }

    #[test]
    fn nothing_listening_is_unreachable() {
        let e = Client::new("http://127.0.0.1:1/v1").status().unwrap_err();
        assert!(matches!(e, ApiError::Unreachable(_)));
        assert_eq!(e.code(), "unreachable");
    }

    #[test]
    fn the_stream_hands_every_frame_over_as_it_arrives() {
        let body = "event: text\ndata: \"hel\"\n\nevent: text\ndata: \"lo\"\n\nevent: tool\ndata: {\"phase\":\"start\",\"name\":\"read\",\"summary\":\"calc.py\",\"description\":\"Read the calc script\",\"arguments\":{\"path\":\"calc.py\"}}\n\nevent: context\ndata: {\"used_tokens\":60183,\"window_tokens\":1000000,\"turns\":3,\"summarised_tokens\":0}\n\nevent: session\ndata: {\"id\":\"pi-1\"}\n\nevent: steered\ndata: {\"text\":\"go left\"}\n\nevent: queued\ndata: {\"text\":\"waiting\"}\n\nevent: job\ndata: {\"id\":7,\"phase\":\"start\",\"summary\":\"sleep 40 && echo done\",\"started_ms\":1700000000000}\n\nevent: job\ndata: {\"id\":7,\"phase\":\"end\",\"summary\":\"job 7 finished · exit 0 · last 1 line:\\ndone\",\"started_ms\":1700000000000}\n\nevent: tool\ndata: {\"phase\":\"end\",\"name\":\"read\",\"summary\":\"calc.py\"}\n\nevent: attachment\ndata: {\"id\":\"att-9\",\"name\":\"render.png\",\"media_type\":\"image/png\",\"size\":72,\"note\":\"the render\",\"path\":\"/d/att-9.png\"}\n\nevent: done\ndata: {\"status\":\"done\",\"usage\":{\"input\":10,\"output\":2,\"cached\":0},\"turns\":3}\n\n";
        let m = MockServer::start(move |_| (200, "text/event-stream", body.into()));
        let got = Arc::new(std::sync::Mutex::new(Vec::new()));
        let g2 = got.clone();
        let reply = client(&m)
            .stream_message("s1", "hi", &mut |ev| g2.lock().unwrap().push(ev))
            .unwrap();
        assert_eq!(reply, SteerReply::Sent, "a stream means the send opened a turn of its own");
        let got = got.lock().unwrap().clone();
        assert_eq!(
            got,
            vec![
                StreamEvent::Text("hel".into()),
                StreamEvent::Text("lo".into()),
                StreamEvent::Tool { phase: "start".into(), name: "read".into(), summary: "calc.py".into(), description: Some("Read the calc script".into()), arguments: Some(json!({"path":"calc.py"})) },
                StreamEvent::Context(crate::context::Context { used_tokens: 60_183, window_tokens: 1_000_000, turns: 3, summarised_tokens: 0 }),
                StreamEvent::Session("pi-1".into()),
                StreamEvent::Steered("go left".into()),
                StreamEvent::Queued("waiting".into()),
                StreamEvent::Job { id: 7, phase: "start".into(), summary: "sleep 40 && echo done".into(), started_ms: 1_700_000_000_000 },
                StreamEvent::Job { id: 7, phase: "end".into(), summary: "job 7 finished · exit 0 · last 1 line:\ndone".into(), started_ms: 1_700_000_000_000 },
                StreamEvent::Tool { phase: "end".into(), name: "read".into(), summary: "calc.py".into(), description: None, arguments: None },
                StreamEvent::Attachment(crate::sent::SentFile { id: "att-9".into(), name: "render.png".into(), media_type: "image/png".into(), bytes: 72, note: Some("the render".into()), path: "/d/att-9.png".into() }),
                StreamEvent::Done(json!({"status":"done","usage":{"input":10,"output":2,"cached":0},"turns":3})),
            ]
        );
    }

    #[test]
    fn a_refused_turn_is_the_refusal_not_a_stream() {
        let m = MockServer::start(|_| (409, "application/json", r#"{"error":"session-busy","message":"a turn of session s1 is already running; wait for it to end or stop it"}"#.into()));
        let e = client(&m).stream_message("s1", "hi", &mut |_| panic!("no frame expected")).unwrap_err();
        assert!(e.is_refusal("session-busy"));
    }

    #[test]
    fn a_message_sent_while_a_turn_runs_is_steered_or_sent_if_the_turn_ended() {
        // 202: queued into the running turn; no frames, the turn's own stream says `steered`.
        let queued = MockServer::start(|req| {
            assert_eq!((req.method.as_str(), req.path.as_str()), ("POST", "/v1/sessions/s1/messages"));
            assert_eq!(serde_json::from_str::<Value>(&req.body).unwrap()["text"], "go left");
            (202, "application/json", r#"{"id":"s1","status":"steered","text":"go left"}"#.into())
        });
        let mut none = |_: StreamEvent| panic!("a steered message has no stream of its own");
        assert_eq!(client(&queued).steer_message("s1", "go left", &[], &mut none).unwrap(), SteerReply::Steered);

        // The turn had just ended: the server sent it as an ordinary turn and streamed it.
        let sent = MockServer::start(|_| (200, "text/event-stream", "event: text\ndata: \"plain turn\"\n\nevent: done\ndata: {\"status\":\"done\"}\n\n".into()));
        let got = Arc::new(std::sync::Mutex::new(Vec::new()));
        let g2 = got.clone();
        let reply = client(&sent).steer_message("s1", "too late", &[], &mut |ev| g2.lock().unwrap().push(ev)).unwrap();
        assert_eq!(reply, SteerReply::Sent);
        assert_eq!(got.lock().unwrap()[0], StreamEvent::Text("plain turn".into()));

        // Still a refusal when the control plane refuses (an ended session, say).
        let refused = MockServer::start(|_| (409, "application/json", r#"{"error":"session-ended","message":"session s1 has ended"}"#.into()));
        let e = client(&refused).steer_message("s1", "hi", &[], &mut |_| panic!("no frame expected")).unwrap_err();
        assert!(e.is_refusal("session-ended"));
    }

    #[test]
    fn an_ordinary_send_understands_a_steered_answer_and_a_success_is_never_a_refusal() {
        let queued = MockServer::start(|req| {
            assert_eq!((req.method.as_str(), req.path.as_str()), ("POST", "/v1/sessions/s1/messages"));
            (202, "application/json", r#"{"id":"s1","status":"steered","text":"go left"}"#.into())
        });
        let reply = client(&queued).stream_message_with("s1", "go left", &[], &mut |_| panic!("a steered message has no stream of its own")).unwrap();
        assert_eq!(reply, SteerReply::Steered);
        assert_eq!(client(&queued).stream_message("s1", "go left", &mut |_| panic!("no frame expected")).unwrap(), SteerReply::Steered);

        let odd = MockServer::start(|_| (200, "application/json", r#"{"nope":1}"#.into()));
        assert!(matches!(client(&odd).stream_message("s1", "hi", &mut |_| panic!("no frame expected")), Err(ApiError::Bad(_))), "a 2xx that is not a stream or a steer is a bad answer, never a refusal");

        let refused = MockServer::start(|_| (422, "application/json", r#"{"error":"session-refused","message":"the session is not running"}"#.into()));
        let e = client(&refused).stream_message("s1", "hi", &mut |_| panic!("no frame expected")).unwrap_err();
        assert!(e.is_refusal("session-refused"));
        assert_eq!(e.message(), "the session is not running");

        let failed = MockServer::start(|_| (500, "application/json", r#"{"error":"session-failed","message":"the turn could not start"}"#.into()));
        let e = client(&failed).stream_message("s1", "hi", &mut |_| panic!("no frame expected")).unwrap_err();
        assert!(matches!(e, ApiError::Refused { status: 500, .. }) && e.is_refusal("session-failed"), "a 5xx keeps its named refusal: {e:?}");
    }

    #[test]
    fn a_stream_that_ends_in_error_reports_it() {
        let m = MockServer::start(|_| (200, "text/event-stream", "event: error\ndata: \"boom\"\n\n".into()));
        let got = Arc::new(std::sync::Mutex::new(Vec::new()));
        let g2 = got.clone();
        client(&m).stream_message("s1", "hi", &mut |ev| g2.lock().unwrap().push(ev)).unwrap();
        assert_eq!(got.lock().unwrap()[0], StreamEvent::Error("error: \"boom\"".into()));
    }

    #[test]
    fn the_window_is_told_the_server_took_its_message_when_the_stream_opens_and_only_then() {
        let stream = MockServer::start(|_| (200, "text/event-stream", "event: text\ndata: \"hi\"\n\nevent: done\ndata: {\"status\":\"done\"}\n\n".into()));
        let mut frames = Vec::new();
        let reply = client(&stream).stream_message_opened("s1", "hello", &[], &mut |ev| frames.push(ev)).unwrap();
        assert_eq!(reply, SteerReply::Sent);
        assert_eq!(frames.len(), 3, "said once, first, when the 2xx answer is in; then every frame: {frames:?}");
        assert_eq!(frames[0], StreamEvent::Opened, "before any frame of the turn: the server has the message");
        assert!(matches!(frames[1], StreamEvent::Text(_)));

        let queued = MockServer::start(|_| (202, "application/json", r#"{"id":"s1","status":"steered","text":"go left"}"#.into()));
        let mut frames = Vec::new();
        let reply = client(&queued).stream_message_opened("s1", "go left", &[], &mut |ev| frames.push(ev)).unwrap();
        assert_eq!(reply, SteerReply::Steered);
        assert!(frames.is_empty(), "a steer is reported by the answer itself: nothing is said of a stream");

        let refused = MockServer::start(|_| (409, "application/json", r#"{"error":"session-ended","message":"session s1 has ended"}"#.into()));
        let mut frames = Vec::new();
        let e = client(&refused).stream_message_opened("s1", "go left", &[], &mut |ev| frames.push(ev)).unwrap_err();
        assert!(e.is_refusal("session-ended"));
        assert!(frames.is_empty(), "a refusal took nothing: the window is not told it did");

        let plain = MockServer::start(|_| (200, "text/event-stream", "event: text\ndata: \"hi\"\n\nevent: done\ndata: {\"status\":\"done\"}\n\n".into()));
        let mut frames = Vec::new();
        client(&plain).stream_message_with("s1", "hello", &[], &mut |ev| frames.push(ev)).unwrap();
        assert_eq!(frames.len(), 2, "a caller that did not ask to be told gets the frames and only the frames: {frames:?}");
    }

    #[test]
    fn the_queue_is_the_session_s_held_messages_and_a_send_is_steered_a_turn_or_already_gone() {
        let m = MockServer::start(move |req| {
            let body: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
            match (req.method.as_str(), req.path.as_str()) {
                ("POST", "/v1/sessions/s1/queue") => {
                    assert_eq!(body, json!({"text": "go left", "attachments": ["p1"]}), "a hold carries the words and the images: {body}");
                    (200, "application/json", r#"{"queue":[{"id":1,"text":"go left","attachments":["p1"],"queued_at":"2026-12-13T03:14:35Z"}],"revision":1}"#.into())
                }
                ("GET", "/v1/sessions/s1/queue") => (200, "application/json", r#"{"queue":[{"id":1,"text":"go right","attachments":[],"queued_at":"t"}],"revision":2}"#.into()),
                ("PATCH", "/v1/sessions/s1/queue/1") => {
                    assert_eq!(body, json!({"text": "go right"}));
                    (200, "application/json", r#"{"queue":[{"id":1,"text":"go right","attachments":[],"queued_at":"t"}],"revision":3}"#.into())
                }
                ("PATCH", "/v1/sessions/s1/queue") => {
                    assert_eq!(body, json!({"order": [1]}), "the order is the whole queue, as the window sees it");
                    (200, "application/json", r#"{"queue":[],"revision":4}"#.into())
                }
                ("DELETE", "/v1/sessions/s1/queue/1") => (200, "application/json", r#"{"queue":[],"revision":5}"#.into()),
                ("DELETE", "/v1/sessions/s1/queue") => (200, "application/json", r#"{"queue":[],"revision":6}"#.into()),
                ("POST", "/v1/sessions/s1/queue/7/send") => (202, "application/json", r#"{"id":"s1","status":"steered","held":7}"#.into()),
                ("POST", "/v1/sessions/s1/queue/8/send") => (200, "text/event-stream", "event: text\ndata: \"a turn of its own\"\n\nevent: done\ndata: {\"status\":\"done\"}\n\n".into()),
                ("POST", "/v1/sessions/s1/queue/9/send") => (404, "application/json", r#"{"error":"queue-row-missing","message":"session s1 no longer holds message 9","queue":[{"id":2,"text":"and this","attachments":[],"queued_at":"t"}],"revision":7}"#.into()),
                ("POST", "/v1/sessions/s1/queue/5/send") => (409, "application/json", r#"{"error":"session-busy","message":"a turn of session s1 is already running"}"#.into()),
                _ => (404, "application/json", r#"{"error":"no-such-route","message":"?"}"#.into()),
            }
        });
        let c = client(&m);
        let held = c.hold_message("s1", "go left", &["p1".to_owned()]).unwrap();
        assert_eq!((held.queue[0].id, held.queue[0].text.as_str(), held.queue[0].attachments.clone(), held.revision), (1, "go left", vec!["p1".to_owned()], 1));
        assert_eq!(c.load_queue("s1").unwrap().revision, 2);
        assert_eq!(c.edit_queued("s1", 1, "go right").unwrap().queue[0].text, "go right");
        assert_eq!(c.order_queued("s1", &[1]).unwrap().revision, 4);
        assert_eq!(c.delete_queued("s1", 1).unwrap().revision, 5);
        assert_eq!(c.discard_queued("s1").unwrap().revision, 6);
        assert_eq!(c.send_queued("s1", 7, &mut |_| panic!("a steered row opens no stream")).unwrap(), QueuedReply::Steered);
        let mut frames = Vec::new();
        assert_eq!(c.send_queued("s1", 8, &mut |frame| frames.push(frame)).unwrap(), QueuedReply::Sent, "the turn had ended: the row opened a turn of its own and its stream was read");
        assert_eq!(frames.remove(0), QueuedFrame::Began, "the window is told the moment the session takes the row");
        assert!(matches!(frames[0], QueuedFrame::Event(StreamEvent::Text(_))), "then the turn's own frames: {frames:?}");
        let gone = c.send_queued("s1", 9, &mut |_| panic!("a row nobody holds opens no stream")).unwrap();
        assert_eq!(gone, QueuedReply::Gone(Box::new(QueueView { queue: vec![Queued { id: 2, text: "and this".into(), attachments: vec![], queued_at: "t".into() }], revision: 7 })), "the session's queue as it is comes back with the refusal");
        let refused = c.send_queued("s1", 5, &mut |_| panic!("a refused send opens no stream")).unwrap_err();
        assert!(refused.is_refusal("session-busy") && refused.message() == "a turn of session s1 is already running", "{refused}");
    }

    #[test]
    fn diff_and_file_are_text_and_notices_keep_their_name() {
        let m = MockServer::start(|req| match req.path.as_str() {
            "/v1/tasks/t1/diff?repo=app" => (200, "text/plain; charset=utf-8", "--- a\n+++ b\n".into()),
            "/v1/projects/demo/file?repo=app&path=blob.bin" => (415, "application/json", r#"{"error":"file-binary","message":"blob.bin looks like a binary file (NUL bytes); sandbar serves text only","kind":"binary","size":8}"#.into()),
            "/v1/projects/demo/file?repo=app&path=a%20b.txt" => (200, "text/plain", "x".into()),
            "/v1/projects/d%2Fe/files?repo=app&path=src%2Fx" => (200, "application/json", r#"[{"name":"y","kind":"file","size":3}]"#.into()),
            _ => (404, "application/json", r#"{"error":"nope","message":"?"}"#.into()),
        });
        let c = client(&m);
        assert_eq!(c.diff("t1", "app").unwrap(), "--- a\n+++ b\n");
        assert!(c.file("demo", "app", "blob.bin").unwrap_err().is_refusal("file-binary"));
        assert_eq!(c.file("demo", "app", "a b.txt").unwrap(), "x");
        assert_eq!(c.list_dir("d/e", "app", "src/x").unwrap()[0].name, "y");
    }

    #[test]
    fn the_root_files_are_listed_and_read_without_a_repo_and_refusals_keep_their_name() {
        let m = MockServer::start(|req| match req.path.as_str() {
            "/v1/projects/demo/files" => (200, "application/json", r#"[{"name":"README.md","kind":"file","size":3},{"name":"AGENTS.md","kind":"file","link":true}]"#.into()),
            "/v1/projects/demo/files?path=pkg" => (200, "application/json", r#"[{"name":"notes.md","kind":"file","size":2}]"#.into()),
            "/v1/projects/demo/file?path=AGENTS.md" => (200, "text/markdown; charset=utf-8", "# map\n".into()),
            "/v1/projects/demo/file?path=..%2Felsewhere" => (400, "application/json", r#"{"error":"path-outside-project","message":"path \"../elsewhere\" climbs outside the project root"}"#.into()),
            "/v1/projects/demo/file?path=.sandbar%2Fruns%2F261202-abcd%2Fx" => (400, "application/json", r#"{"error":"path-under-sandbar","message":"\".sandbar/runs/261202-abcd/x\" is under .sandbar/, which sandbar never serves"}"#.into()),
            _ => (404, "application/json", r#"{"error":"nope","message":"?"}"#.into()),
        });
        let c = client(&m);
        let root = c.list_dir("demo", "", "").unwrap();
        assert_eq!(root.iter().map(|e| (e.name.as_str(), e.link)).collect::<Vec<_>>(), vec![("README.md", false), ("AGENTS.md", true)]);
        assert_eq!(c.list_dir("demo", "", "pkg").unwrap()[0].name, "notes.md");
        assert_eq!(c.file("demo", "", "AGENTS.md").unwrap(), "# map\n");
        let outside = c.file("demo", "", "../elsewhere").unwrap_err();
        assert!(outside.is_refusal("path-outside-project"));
        assert!(outside.message().contains("project root"));
        let hidden = c.file("demo", "", ".sandbar/runs/261202-abcd/x").unwrap_err();
        assert!(hidden.is_refusal("path-under-sandbar"));
    }

    #[test]
    fn a_dev_frontend_reads_the_dev_directory_and_a_release_frontend_the_plain_one() {
        if std::env::var_os("SANDBAR_HOME").is_some() {
            return; // the explicit override wins, so the platform defaults are not visible here
        }
        let dev = data_dir_for("dev");
        let release = data_dir_for("release");
        assert_ne!(dev, release);
        assert!(dev.to_string_lossy().ends_with("sandbar-dev"), "{}", dev.display());
        assert!(release.to_string_lossy().ends_with("sandbar"), "{}", release.display());
    }

    #[test]
    fn the_hand_over_probe_offers_the_control_against_a_server_that_reads_the_body_first() {
        // A control plane that parses the hand-over body before it looks the task up: an
        // empty `{}` would be refused for the missing owner and the menu would never appear,
        // though the route is there. The probe sends a well-formed take-back instead, and the
        // unknown id answers `task-not-found`.
        let m = MockServer::start(|req| {
            assert_eq!(req.method, "PATCH");
            assert_eq!(req.path, "/v1/tasks/__sandbar-owner-probe__");
            let body: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
            match body.get("owner") {
                Some(Value::Null) => (404, "application/json", r#"{"error":"task-not-found","message":"task \"__sandbar-owner-probe__\" does not exist"}"#.into()),
                _ => (400, "application/json", r#"{"error":"owner-required","message":"send owner: a bot's name, or null to take the task back"}"#.into()),
            }
        });
        assert!(client(&m).owner_change_supported().unwrap(), "the route is there, so the hand-over is offered");
    }

    #[test]
    fn the_hand_over_probe_finds_no_call_on_a_control_plane_without_it() {
        let old = MockServer::start(|_req| (405, "text/plain", String::new()));
        assert!(!client(&old).owner_change_supported().unwrap(), "405: the route is not there");
        let bare = MockServer::start(|_req| (404, "text/plain", String::new()));
        assert!(!client(&bare).owner_change_supported().unwrap(), "a bare 404 is no route, not the task's absence");
        let refused = MockServer::start(|_req| (404, "application/json", r#"{"error":"not-found","message":"no such path"}"#.into()));
        assert!(!client(&refused).owner_change_supported().unwrap(), "a 404 that does not name the task is no hand-over route");
    }

    #[test]
    fn events_long_poll_and_discovery() {
        let m = MockServer::start(|req| {
            assert_eq!(req.path, "/v1/events?since=7");
            (200, "application/json", r#"{"events":[{"id":8,"at":"t","task":"t1","kind":"task","change":{"state":"closed"}}],"next":8}"#.into())
        });
        assert_eq!(client(&m).events(7).unwrap().next, 8);
        let r: ServeRecord = serde_json::from_str(r#"{"pid":1,"port":8790,"api_port":8790}"#).unwrap();
        assert_eq!(r.api_port, Some(8790));
        assert_eq!(enc("a b/c"), "a%20b%2Fc");
    }

    #[test]
    fn a_turn_stream_agent_has_no_global_timeout() {
        let client = Client::new("http://127.0.0.1:1");
        assert_eq!(client.patient.config().timeouts().global, None);
        assert_eq!(client.fast.config().timeouts().global, Some(Duration::from_secs(30)));
    }
}
