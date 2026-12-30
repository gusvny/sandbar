//! A fake control plane for the front-end's real-event tests: one in-process HTTP server
//! whose rows the test can change while the window runs. The fixtures are the shapes the
//! view reads, one of each the host hit: two projects, tasks in every state, files, knowledge
//! entries (one long enough to scroll) and sessions (one ended).
//!
//! This is not a second implementation of the API: an endpoint exists here only because a
//! view asks for it. Anything else answers 404 by name, as an older control plane would.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use crate::model::{Event, EventsPage};
use crate::testsupport::{Answer, MockServer, Request};

mod attach;
mod down;
mod front;
mod goal;
mod http;
mod percent;
mod queue;
mod reports;
mod sent;
pub use queue::FakeQueue;
use http::{not_found, query_param};

const SESSION_PAGE_LIMIT: usize = 200;

/// The mutable rows behind the server.
#[derive(Clone, Default)]
pub struct State {
    /// `GET /v1/projects` rows (id, workspace, times).
    pub projects: Vec<Value>,
    /// `GET /v1/projects/{id}`: the project file.
    pub project_files: BTreeMap<String, Value>,
    /// Task detail rows (the list serves the same objects; a `Task` ignores the extras).
    pub tasks: Vec<Value>,
    pub diffs: BTreeMap<(String, String), String>,
    pub activities: BTreeMap<String, Value>,
    pub sessions: Vec<Value>,
    /// A session's stored messages (`GET /v1/sessions/{id}`).
    pub messages: BTreeMap<String, Vec<Value>>,
    pub subscriptions: BTreeMap<String, Vec<Value>>,
    pub knowledge: BTreeMap<String, Value>,
    /// `(project, repo, path)` -> the file's text.
    pub docs: BTreeMap<(String, String, String), String>,
    /// `(project, repo, dir)` -> the directory listing (`""` is the repository's root).
    pub listings: BTreeMap<(String, String, String), Value>,
    /// `(project, repo)` -> the repository's status (branch and changed paths).
    pub statuses: BTreeMap<(String, String), Value>,
    /// Events not yet handed out; `id`s are assigned when pushed.
    pub events: Vec<Value>,
    pub next_event: u64,
    /// The sessions that refuse a steered message, with the refusal's code and its words
    /// (409, as the control plane answers a turn that has ended under the message).
    pub refusing: BTreeMap<String, (String, String)>,
    /// The sessions whose turn runs: a message sent to one of them answers 202 `steered`
    /// and its stream carries `steered` later, as the control plane's own queue does. (Kept
    /// apart from the session row's `busy`, so a test can say "a turn runs" without making
    /// the window believe it must follow a stream it never opened.)
    pub steering: std::collections::BTreeSet<String>,
    pub queues: BTreeMap<String, FakeQueue>,
    /// `PATCH /v1/tasks/{id}` answers when the control plane has the hand-over call; off
    /// models a control plane older than the ticket that added it.
    pub owner_change: bool,
    /// A task whose hand-over is refused: the id, the named code and the words.
    pub owner_refusal: BTreeMap<String, (String, String)>,
    /// `GET /v1/bots` answers; off models a control plane older than the bots route, which
    /// answers 404 and leaves the project without a New bot and without a hand-over.
    pub bots_route: bool,
    pub reports: reports::Reports,
    pub sent: sent::Sent,
}

/// The fake server and its rows. Cloning the handle is cheap; every clone sees the same rows.
#[derive(Clone)]
pub struct Fake {
    server: Arc<MockServer>,
    state: Arc<Mutex<State>>,
    requests: Arc<Mutex<Vec<String>>>,
    sent: Arc<Mutex<Vec<String>>>,
    goals: Arc<Mutex<Vec<(String, Value)>>>,
}

impl Fake {
    /// Start the server with the fixtures the tests share.
    pub fn start() -> Fake {
        let state = Arc::new(Mutex::new(fixtures()));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let sent = Arc::new(Mutex::new(Vec::new()));
        let goals = Arc::new(Mutex::new(Vec::new()));
        let s = state.clone();
        let log = requests.clone();
        let texts = sent.clone();
        let goal_log = goals.clone();
        let server = MockServer::start(move |req| {
            log.lock().unwrap().push(format!("{} {}", req.method, req.path));
            if req.method == "POST" && req.path.contains("/messages") {
                let body: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
                texts.lock().unwrap().push(body.get("text").and_then(Value::as_str).unwrap_or("").to_owned());
            }
            if req.method == "POST" && req.path.starts_with("/v1/bots/") && req.path.ends_with("/goal") {
                let body: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
                goal_log.lock().unwrap().push((req.path.clone(), body));
            }
            let mut state = s.lock().unwrap();
            if let Some(answer) = queue::answer(&mut state, req, &mut |text| texts.lock().unwrap().push(text)).or_else(|| attach::answer(req)).or_else(|| front::answer(&mut state, req)) {
                return answer;
            }
            if let Some(answer) = post_bot_answer(&mut state, req) {
                return answer;
            }
            if let Some(answer) = goal::answer(&mut state, req) {
                return answer;
            }
            if let Some(answer) = patch_task_answer(&mut state, req) {
                return answer;
            }
            if let Some(answer) = delete_project_answer(&mut state, req) {
                return answer;
            }
            if let Some(answer) = patch_session_answer(&mut state, req) {
                return answer;
            }
            if let Some(answer) = session_end_or_delete_answer(&mut state, req) {
                return answer;
            }
            reports::answer(&state, req).unwrap_or_else(|| answer(&state.clone(), req))
        });
        Fake { server, state, requests, sent, goals }
    }

    /// The API root, as `--api` takes it.
    pub fn api(&self) -> String {
        format!("http://{}/v1", self.server.addr())
    }

    /// Every request the server saw, as `METHOD path`.
    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }

    pub fn held(&self, id: &str) -> Vec<(u64, String)> {
        let state = self.state.lock().unwrap();
        state.queues.get(id).map(|q| q.rows.iter().map(|r| (r.get("id").and_then(Value::as_u64).unwrap_or(0), r.get("text").and_then(Value::as_str).unwrap_or("").to_owned())).collect()).unwrap_or_default()
    }

    /// What each turn's POST carried as `text`, in the order the turns arrived.
    pub fn sent_texts(&self) -> Vec<String> {
        self.sent.lock().unwrap().clone()
    }

    /// The events the window's long poll would read after `since`, as the fake server
    /// stores them (the same shape `GET /v1/events` returns).
    pub fn events_since(&self, since: u64) -> EventsPage {
        let state = self.state.lock().unwrap();
        let events: Vec<Event> = state
            .events
            .iter()
            .filter(|e| e.get("id").and_then(Value::as_u64).is_some_and(|n| n > since))
            .filter_map(|e| serde_json::from_value(e.clone()).ok())
            .collect();
        let next = events.iter().map(|e| e.id).max().unwrap_or(since);
        EventsPage { events, next, first: 1 }
    }

    /// Take a project out of the control plane (the heading must follow without a restart).
    pub fn remove_project(&self, id: &str) {
        let mut state = self.state.lock().unwrap();
        state.projects.retain(|p| p.get("id").and_then(Value::as_str) != Some(id));
        state.project_files.remove(id);
        state.tasks.retain(|t| t.get("project").and_then(Value::as_str) != Some(id));
        state.sessions.retain(|s| s.get("project").and_then(Value::as_str) != Some(id));
        state.next_event += 1;
        let n = state.next_event;
        // The control plane's own shape: the project it was about is the event's task id,
        // and the change says what happened (see the removal route in control/src/api.rs).
        state.events.push(json!({"id": n, "at": now(), "task": id, "kind": "project", "change": {"state": "removed", "canceled": [], "without_history": [], "processes_stopped": 0}}));
    }

    /// Put a project back (the same row shape the fixtures use).
    pub fn add_project(&self, id: &str) {
        let mut state = self.state.lock().unwrap();
        if state.projects.iter().any(|p| p.get("id").and_then(Value::as_str) == Some(id)) {
            return;
        }
        state.projects.push(project_row(id));
        state.project_files.insert(id.to_owned(), project_file(id));
        state.next_event += 1;
        let n = state.next_event;
        state.events.push(json!({"id": n, "at": now(), "task": id, "kind": "project", "change": {"state": "added"}}));
    }

    /// A turn starts (or ends) in a session, as another client's turn would.
    pub fn set_session_busy(&self, id: &str, busy: bool) {
        let mut state = self.state.lock().unwrap();
        for s in state.sessions.iter_mut() {
            if s.get("id").and_then(Value::as_str) == Some(id) {
                s["busy"] = json!(busy);
            }
        }
    }

    pub fn set_session_work(&self, id: &str, work: Value) {
        let mut state = self.state.lock().unwrap();
        for s in state.sessions.iter_mut() {
            if s.get("id").and_then(Value::as_str) == Some(id) {
                s["work"] = work.clone();
            }
        }
    }

    /// The control plane refuses the next hand-over of a task with these words.
    pub fn refuse_assign(&self, id: &str, code: &str, message: &str) {
        let mut state = self.state.lock().unwrap();
        state.owner_refusal.insert(id.to_owned(), (code.to_owned(), message.to_owned()));
    }

    /// A control plane older than the hand-over call: `PATCH /v1/tasks/{id}` is not there.
    pub fn without_owner_change(&self) {
        self.state.lock().unwrap().owner_change = false;
    }

    /// A control plane older than the bots route: `GET /v1/bots` is not there, so the view
    /// offers neither New bot nor a hand-over.
    pub fn without_bots(&self) {
        self.state.lock().unwrap().bots_route = false;
    }

    /// The bot rows `GET /v1/bots` would list for a project.
    pub fn bots_of(&self, project: &str) -> Vec<Value> {
        let state = self.state.lock().unwrap();
        bot_rows(&state, project)
    }

    pub fn set_subscriptions(&self, id: &str, rows: Vec<Value>) {
        self.state.lock().unwrap().subscriptions.insert(id.to_owned(), rows);
    }

    /// Change a session's permission in the control plane, as another client would: the
    /// next `GET /v1/sessions` lists it with the new permission (the header must follow).
    pub fn set_session_permission(&self, id: &str, permission: &str) {
        let mut state = self.state.lock().unwrap();
        for s in state.sessions.iter_mut() {
            if s.get("id").and_then(Value::as_str) == Some(id) {
                s["permission"] = json!(permission);
            }
        }
    }

    pub fn set_session_models(&self, id: &str, models: &[&str], model: Option<&str>) {
        let mut state = self.state.lock().unwrap();
        for s in state.sessions.iter_mut() {
            if s.get("id").and_then(Value::as_str) == Some(id) {
                s["models_available"] = json!(models);
                if let Some(m) = model {
                    s["model"] = json!(m);
                }
            }
        }
    }

    pub fn set_bot_goal(&self, id: &str, goal: &str) {
        goal::set(&mut self.state.lock().unwrap(), id, goal);
    }

    /// End a session in the control plane: `GET /v1/sessions` lists it with `ended`.
    pub fn end_session(&self, id: &str) {
        let mut state = self.state.lock().unwrap();
        for s in state.sessions.iter_mut() {
            if s.get("id").and_then(Value::as_str) == Some(id) {
                s["ended"] = json!(true);
                s["ended_at"] = json!(now());
                s["busy"] = json!(false);
            }
        }
    }

    pub fn delete_session(&self, id: &str) {
        let mut state = self.state.lock().unwrap();
        let req = Request { method: "DELETE".into(), path: format!("/v1/sessions/{id}"), body: String::new() };
        let _ = session_end_or_delete_answer(&mut state, &req);
    }

    /// Append one stored message to a session (the row `GET /v1/sessions/{id}` carries).
    pub fn push_message(&self, session: &str, role: &str, text: &str, status: Option<&str>) {
        let mut state = self.state.lock().unwrap();
        let rows = state.messages.entry(session.to_owned()).or_default();
        let id = rows.len() as i64 + 1;
        let mut row = json!({"id": id, "at": now(), "role": role, "text": text});
        if let Some(status) = status {
            row["status"] = json!(status);
        }
        rows.push(row);
    }

    /// Move a project's workspace (the row and the project file agree): a test that needs
    /// a workspace whose files exist on this machine.
    pub fn set_workspace(&self, project: &str, workspace: &str) {
        let mut state = self.state.lock().unwrap();
        for p in state.projects.iter_mut() {
            if p.get("id").and_then(Value::as_str) == Some(project) {
                p["workspace"] = json!(workspace);
            }
        }
        if let Some(file) = state.project_files.get_mut(project) {
            file["workspace"] = json!(workspace);
        }
    }

    pub fn push_knowledge_entry(&self, project: &str, entry: Value) {
        let mut state = self.state.lock().unwrap();
        if let Some(entries) = state.knowledge.get_mut(project).and_then(|k| k.get_mut("entries")).and_then(Value::as_array_mut) {
            entries.push(entry);
        }
    }

    pub fn set_listing(&self, project: &str, repo: &str, dir: &str, rows: Value) {
        self.state.lock().unwrap().listings.insert((project.to_owned(), repo.to_owned(), dir.to_owned()), rows);
    }

    /// Append a task (a test that needs a second waiting row, say).
    pub fn push_task(&self, task: Value) {
        self.state.lock().unwrap().tasks.push(task);
    }

    /// Replace a task's activity rows (`GET /v1/tasks/{id}/activities`): a round that
    /// finished with its time and usage, a check that ran.
    pub fn set_activities(&self, id: &str, rows: Value) {
        self.state.lock().unwrap().activities.insert(id.to_owned(), rows);
    }

    /// Say that a session's turn runs: a message sent to it (with a turn already streaming
    /// in the window) answers 202 `steered` instead of opening a turn of its own, so the
    /// window's steering queue is exercised as it is against the real control plane.
    pub fn set_steering(&self, id: &str, steering: bool) {
        let mut state = self.state.lock().unwrap();
        if steering {
            state.steering.insert(id.to_owned());
        } else {
            state.steering.remove(id);
        }
    }

    /// Say that a session's running turn refuses a message sent to it, with the control
    /// plane's words: the 409 the window must say and keep the message for.
    pub fn refuse_steering(&self, id: &str, code: &str, message: &str) {
        self.state.lock().unwrap().refusing.insert(id.to_owned(), (code.to_owned(), message.to_owned()));
    }

    /// How much of the model's window a session's conversation occupies (the `context`
    /// object the session view carries): the composer's footer reads it.
    pub fn set_session_context(&self, id: &str, used_tokens: u64, window_tokens: u64) {
        let mut state = self.state.lock().unwrap();
        for s in state.sessions.iter_mut() {
            if s.get("id").and_then(Value::as_str) == Some(id) {
                s["context"] = json!({"used_tokens": used_tokens, "window_tokens": window_tokens, "turns": 3});
            }
        }
    }

    /// The stored messages a session's detail returns (`GET /v1/sessions/{id}`): a test
    /// that needs a transcript with tool calls, long results or a failure.
    pub fn set_messages(&self, id: &str, messages: Vec<Value>) {
        self.state.lock().unwrap().messages.insert(id.to_owned(), messages);
    }

    /// Append a running task with the fields the rail's row reads (a test that needs the
    /// list long enough to scroll). `modified_at` also orders it among the other running
    /// tasks: newest first.
    pub fn push_running_task(&self, project: &str, id: &str, title: &str, modified_at: &str) {
        self.state.lock().unwrap().tasks.push(json!({
            "id": id, "project": project, "title": title, "desc": "A running task.",
            "state": "running", "workflow": "quickdev", "created_by": "host",
            "created_at": modified_at, "modified_at": modified_at,
            "worktrees": [{"repo": "app", "branch": format!("task/{id}"), "base_commit": "b0", "commit": null}]
        }));
    }

    pub fn push_queued_task(&self, project: &str, id: &str, title: &str, owner: &str, place: i64, running: i64, max: i64, since: &str) {
        let reason = format!("queued since {}: {running} running, at most {max} · {} in line", crate::strings::clock(since), crate::strings::ordinal(place));
        self.state.lock().unwrap().tasks.push(json!({
            "id": id, "project": project, "title": title, "desc": "A task waiting for a slot.",
            "state": "queued", "workflow": "quickdev", "created_by": owner, "owner": owner,
            "created_at": since, "modified_at": since,
            "worktrees": [{"repo": "app", "branch": format!("bot/{owner}"), "base_commit": "b0", "commit": null}],
            "slot": {"waiting": true, "running": running, "max": max, "place": place, "since": since, "reason": reason},
            "reason": reason
        }));
    }

    pub fn push_bot_running_task(&self, project: &str, id: &str, title: &str, owner: &str, modified_at: &str) {
        self.state.lock().unwrap().tasks.push(json!({
            "id": id, "project": project, "title": title, "desc": "A running task.",
            "state": "running", "workflow": "quickdev", "created_by": owner, "owner": owner,
            "created_at": modified_at, "modified_at": modified_at,
            "worktrees": [{"repo": "app", "branch": format!("bot/{owner}"), "base_commit": "b0", "commit": null}]
        }));
    }

    /// (the two fixture builders above are kept side by side: one for the rail, one for the detail)
    /// Append the task of an agent that stopped with questions: it waits for a person and
    /// its reason carries the summary and the questions, in the control plane's shape.
    pub fn push_blocked_task(&self, id: &str, project: &str, summary: &str, questions: &[&str]) {
        let mut reason = format!("run_agent ended with status \"blocked\": {summary}\nOpen questions:");
        for q in questions {
            reason.push_str(&format!("\n- {q}"));
        }
        self.push_task(json!({
            "id": id, "project": project, "title": "Ship the divider", "desc": "The change the agent made before it stopped.",
            "state": "awaiting_ruling", "workflow": "quickdev", "created_by": "host",
            "created_at": now(), "modified_at": now(),
            "reason": reason,
            "approval": {"required": true, "waiting": true, "waiting_for": "round", "changes": [], "verifications": []}
        }));
    }

    /// Append the task of a round that stalled (261203-l6S0): nothing was reviewed, the
    /// worktree holds what the round left, and the task waits for a person to continue it
    /// or reject it. The control plane's shape: `waiting_for: "round"`.
    pub fn push_stalled_task(&self, id: &str, project: &str, reason: &str) {
        self.push_task(json!({
            "id": id, "project": project, "title": "Chat pane: the newest message above the composer", "desc": "The change the stalled round was making.",
            "state": "awaiting_ruling", "workflow": "quickdev", "created_by": "host",
            "created_at": now(), "modified_at": now(),
            "reason": reason,
            "worktrees": [{"repo": "app", "branch": format!("task/{id}"), "base_commit": "b0", "commit": null}],
            "approval": {"required": true, "waiting": true, "waiting_for": "round", "changes": [], "verifications": []}
        }));
    }

    /// Append the task of a round that died on the model provider's 429 usage limit (the
    /// four tasks of 261204: rytB, WEA3, 7kSH, p6xS): nothing was reviewed, the worktree
    /// holds the round's uncommitted work, and the task waits to be continued. The control
    /// plane's shape since 261203-cYsS: the wait is read from the task's rows
    /// (`waiting_for: "round"`, where it used to be reported as an approval one), the reason
    /// says what stopped the round in the control plane's words, and `stop` carries the
    /// classification with the provider's reset time. Returns the reason, as the band says it.
    pub fn push_quota_task(&self, id: &str, project: &str, reset_at: &str) -> String {
        let reason = format!(
            "run_agent ended with status \"failed\" (infrastructure: the model provider's usage limit, which resets at {reset_at}): agent: http error 429: {{\"error\":{{\"code\":\"1308\",\"message\":\"Usage limit reached for 5 hour. Your limit will reset at {reset_at}\"}}}}"
        );
        self.push_task(json!({
            "id": id, "project": project, "title": "Non-blocking bash for every agent", "desc": "The change the failed round was making, uncommitted in its worktree.",
            "state": "awaiting_ruling", "workflow": "quickdev", "created_by": "host",
            "created_at": now(), "modified_at": now(),
            "reason": reason,
            "worktrees": [{"repo": "app", "branch": format!("task/{id}"), "base_commit": "b0", "commit": null}],
            "approval": {"required": true, "waiting": true, "waiting_for": "round", "stop": {"class": "infrastructure", "reset_at": reset_at}, "changes": [], "verifications": []}
        }));
        reason
    }

    /// Append a task whose blocking review is being reworked: the developer round runs,
    /// the task waits for nobody, and the only action is cancel.
    pub fn push_reworking_task(&self, id: &str, project: &str) {
        self.push_task(json!({
            "id": id, "project": project, "title": "Fix the divider's width", "desc": "The rework the review asked for.",
            "state": "rework", "workflow": "quickdev", "created_by": "host",
            "created_at": now(), "modified_at": now(),
            "worktrees": [{"repo": "app", "branch": format!("task/{id}"), "base_commit": "b0", "commit": "c4"}],
            "approval": {"required": true, "waiting": false, "changes": [], "verifications": [{"id": "tests", "status": "green"}]},
            "review": {"rounds": 1, "blocking_now": 1, "findings": [
                {"blocking": true, "file": "src/rail.rs", "line": 42, "title": "The drag writes the width on every move", "detail": "The width is written on each mouse move.", "spec_quote": "", "reproduction": ""}
            ], "notes": []}
        }));
    }

    /// Append the task the host saw (261203-qNPm): four review rounds, a blocking finding in
    /// round 1 and another in round 3 (a round 2 that stopped between them), each fixed by
    /// its rework and not reported again by the completed review after it, a clean round 4,
    /// and the landing approval's wait (`waiting_for: "approval"`). The control plane's view
    /// since 261204-xh26: every finding carries where it stands across the rounds; the two
    /// are resolved, and nothing blocks now.
    pub fn push_resolved_review_task(&self, id: &str, project: &str) {
        let first = "The workspace path guard serves arbitrary files when the workspace is empty";
        let second = "The live-page cache is not invalidated when the project workspace changes";
        self.push_task(json!({
            "id": id, "project": project, "title": "Confine what the page serves to the workspace", "desc": "The change four review rounds judged.",
            "state": "awaiting_ruling", "workflow": "quickdev", "created_by": "host",
            "created_at": now(), "modified_at": now(),
            "worktrees": [{"repo": "app", "branch": format!("task/{id}"), "base_commit": "b0", "commit": "c7"}],
            "approval": {"required": true, "waiting": true, "waiting_for": "approval", "changes": [], "verifications": [{"id": "tests", "status": "green"}]},
            "review": {"rounds": 4, "blocking_now": 0, "findings": [
                {"blocking": true, "file": "ui/core/src/live.rs", "line": 171, "title": first,
                 "detail": "`within` falls back to the workspace path it was given, which may be empty.",
                 "spec_quote": "", "reproduction": "", "disposition": "fixed",
                 "round": 1, "rounds": [1], "status": "resolved", "resolved_round": 3},
                {"blocking": true, "file": "ui/src/ui/live.rs", "line": 290, "title": second,
                 "detail": "The cache key leaves the workspace path out.",
                 "spec_quote": "", "reproduction": "", "disposition": "fixed",
                 "round": 3, "rounds": [3], "status": "resolved", "resolved_round": 4}
            ]}
        }));
    }

    /// Append a task that waits at the approval gate after a clean review: the review ran,
    /// found nothing blocking, and the approve lands it (`waiting_for: "approval"`).
    pub fn push_clean_task(&self, id: &str, project: &str) {
        self.push_task(json!({
            "id": id, "project": project, "title": "Sort the rail", "desc": "Put the waiting tasks above the running ones.",
            "state": "awaiting_ruling", "workflow": "quickdev", "created_by": "host",
            "created_at": now(), "modified_at": now(),
            "worktrees": [{"repo": "app", "branch": format!("task/{id}"), "base_commit": "b0", "commit": "c9"}],
            "approval": {"required": true, "waiting": true, "waiting_for": "approval", "changes": [], "verifications": [{"id": "tests", "status": "green"}]},
            "review": {"rounds": 1, "blocking_now": 0, "findings": [], "notes": []}
        }));
    }

    /// Append a task whose round an infrastructure interruption stopped and whose control
    /// plane is resuming by itself: running, with the resuming attempt the task view and the
    /// chat card say in words. Nothing waits for a person, so its one action is cancel.
    pub fn push_resuming_task(&self, id: &str, project: &str, attempt: i64, limit: i64) {
        self.push_task(json!({
            "id": id, "project": project, "title": "Resume the divider work", "desc": "A round the model connection broke in, resumed by the control plane.",
            "state": "running", "workflow": "quickdev", "created_by": "host",
            "created_at": now(), "modified_at": now(),
            "detail": format!("interrupted · resuming (attempt {attempt} of {limit})"),
            "resuming": {"attempt": attempt, "limit": limit},
            "approval": {"required": true, "waiting": false, "changes": [], "verifications": []},
            "worktrees": [{"repo": "app", "branch": format!("task/{id}"), "base_commit": "b0", "commit": null}]
        }));
    }

    /// Name the tasks a session opened, as the control plane's session view does
    /// (`tasks_created`): the chat shows a card for each.
    pub fn set_session_tasks_created(&self, session: &str, ids: &[&str]) {
        let mut state = self.state.lock().unwrap();
        for s in state.sessions.iter_mut() {
            if s.get("id").and_then(Value::as_str) == Some(session) {
                s["tasks_created"] = json!(ids);
            }
        }
    }

    /// Append a waiting task whose four panes all have something to say: six changed files
    /// over three repositories (+128 −41), three declared checks of which one is red (2/3),
    /// a clean review, and a ledger with four steps. The tab values are the numbers a test
    /// reads: `6 files · +128 −41`, `2/3` in red, and `4 steps`.
    pub fn push_tabs_task(&self, id: &str, project: &str) {
        self.push_task(json!({
            "id": id, "project": project, "title": "Four panes", "desc": "The task whose panes all have something to say.",
            "state": "awaiting_ruling", "workflow": "quickdev", "created_by": "host",
            "created_at": ago(2400), "modified_at": ago(60),
            "worktrees": [{"repo": "app", "branch": format!("task/{id}"), "base_commit": "b0", "commit": "c9"}],
            "approval": {
                "required": true, "waiting": true, "waiting_for": "approval",
                "changes": [
                    {"repo": "app", "branch": format!("task/{id}"), "commit": "c9", "additions": 120, "deletions": 38,
                     "files": [{"path": "src/rail.rs", "additions": 60, "deletions": 20}, {"path": "src/live.rs", "additions": 51, "deletions": 15}, {"path": "src/old.rs", "additions": 9, "deletions": 3}]},
                    {"repo": "lib", "branch": format!("task/{id}"), "commit": "c9", "additions": 8, "deletions": 3,
                     "files": [{"path": "src/one.rs", "additions": 8, "deletions": 3}, {"path": "src/two.rs", "additions": 0, "deletions": 0}]},
                    {"repo": "docs", "branch": format!("task/{id}"), "commit": "c9", "additions": 0, "deletions": 0,
                     "files": [{"path": "notes.md", "additions": 0, "deletions": 0}]}
                ],
                "verifications": [
                    {"id": "control-tests", "repo": "sandbar", "status": "green"},
                    {"id": "gateway-tests", "repo": "sandbar-gateway", "status": "red", "error": "one test failed"},
                    {"id": "no-secrets", "repo": "sandbar", "status": "green"}
                ]
            },
            "review": {"rounds": 1, "blocking_now": 0, "findings": []}
        }));
        self.set_activities(id, json!([
            {"id": 1, "task_id": id, "kind": "agent", "round": 1, "started_at": ago(2400), "status": "done", "elapsed_s": 600.0, "attempt": 1,
             "tokens": {"input": 1_200_000, "output": 21_000, "cached": 1_100_000}, "turns": 12, "result": {"model": "deepseek-v4-flash"}},
            {"id": 2, "task_id": id, "kind": "verify:control-tests", "round": 1, "started_at": ago(1200), "status": "green", "elapsed_s": 169.0, "attempt": 1, "result": {"repo": "sandbar"}},
            {"id": 3, "task_id": id, "kind": "verify:gateway-tests", "round": 1, "started_at": ago(1000), "status": "red", "elapsed_s": 42.0, "attempt": 1, "result": {"repo": "sandbar-gateway"}},
            {"id": 4, "task_id": id, "kind": "verify:no-secrets", "round": 1, "started_at": ago(900), "status": "green", "elapsed_s": 3.0, "attempt": 1, "result": {"repo": "sandbar"}},
            {"id": 5, "task_id": id, "kind": "review", "round": 1, "started_at": ago(800), "status": "done", "elapsed_s": 284.0, "attempt": 1, "result": {"blocking": 0}},
            {"id": 6, "task_id": id, "kind": "approval", "round": 1, "started_at": ago(60), "attempt": 1}
        ]));
    }

    /// Append the task of a stop after a red check: closed, with the reason the control plane
    /// recorded and the checks it declared (one red with its error, one green).
    pub fn push_red_check_task(&self, id: &str, project: &str, reason: &str) {
        self.push_task(json!({
            "id": id, "project": project, "title": "Repository structure, step 2: a Cargo workspace",
            "desc": "The change the checks judged.",
            "state": "closed", "close_state": "failed", "workflow": "quickdev", "created_by": "host",
            "created_at": ago(2200), "modified_at": ago(60),
            "reason": reason,
            "approval": {
                "required": true, "waiting": false, "changes": [],
                "verifications": [
                    {"id": "no-secrets", "repo": "sandbar", "status": "red", "error": "the built-in tool panicked on a multibyte character"},
                    {"id": "control-tests", "repo": "sandbar", "status": "green"}
                ]
            }
        }));
        // The rows the checks wrote: the agent's round, then each check's own row.
        self.set_activities(id, json!([
            {"id": 1, "task_id": id, "kind": "agent", "round": 1, "started_at": ago(2200), "status": "done", "elapsed_s": 1500.0, "attempt": 1},
            {"id": 2, "task_id": id, "kind": "verify:no-secrets", "round": 1, "started_at": ago(650), "status": "red", "elapsed_s": 0.2, "attempt": 1,
             "reason": "the built-in tool panicked on a multibyte character", "result": {"repo": "sandbar"}},
            {"id": 3, "task_id": id, "kind": "verify:control-tests", "round": 1, "started_at": ago(640), "status": "green", "elapsed_s": 169.0, "attempt": 1, "result": {"repo": "sandbar"}}
        ]));
    }

    /// Make a task's state what the control plane says now (the row the rail lists). A task
    /// no longer running has no live round any more: the view stops carrying it, as the
    /// control plane's does once the round's row is finished.
    pub fn set_task_state(&self, id: &str, state_name: &str, close_state: Option<&str>) {
        self.update_task(id, |t| {
            t["state"] = json!(state_name);
            t["close_state"] = close_state.map(|c| json!(c)).unwrap_or(Value::Null);
            t["modified_at"] = json!(now());
            if !matches!(state_name, "running" | "rework") {
                t["live"] = Value::Null;
            }
        });
    }

    /// Change a task's row as the control plane would (its review once a round is over, its
    /// live state as the round moves): the next read of the list or the detail shows it.
    pub fn update_task(&self, id: &str, change: impl Fn(&mut Value)) {
        let mut state = self.state.lock().unwrap();
        for t in state.tasks.iter_mut() {
            if t.get("id").and_then(Value::as_str) == Some(id) {
                change(t);
            }
        }
    }

    /// The live state of a running round as the control plane's view carries it (the same
    /// shape the fixtures' running task has): for a test that needs a round of its own.
    pub fn running_live(&self, elapsed_s: f64, files: &[(&str, &str, u64, u64)]) -> Value {
        running_live(elapsed_s, files)
    }

    /// Append the task of 261203-lqdj as its ledger had it while its third round ran: the
    /// first round done and reviewed, the second failed, the person continued (the approval
    /// row says `continued`, never `approved`), the third round running. Its review has one
    /// round done and still blocks. The Steps read the rows: Work in progress, Review waiting
    /// for round 3, Approval neutral, `Continued (round 3)`.
    pub fn push_continued_task(&self, id: &str, project: &str) {
        let mut live = running_live(118.0, &[("src/rail.rs", "modified", 6, 2)]);
        live["round"] = json!(3);
        live["activity_id"] = json!(5);
        live["started_at"] = json!(ago(118));
        // The control plane's own timeline for these rows: the open stage current, the rest
        // pending (the fold reads the rows instead; see `timeline`).
        live["timeline"] = json!([
            {"id": "worked", "status": "current", "elapsed_s": 118.0},
            {"id": "checks", "status": "pending"}, {"id": "review", "status": "pending"},
            {"id": "approval", "status": "pending"}, {"id": "land", "status": "pending"}, {"id": "history", "status": "pending"}
        ]);
        self.push_task(json!({
            "id": id, "project": project, "title": "Steps timeline: a step reads its own row", "desc": "The third round of a task whose second round failed and was continued.",
            "state": "running", "workflow": "quickdev", "created_by": "host",
            "created_at": ago(1500), "modified_at": now(),
            "worktrees": [{"repo": "app", "branch": format!("task/{id}"), "base_commit": "b0", "commit": null}],
            "approval": {"required": true, "waiting": false, "decision": "continue", "changes": [], "verifications": []},
            "review": {"rounds": 1, "blocking_now": 1, "findings": [
                {"blocking": true, "file": "src/rail.rs", "line": 42, "title": "The drag writes the width on every move", "detail": "The width is written on each mouse move.", "spec_quote": "", "reproduction": ""}
            ], "notes": []},
            "live": live
        }));
        self.set_activities(id, json!([
            {"id": 1, "task_id": id, "kind": "agent", "round": 1, "started_at": ago(1500), "status": "done", "elapsed_s": 600.0, "attempt": 1,
             "tokens": {"input": 1_200_000, "output": 21_000, "cached": 1_100_000}, "turns": 12, "result": {"model": "deepseek-v4-flash"}},
            {"id": 2, "task_id": id, "kind": "review", "round": 1, "started_at": ago(880), "status": "done", "elapsed_s": 284.0, "attempt": 1,
             "result": {"blocking": 1, "findings": [{"blocking": true, "file": "src/rail.rs", "line": 42, "title": "The drag writes the width on every move"}]}},
            {"id": 3, "task_id": id, "kind": "agent", "round": 2, "started_at": ago(590), "status": "failed", "elapsed_s": 120.0, "attempt": 1,
             "reason": "agent: http error 429: usage limit reached", "result": {"cause": "infrastructure", "round": 2}},
            {"id": 4, "task_id": id, "kind": "approval", "round": 1, "started_at": ago(470), "status": "continued", "elapsed_s": 0.0, "attempt": 1,
             "result": {"decision": "continue"}},
            {"id": 5, "task_id": id, "kind": "agent", "round": 3, "started_at": ago(118), "attempt": 1}
        ]));
    }

    /// Append a task that landed after the person approved it: closed as completed, with the
    /// rows a landing writes (the approval row says `approved`).
    pub fn push_landed_task(&self, id: &str, project: &str) {
        self.push_task(json!({
            "id": id, "project": project, "title": "Steps timeline: an approval that was approved", "desc": "A task whose review was clean and whose person approved.",
            "state": "closed", "close_state": "completed", "workflow": "quickdev", "created_by": "host",
            "created_at": ago(3000), "modified_at": ago(60),
            "worktrees": [{"repo": "app", "branch": format!("task/{id}"), "base_commit": "b0", "commit": "c9"}],
            "approval": {"required": true, "waiting": false, "decision": "approve", "changes": [], "verifications": [{"id": "tests", "status": "green"}]},
            "review": {"rounds": 1, "blocking_now": 0, "findings": [], "notes": []}
        }));
        self.set_activities(id, json!([
            {"id": 1, "task_id": id, "kind": "agent", "round": 1, "started_at": ago(3000), "status": "done", "elapsed_s": 900.0, "attempt": 1,
             "tokens": {"input": 2_000_000, "output": 30_000, "cached": 1_800_000}, "turns": 14},
            {"id": 2, "task_id": id, "kind": "verify:tests", "round": 1, "started_at": ago(2090), "status": "green", "elapsed_s": 90.0, "attempt": 1},
            {"id": 3, "task_id": id, "kind": "review", "round": 1, "started_at": ago(2000), "status": "done", "elapsed_s": 300.0, "attempt": 1, "result": {"blocking": 0}},
            {"id": 4, "task_id": id, "kind": "approval", "round": 1, "started_at": ago(1700), "status": "approved", "elapsed_s": 0.0, "attempt": 1,
             "result": {"decision": "approve"}},
            {"id": 5, "task_id": id, "kind": "land", "round": 1, "started_at": ago(120), "status": "green", "elapsed_s": 1.3, "attempt": 1},
            {"id": 6, "task_id": id, "kind": "close", "round": 1, "started_at": ago(60), "status": "completed", "elapsed_s": 0.1, "attempt": 1}
        ]));
    }

    /// Append a task whose review round failed: the round after a clean first round stopped
    /// on the provider, so the task waits for a person to continue it. Its Review step is red.
    pub fn push_failed_review_task(&self, id: &str, project: &str) {
        let reason = "run_review ended with status \"failed\" (infrastructure: the model provider's usage limit): review: http error 429: usage limit reached";
        self.push_task(json!({
            "id": id, "project": project, "title": "Steps timeline: a review that failed", "desc": "The task whose reviewer's round died on the provider.",
            "state": "awaiting_ruling", "workflow": "quickdev", "created_by": "host",
            "created_at": ago(2000), "modified_at": ago(100),
            "reason": reason,
            "worktrees": [{"repo": "app", "branch": format!("task/{id}"), "base_commit": "b0", "commit": "c4"}],
            "approval": {"required": true, "waiting": true, "waiting_for": "round", "stop": {"class": "infrastructure", "reset_at": null}, "changes": [], "verifications": [{"id": "tests", "status": "green"}]}
        }));
        self.set_activities(id, json!([
            {"id": 1, "task_id": id, "kind": "agent", "round": 1, "started_at": ago(2000), "status": "done", "elapsed_s": 700.0, "attempt": 1,
             "tokens": {"input": 1_500_000, "output": 25_000, "cached": 1_300_000}, "turns": 11},
            {"id": 2, "task_id": id, "kind": "verify:tests", "round": 1, "started_at": ago(1300), "status": "green", "elapsed_s": 80.0, "attempt": 1},
            {"id": 3, "task_id": id, "kind": "review", "round": 1, "started_at": ago(1200), "status": "failed", "elapsed_s": 95.0, "attempt": 1,
             "reason": "http error 429: usage limit reached", "result": {"cause": "infrastructure", "report": {"error": "review: http error 429: usage limit reached"}}},
            {"id": 4, "task_id": id, "kind": "approval", "round": 1, "started_at": ago(100), "attempt": 1, "reason": reason}
        ]));
    }

    pub fn push_review_record_task(&self, id: &str, project: &str) {
        let first = "The workspace guard serves any file when the workspace is empty";
        let changed_test = "The snapshot test goes red when the fixture changes";
        let note = "the commit body should name the gate";
        let experiment = "Changed `within` in the copy to return true for an empty workspace (ui/core/src/live.rs:171); ran `cd ui && cargo test --locked --features ui-tests`; the test `serves_only_the_workspace` failed with `served == /etc/passwd`.";
        let test_red = "I changed the test; the red is the test's, not the product's: I edited the expected path in the copy and ran `cargo test -p sandbar-ui-core`, which went red on the path I had just written.";
        self.push_task(json!({
            "id": id, "project": project, "title": "Confine what the page serves to the workspace", "desc": "The change two review rounds judged.",
            "state": "awaiting_ruling", "workflow": "quickdev", "created_by": "host",
            "created_at": ago(2400), "modified_at": ago(60),
            "worktrees": [{"repo": "app", "branch": format!("task/{id}"), "base_commit": "b0", "commit": "c2"}],
            "approval": {"required": true, "waiting": true, "waiting_for": "approval", "changes": [], "verifications": [{"id": "tests", "status": "green"}]},
            "review": {
                "rounds": 2, "blocking_now": 0,
                "findings": [
                    {"blocking": true, "file": "ui/core/src/live.rs", "line": 171, "title": first,
                     "detail": "`within` falls back to the workspace path it was given, which may be empty.",
                     "spec_quote": "The page serves only files inside the workspace.",
                     "reproduction": experiment, "disposition": "fixed", "answer": "the guard rejects an empty workspace",
                     "round": 1, "rounds": [1], "status": "resolved", "resolved_round": 2},
                    {"blocking": false, "file": "ui/core/src/live.rs", "line": 240, "title": changed_test,
                     "detail": "A remark, not a blocker.", "spec_quote": "", "reproduction": test_red,
                     "round": 1, "rounds": [1], "status": "resolved", "resolved_round": 2}
                ],
                "notes": [
                    {"round": 1, "file": "", "line": 0, "title": note, "detail": "The body names the ticket but not the gate that ran."}
                ]
            }
        }));
        self.set_activities(id, json!([
            {"id": 1, "task_id": id, "kind": "agent", "round": 1, "started_at": ago(2400), "status": "done", "elapsed_s": 600.0, "attempt": 1, "turns": 12},
            {"id": 2, "task_id": id, "kind": "review", "round": 1, "started_at": ago(1700), "status": "done", "elapsed_s": 284.0, "attempt": 1, "turns": 14,
             "result": {"blocking": 1, "non_blocking": 1, "note_count": 1, "report": {"summary": "Read the changed files and proved the guard in a copy."}}},
            {"id": 3, "task_id": id, "kind": "agent", "round": 2, "started_at": ago(1300), "status": "done", "elapsed_s": 300.0, "attempt": 1, "turns": 9, "result": {"rework": true}},
            {"id": 4, "task_id": id, "kind": "review", "round": 2, "started_at": ago(900), "status": "done", "elapsed_s": 61.5, "attempt": 1, "turns": 6,
             "result": {"blocking": 0, "non_blocking": 0, "note_count": 0, "report": {"summary": "Read the change again; the guard now rejects an empty workspace."}}},
            {"id": 5, "task_id": id, "kind": "approval", "round": 2, "started_at": ago(60), "attempt": 1}
        ]));
    }
}

/// `PATCH /v1/sessions/{id}` as the control plane answers it: the change is kept on the
/// session row (title, model, permission) and the row is returned, as the session view.
fn patch_session_answer(state: &mut State, req: &Request) -> Option<Answer> {
    if req.method != "PATCH" {
        return None;
    }
    let seg: Vec<&str> = req.path.trim_start_matches('/').split('/').collect();
    if seg.len() != 3 || seg[0] != "v1" || seg[1] != "sessions" {
        return None;
    }
    let id = seg[2];
    let body: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
    let Some(s) = state.sessions.iter_mut().find(|s| s.get("id").and_then(Value::as_str) == Some(id)) else {
        return Some((404, "application/json", json!({"error": "session-not-found", "message": format!("session {id:?} does not exist")}).to_string()));
    };
    for key in ["title", "model", "permission"] {
        if let Some(v) = body.get(key) {
            s[key] = v.clone();
        }
    }
    Some((200, "application/json", s.clone().to_string()))
}

/// The bot rows `GET /v1/bots` serves, from the bot sessions the fixtures hold.
fn bot_rows(state: &State, project: &str) -> Vec<Value> {
    state
        .sessions
        .iter()
        .filter(|s| s.get("project").and_then(Value::as_str) == Some(project))
        .filter(|s| s.get("kind").and_then(Value::as_str) == Some("bot"))
        .map(|s| {
            let id = s.get("id").and_then(Value::as_str).unwrap_or("");
            let name = s.get("bot_name").and_then(Value::as_str).or_else(|| s.get("title").and_then(Value::as_str)).unwrap_or("");
            let owned = state
                .tasks
                .iter()
                .filter(|t| t.get("project").and_then(Value::as_str) == Some(project))
                .filter(|t| t.get("owner").and_then(Value::as_str) == Some(name))
                .count();
            let ended = s.get("ended").and_then(Value::as_bool).unwrap_or(false);
            json!({
                "id": id, "name": name, "project": project,
                "role": s.get("role").cloned().unwrap_or(json!("")),
                "model": s.get("model").cloned().unwrap_or(json!("")),
                "goal": s.get("bot_goal").cloned().unwrap_or(Value::Null),
                "kind": "bot", "ended": ended, "open": !ended, "tasks_owned": owned,
                "work": s.get("work").cloned().unwrap_or(Value::Null),
            })
        })
        .collect()
}

/// `POST /v1/bots`: a bot session. The goal is one optional line: absent or empty stores none
/// (`null`), the way the control plane stores NULL (261205-1EkY). A name already used in the
/// project is refused by name, as the control plane refuses it; the sheet shows the words.
fn post_bot_answer(state: &mut State, req: &Request) -> Option<Answer> {
    if req.method != "POST" || req.path != "/v1/bots" {
        return None;
    }
    let body: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
    let project = body.get("project").and_then(Value::as_str).unwrap_or("harbor").to_owned();
    let role = body.get("role").and_then(Value::as_str).unwrap_or("developer").to_owned();
    let name = body.get("name").and_then(Value::as_str).unwrap_or("").trim().to_owned();
    let goal = body.get("goal").and_then(Value::as_str).unwrap_or("").trim().to_owned();
    let model = body.get("model").and_then(Value::as_str).unwrap_or("deepseek-v4-flash").to_owned();
    if name.is_empty() {
        return Some((400, "application/json", json!({"error":"bot-refused","message":"a bot needs a non-empty name"}).to_string()));
    }
    let taken = state.sessions.iter().any(|s| {
        s.get("project").and_then(Value::as_str) == Some(project.as_str())
            && s.get("kind").and_then(Value::as_str) == Some("bot")
            && s.get("bot_name").and_then(Value::as_str) == Some(name.as_str())
    });
    if taken {
        let message = format!("a bot named {name:?} already exists in project {project:?}");
        return Some((409, "application/json", json!({"error":"bot-name-taken","message":message}).to_string()));
    }
    let id = std::iter::once("s-new-bot".to_owned()).chain((2..).map(|n| format!("s-new-bot-{n}"))).find(|id| state.sessions.iter().all(|s| s["id"] != *id)).unwrap_or_default();
    state.sessions.push(json!({
        "id": id, "project": project, "role": role, "title": name, "kind": "bot",
        "bot_name": name, "bot_goal": if goal.is_empty() { Value::Null } else { json!(goal) }, "model": model,
        "created_at": now(), "ended": false, "busy": false, "permission": "workspace-write",
    }));
    let row = bot_rows(state, &project).into_iter().find(|b| b.get("id").and_then(Value::as_str) == Some(id.as_str())).unwrap_or(Value::Null);
    Some((200, "application/json", row.to_string()))
}

/// `PATCH /v1/tasks/{id} {"owner": <bot> | null}`: hand a task over or take it back. A
/// control plane older than the call answers 405; a frozen probe id answers `task-not-found`.
fn patch_task_answer(state: &mut State, req: &Request) -> Option<Answer> {
    if req.method != "PATCH" {
        return None;
    }
    let path = req.path.split_once('?').map(|(p, _)| p).unwrap_or(req.path.as_str());
    let seg: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    if seg.len() != 3 || seg[0] != "v1" || seg[1] != "tasks" {
        return None;
    }
    if !state.owner_change {
        return Some((405, "application/json", json!({"error":"method-not-allowed","message":"PATCH /v1/tasks/{id} does not exist on this control plane"}).to_string()));
    }
    let id = seg[2];
    // The body is read before the task, as a real handler's JSON extractor does: a probe
    // that sent no owner would be refused here, though the route is there.
    let body: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
    let owner = match body.get("owner") {
        Some(Value::String(s)) if !s.trim().is_empty() => Value::String(s.trim().to_owned()),
        Some(_) => Value::Null,
        None => return Some((400, "application/json", json!({"error":"owner-required","message":"a hand-over names the owner (a bot's name), or null to take the task back"}).to_string())),
    };
    if !state.tasks.iter().any(|t| t.get("id").and_then(Value::as_str) == Some(id)) {
        return Some((404, "application/json", json!({"error":"task-not-found","message":format!("task {id:?} does not exist")}).to_string()));
    }
    if let Some((code, message)) = state.owner_refusal.remove(id) {
        return Some((403, "application/json", json!({"error":code,"message":message}).to_string()));
    }
    let mut task = None;
    for t in state.tasks.iter_mut() {
        if t.get("id").and_then(Value::as_str) == Some(id) {
            t["owner"] = owner.clone();
            task = Some(t.clone());
        }
    }
    state.next_event += 1;
    let n = state.next_event;
    let row = json!({
        "id": 10_000 + n, "task_id": id, "kind": "owner", "started_at": now(),
        "status": "finished", "result": {"owner": owner, "actor": "host"},
    });
    match state.activities.get_mut(id).and_then(Value::as_array_mut) {
        Some(rows) => rows.push(row),
        None => {
            state.activities.insert(id.to_owned(), json!([row]));
        }
    }
    Some((200, "application/json", task.unwrap_or(Value::Null).to_string()))
}

/// `DELETE /v1/projects/{id}` as the control plane answers it: a refusal that names the
/// open tasks unless `?force=true`, which cancels them first and then removes the project.
fn delete_project_answer(state: &mut State, req: &Request) -> Option<Answer> {
    if req.method != "DELETE" {
        return None;
    }
    let (path, query) = match req.path.split_once('?') {
        Some((p, q)) => (p, q),
        None => (req.path.as_str(), ""),
    };
    let seg: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    if seg.len() != 3 || seg[0] != "v1" || seg[1] != "projects" {
        return None;
    }
    let id = seg[2];
    let force = query_param(query, "force").is_some_and(|f| f == "true" || f == "1");
    if !state.projects.iter().any(|p| p.get("id").and_then(Value::as_str) == Some(id)) {
        return Some((404, "application/json", json!({"error": "project-not-found", "message": format!("project {id:?} is not registered")}).to_string()));
    }
    let open: Vec<String> = state
        .tasks
        .iter()
        .filter(|t| t.get("project").and_then(Value::as_str) == Some(id) && t.get("close_state").is_none_or(Value::is_null))
        .filter_map(|t| t.get("id").and_then(Value::as_str).map(str::to_owned))
        .collect();
    if !open.is_empty() && !force {
        let message = format!("project {id:?} has {} open task(s): {}; close or cancel them first, or pass --force", open.len(), open.join(", "));
        return Some((409, "application/json", json!({"error": "project-has-open-tasks", "message": message}).to_string()));
    }
    let mut canceled = Vec::new();
    for task in state.tasks.iter_mut() {
        if task.get("project").and_then(Value::as_str) == Some(id) && task.get("close_state").is_none_or(Value::is_null) {
            task["state"] = json!("closed");
            task["close_state"] = json!("canceled");
            if let Some(task_id) = task.get("id").and_then(Value::as_str) {
                canceled.push(task_id.to_owned());
            }
        }
    }
    state.projects.retain(|p| p.get("id").and_then(Value::as_str) != Some(id));
    state.project_files.remove(id);
    state.next_event += 1;
    let n = state.next_event;
    state.events.push(json!({"id": n, "at": now(), "task": id, "kind": "project", "change": {"state": "removed", "canceled": canceled, "without_history": [], "processes_stopped": 0}}));
    Some((200, "application/json", json!({"id": id, "removed": true, "canceled": canceled, "without_history": [], "processes_stopped": 0}).to_string()))
}

fn session_end_or_delete_answer(state: &mut State, req: &Request) -> Option<Answer> {
    let path = req.path.split('?').next().unwrap_or("");
    let seg: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let ends = req.method == "POST" && seg.len() == 4 && seg[0] == "v1" && seg[1] == "sessions" && seg[3] == "end";
    let deletes = req.method == "DELETE" && seg.len() == 3 && seg[0] == "v1" && seg[1] == "sessions";
    if !ends && !deletes {
        return None;
    }
    let id = seg[2];
    let Some(at) = state.sessions.iter().position(|s| s.get("id").and_then(Value::as_str) == Some(id)) else {
        return Some(not_found(req));
    };
    if ends {
        let was_ended = state.sessions[at]["ended"].as_bool() == Some(true);
        let s = &mut state.sessions[at];
        s["ended"] = json!(true);
        s["ended_at"] = json!(now());
        s["busy"] = json!(false);
        s["ended_now"] = json!(!was_ended);
        s["messages"] = json!(state.messages.get(id).cloned().unwrap_or_default());
        return Some((200, "application/json", s.to_string()));
    }
    let project = state.sessions[at]["project"].clone();
    state.sessions.remove(at);
    state.messages.remove(id);
    state.next_event += 1;
    let n = state.next_event;
    state.events.push(json!({"id": n, "at": now(), "task": id, "kind": "session", "change": {"state": "deleted", "project": project}}));
    Some((200, "application/json", json!({"id": id, "deleted": true, "ended_now": false}).to_string()))
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

thread_local! {
    static HELD_NOW_MS: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
}

pub fn held_now_ms() -> Option<i64> {
    HELD_NOW_MS.with(|held| held.get())
}

pub fn hold_now_ms(now: Option<i64>) {
    HELD_NOW_MS.with(|held| held.set(now));
}

/// `secs` seconds before now, as the timestamps are: the waiting task was opened a few
/// minutes ago, so its cost strip reads a sensible length.
fn ago(secs: i64) -> String {
    (chrono::Utc::now() - chrono::Duration::seconds(secs)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn project_row(id: &str) -> Value {
    json!({"id": id, "workspace": format!("/tmp/sandbar-fixtures/{id}"), "created_at": "2026-01-01T00:00:00Z", "last_opened_at": "2026-01-02T00:00:00Z"})
}

fn project_file(id: &str) -> Value {
    json!({
        "id": id,
        "name": id,
        "workspace": format!("/tmp/sandbar-fixtures/{id}"),
        "session_role": "developer",
        "roles": {
            "assistant": {"agent": "pi", "permission": "workspace-write", "builtin": true},
            "bot": {"agent": "pi", "permission": "workspace-write", "builtin": true},
            "developer": {"agent": "pi", "model": "glm-5.4", "permission": "workspace-write", "builtin": true},
            "nightwatch": {"agent": "pi", "model": "deepseek-v4-flash", "permission": "workspace-write", "builtin": false, "declared_in": format!("/tmp/sandbar-fixtures/{id}/sandbar.project")},
            "reviewer": {"agent": "pi", "model": "deepseek-v4-flash", "permission": "read-only", "builtin": true}
        },
        "bot_role": "nightwatch",
        "bot_role_source": format!("/tmp/sandbar-fixtures/{id}/sandbar.project"),
        "project": {
            "file": format!("/tmp/sandbar-fixtures/{id}/sandbar.project"),
            "repositories": [{"id": "app"}],
            "roles": {"developer": {}, "reviewer": {}, "nightwatch": {"model": "deepseek-v4-flash"}},
            "workflows": {
                "quickdev": {"definition": "builtin.quickdev", "approve": "landing"},
                "record": {"definition": "builtin.land-only"}
            },
            "verifications": [{"id": "tests", "repo": "app"}],
            "knowledges": [{"id": "notes", "path": "app/knowledge"}],
            "history_as_knowledge": {"repo": "app", "path": "history"}
        }
    })
}

/// The long description of a waiting task: enough that the waiting sentence would sit below
/// the fold of a 900 px window if the view put the description before it.
fn long_description() -> String {
    let mut out = String::from("Make the divider between the centre and the rail follow the mouse and keep the width it was left at.\n\n");
    for i in 1..=8 {
        out.push_str(&format!("Paragraph {i}: the drag must be live while the button is held, the width must stay between the two panes' minimums, and the value must be written once the drag ends rather than on every move.\n\n"));
    }
    out.push_str("Keep every word of the interface in the string table.");
    out
}

/// The reply of the session the chat's layout is read from: a paragraph long enough to run
/// past a line of the chat column at any width, a code block, and a table of six columns with
/// long cells (wider than the column at 1440 px, so it scrolls sideways).
pub fn divider_summary() -> String {
    let mut out = String::from(
        "The divider between the centre and the rail follows the mouse while the button is held and keeps the width it was left at. This paragraph is long enough to run past one line of the chat column at any window width, so the measure the prose is given can be read from it.\n\n```rust\nlet w = railgrip::dragged_width(x0, w0, x);\nlet w = railgrip::clamp_rail_width(w, window_width);\n```\n\n| Part | File | Lines | Before | After | Notes |\n|---|---|---|---|---|---|\n| clamp | `ui/core/src/railgrip.rs` | 66 | 31 | 35 | The width stays between the rail's minimum and the centre's |\n| grip | `ui/src/ui/app.rs` | 612 | 590 | 622 | Listeners are registered at paint, so the drag sees every move |\n| reducer | `ui/core/src/state.rs` | 4047 | 4030 | 4047 | The live width is kept apart from the saved one |\n",
    );
    out.push_str("\nEvery word of the interface stays in the string table.\n");
    out
}

/// The first words of the mixed transcript's long paragraph, the code and the table: how
/// the tests and the pictures find them.
pub const FIN_PARAGRAPH: &str = "The chat column now starts after the sidebar's gutter";
pub const FIN_CODE: &str = "let column = pane.width().min(COLUMN_MAX);";
pub const FIN_TABLE_HEAD: &str = "Check";
pub const FIN_USER: &str = "请把对话栏改成靠左对齐";

/// The transcript of the session the chat pane's layout is read from (the host's defects of
/// 261203, all in one screen): a long user message mixing Chinese and Latin, a reply whose
/// first block is a paragraph long enough to run past the measure, then a failed group of
/// tool calls, a code block and a six-column table, and more paragraphs after it; a short
/// exchange; and a last reply of three paragraphs. Long enough to scroll at 900 × 700.
pub fn mixed_transcript() -> Vec<Value> {
    let user_long = format!(
        "{FIN_USER}，并且保留大约 100 个字符的正文宽度，代码块、表格和工具行可以占满整列，最宽 1400 px。The newest message must never hide behind the composer, the Copy control must never sit on the text, and the transcript must keep its bottom padding. 这一条消息足够长，要折成好几行，才能看出气泡换行后是不是还完整。"
    );
    let reply = format!(
        "{FIN_PARAGRAPH} and grows with the pane up to a maximum; the prose keeps a readable measure of about one hundred characters at the column's left, while code blocks, tables and tool rows span the column. This paragraph is long enough to run past one line of the measure at every window width, so the measure, the Copy control's place to the right of it and the left edge of the text can all be read from it.\n\n```rust\n{FIN_CODE}\nlet gutter = pane.left() + GUTTER_LEFT;\n```\n\n| Check | Where | Before | After | Width | Notes |\n|---|---|---|---|---|---|\n| column | `ui/src/ui/chat.rs` | centred | left | 1400 px | Starts after the sidebar's 32 px gutter |\n| padding | `ui/src/ui/chat.rs` | 12 px | composer + 24 px | — | The newest message clears the composer |\n| Copy | `ui/src/ui/chat.rs` | over the text | right of the measure | 56 px | Never over text |\n\nEvery word of the interface stays in the string table, and every control stays where the first frame put it."
    );
    let last = "The transcript follows the pane now: when the composer grows (a status line, an attached image, a second line of text) the list goes to its end again, and the reader who scrolled up is left where they are.\n\nThe Copy control of a reply sits to the right of the first block, in the pane's right gutter when the column is narrower than the measure and inside the column when it is wider.\n\nWhat remains on the right of the column is empty; on the left there is nothing but the sidebar's gutter.";
    vec![
        json!({"id": 1, "at": "2026-01-02T11:00:00Z", "role": "user", "text": user_long}),
        json!({"id": 2, "at": "2026-01-02T11:00:20Z", "role": "assistant", "text": reply, "status": "done", "usage": {"input": 2400, "output": 900, "cached": 2000}, "turns": 1,
               "tool_calls": [
                   {"id": "c1", "name": "read", "arguments": {"path": "ui/src/ui/chat.rs"}, "result": "read ui/src/ui/chat.rs", "is_error": false},
                   {"id": "c2", "name": "bash", "arguments": {"command": "cargo test --locked --features ui-tests --test real_events"}, "result": "error: test failed\n  the newest message was behind the composer", "is_error": true},
                   {"id": "c3", "name": "edit", "arguments": {"path": "ui/src/ui/chat.rs"}, "result": "edited ui/src/ui/chat.rs", "is_error": false}
               ]}),
        json!({"id": 3, "at": "2026-01-02T11:01:00Z", "role": "user", "text": "And the Copy control?"}),
        json!({"id": 4, "at": "2026-01-02T11:01:10Z", "role": "assistant", "text": last, "status": "done", "usage": {"input": 800, "output": 400, "cached": 600}, "turns": 1}),
    ]
}

/// A Markdown body long enough that three wheel ticks are needed to reach its last line.
fn scrolled_body() -> String {
    let mut out = String::from("---\ntitle: \"Reader Scroll Spec\"\ncategory: spec\nstatus: final\nupdated: 2026-12-01\n---\n\n# Reader Scroll Spec\n\nThe reader must scroll with the wheel. Every paragraph below is a line of the document the host read.\n\n");
    for i in 1..=12 {
        out.push_str(&format!(
            "Paragraph {i}. The document is longer than the window, so the reader keeps the text in a scrolling column and the wheel moves it. This paragraph exists so that the last one is not on screen until the reader has been scrolled.\n\n"
        ));
    }
    out.push_str("The last paragraph of the reader: three wheel ticks brought this into view.\n");
    out
}

/// The live state of a running round as the control plane's view carries it: a developer
/// round `elapsed_s` in, on step 14 (an edit of `ui/src/ui/chat.rs` running for 12 s), with
/// the files `files` touched in repository `app` — `(path, status, additions, deletions)`.
pub fn running_live(elapsed_s: f64, files: &[(&str, &str, u64, u64)]) -> Value {
    let files: Vec<Value> = files.iter().map(|(path, status, additions, deletions)| json!({"path": path, "status": status, "additions": additions, "deletions": deletions})).collect();
    let adds: u64 = files.iter().map(|f| f["additions"].as_u64().unwrap_or(0)).sum();
    let dels: u64 = files.iter().map(|f| f["deletions"].as_u64().unwrap_or(0)).sum();
    json!({
        "kind": "agent", "round": 1, "activity_id": 7, "started_at": ago(elapsed_s as i64), "elapsed_s": elapsed_s,
        "model": "glm-5.4", "model_calls": 13, "tool_calls": 17,
        "tokens": {"input": 1_380_000, "output": 41_000, "cached": 1_290_000},
        "step": {"number": 14, "phase": "tool", "for_s": 12.0, "tool": {"name": "edit", "path": "ui/src/ui/chat.rs"}},
        "files": [{"repo": "app", "additions": adds, "deletions": dels, "files": files}],
        "timeline": [
            {"id": "worked", "status": "current", "elapsed_s": elapsed_s},
            {"id": "checks", "status": "pending"}, {"id": "review", "status": "pending"},
            {"id": "approval", "status": "pending"}, {"id": "land", "status": "pending"}, {"id": "history", "status": "pending"}
        ]
    })
}

/// The shared fixtures.
fn fixtures() -> State {
    let mut state = State { owner_change: true, bots_route: true, ..State::default() };
    for id in ["harbor", "driftwood"] {
        state.projects.push(project_row(id));
        state.project_files.insert(id.to_owned(), project_file(id));
    }

    // The running task is mid-round: the view carries what the round is doing (the step, the
    // calls, the tokens, the files touched in the worktree, the timeline), the way the control
    // plane reads them off the round's transcript, its sidecar and `git status` — here from a
    // fixture that stands for those files.
    let running = json!({
        "id": "t-running", "project": "harbor", "title": "Sort the rail", "desc": "Put the waiting tasks above the running ones.",
        "state": "running", "workflow": "quickdev", "created_by": "host",
        "created_at": ago(780), "modified_at": now(),
        "worktrees": [{"repo": "app", "branch": "task/t-running", "base_commit": "b0", "commit": null}],
        "live": running_live(754.0, &[
            ("src/rail.rs", "modified", 10, 3),
            ("src/live.rs", "added", 120, 0),
            ("src/old.rs", "deleted", 0, 40),
        ])
    });
    // The waiting task carries a review of two rounds: the reviewer blocked in round 1, the
    // rework answered and the reviewer reported the same finding again in round 2 (the task
    // waits at the rework limit, `waiting_for: "rework"`: the review still blocks, so the
    // way on is one more round, never an approve (261203-AWwZ)), and noted one thing. The
    // control plane lists every finding of every round: the current state is round 2's (the
    // blocker, whose detail and reproduction are only on screen once it is opened, and the
    // note, folded); round 1's report of the blocker is history, folded under it. So the
    // first screen is state, cost, the blocker, and the actions.
    let waiting = json!({
        "id": "t-waiting", "project": "harbor", "title": "Make the divider drag land", "desc": long_description(),
        "state": "awaiting_ruling", "workflow": "quickdev", "created_by": "host",
        "created_at": ago(720), "modified_at": ago(60),
        "worktrees": [{"repo": "app", "branch": "task/t-waiting", "base_commit": "b0", "commit": "c1"}],
        "approval": {
            "required": true, "waiting": true, "waiting_for": "rework",
            "changes": [{"repo": "app", "branch": "task/t-waiting", "commit": "c1", "additions": 12, "deletions": 4,
                         "files": [{"path": "src/rail.rs", "additions": 10, "deletions": 3}]}],
            "verifications": [{"id": "tests", "status": "green"}]
        },
        "review": {
            "rounds": 2, "blocking_now": 1,
            "findings": [
                {"blocking": true, "file": "src/rail.rs", "line": 42,
                 "title": "The drag writes the width on every move",
                 "detail": "The width is written on each mouse move instead of once, at the end of the drag.",
                 "spec_quote": "", "reproduction": "", "disposition": "fixed",
                 "round": 1, "rounds": [1, 2], "status": "re-reported", "resolved_round": null},
                {"blocking": true, "file": "src/rail.rs", "line": 42,
                 "title": "The drag writes the width on every move",
                 "detail": "The width is written on each mouse move instead of once, at the end of the drag.",
                 "spec_quote": "The width is written once the drag ends, not on every move.",
                 "reproduction": "Drag the divider 100 px to the left and let go: the config holds the last move, not the release.",
                 "round": 2, "rounds": [1, 2], "status": "re-reported", "resolved_round": null},
                {"blocking": false, "file": "src/rail.rs", "line": 88,
                 "title": "The grip could be two pixels wider",
                 "detail": "A note, not a blocker.",
                 "round": 2, "rounds": [2], "status": "open", "resolved_round": null}
            ]
        }
    });
    let done = json!({
        "id": "t-done", "project": "harbor", "title": "Close the report", "desc": "A task that finished today.",
        "state": "closed", "close_state": "completed", "workflow": "quickdev", "created_by": "host",
        "created_at": now(), "modified_at": now(),
        "worktrees": [{"repo": "app", "branch": "task/t-done", "base_commit": "b0", "commit": "c2"}]
    });
    let old = json!({
        "id": "t-old", "project": "harbor", "title": "Old idea", "desc": "A task that stopped long ago.",
        "state": "closed", "close_state": "canceled", "workflow": "quickdev", "created_by": "host",
        "created_at": "2020-01-02T03:04:05Z", "modified_at": "2020-01-02T03:04:05Z"
    });
    state.tasks.extend([running, waiting, done, old]);
    state.diffs.insert(("t-waiting".into(), "app".into()), "--- a/src/rail.rs\n+++ b/src/rail.rs\n@@ -1,3 +1,4 @@\n-old\n+new\n".into());
    // The running task's diff is its worktree as it stands: the tracked change, then the new file.
    state.diffs.insert(
        ("t-running".into(), "app".into()),
        "diff --git a/src/rail.rs b/src/rail.rs\nindex 1111111..2222222 100644\n--- a/src/rail.rs\n+++ b/src/rail.rs\n@@ -1,3 +1,4 @@\n use gpui::*;\n+use crate::live;\n fn rows() {}\n".to_owned()
            + "diff --git a/src/live.rs b/src/live.rs\nnew file mode 100644\nindex 0000000..3333333\n--- /dev/null\n+++ b/src/live.rs\n@@ -0,0 +1,2 @@\n+//! The step in words.\n+pub fn step_words() {}\n",
    );
    // The agent's row carries its usage, so the cost strip and the steps have tokens to say.
    // The review's row and the open wait are the ledger's too: the Steps read each step's own
    // latest row (the review done, the wait open for the person), never another step's.
    state.activities.insert("t-waiting".into(), json!([
        {"id": 1, "task_id": "t-waiting", "kind": "agent", "round": 1, "started_at": ago(710), "status": "finished", "elapsed_s": 3.0, "attempt": 1,
         "tokens": {"input": 1_200_000, "output": 21_000, "cached": 1_150_000}, "turns": 12, "result": {"model": "deepseek-v4-flash"}},
        {"id": 2, "task_id": "t-waiting", "kind": "verify", "started_at": ago(400), "status": "green", "elapsed_s": 1.0, "attempt": 1},
        {"id": 3, "task_id": "t-waiting", "kind": "review", "round": 1, "started_at": ago(390), "status": "done", "elapsed_s": 284.0, "attempt": 1, "result": {"blocking": 1}},
        {"id": 4, "task_id": "t-waiting", "kind": "approval", "round": 1, "started_at": ago(60), "attempt": 1,
         "reason": "The review still has blocking findings after its rounds of rework, so this is yours to decide."}
    ]));
    // The running task's round is open in the ledger, as the control plane opens the row
    // before the round starts and finishes it when the round reports: the one row the Steps
    // read as running.
    state.activities.insert("t-running".into(), json!([
        {"id": 7, "task_id": "t-running", "kind": "agent", "round": 1, "started_at": ago(754), "attempt": 1}
    ]));

    state.sessions.extend([
        json!({"id": "s-orca", "project": "harbor", "role": "developer", "title": "Orca", "created_at": "2026-01-02T10:00:00Z", "ended": false, "busy": false, "permission": "workspace-write", "model": "deepseek-v4-flash"}),
        json!({"id": "s-manta", "project": "harbor", "role": "developer", "title": "Manta", "created_at": "2026-01-02T08:00:00Z", "ended": false, "busy": false, "permission": "workspace-write"}),
        json!({"id": "s-kelp", "project": "harbor", "role": "developer", "title": "Kelp", "created_at": "2026-01-02T09:00:00Z", "ended": false, "busy": false, "permission": "workspace-write"}),
        json!({"id": "s-nemo", "project": "harbor", "role": "developer", "title": "Nemo", "created_at": "2026-01-02T07:00:00Z", "ended": true, "ended_at": "2026-01-02T07:30:00Z", "permission": "workspace-write"}),
        json!({"id": "s-fin", "project": "harbor", "role": "developer", "title": "Fin", "created_at": "2026-01-02T11:00:00Z", "ended": false, "busy": false, "permission": "workspace-write"}),
        // Bots are sessions: the sidebar draws these rows, and `GET /v1/bots` lists the same
        // names for the New bot sheet and the hand-over menu.
        json!({"id": "s-nightwatch", "project": "harbor", "role": "nightwatch", "title": "nightwatch", "kind": "bot",
               "bot_name": "nightwatch", "bot_goal": "daily: the whole fault suite green",
               "model": "deepseek-v4-flash", "created_at": "2026-01-02T06:00:00Z", "ended": false, "busy": false, "permission": "workspace-write"}),
        json!({"id": "s-watcher", "project": "harbor", "role": "reviewer", "title": "watcher", "kind": "bot",
               "bot_name": "watcher", "bot_goal": "keep the log quiet", "model": "deepseek-v4-flash",
               "created_at": "2026-01-02T05:00:00Z", "ended": false, "busy": false, "permission": "read-only"}),
        json!({"id": "s-drifter", "project": "driftwood", "role": "developer", "title": "drifter", "kind": "bot",
               "bot_name": "drifter", "bot_goal": "a tidy driftwood", "model": "deepseek-v4-flash",
               "created_at": "2026-01-02T05:00:00Z", "ended": false, "busy": false, "permission": "workspace-write"}),
    ]);

    // Fin holds the mixed transcript: a long user message, a reply with a failed tool group,
    // code and a six-column table, and more paragraphs (the chat pane's layout and pictures).
    state.messages.insert("s-fin".into(), mixed_transcript());

    // Orca holds the divider summary: a user's question and the agent's Markdown reply.
    state.messages.insert(
        "s-orca".into(),
        vec![
            json!({"id": 1, "at": "2026-01-02T10:01:00Z", "role": "user", "text": "Summarise the divider change: a paragraph, the code, and a table of every file."}),
            json!({"id": 2, "at": "2026-01-02T10:01:20Z", "role": "assistant", "text": divider_summary(), "status": "done", "usage": {"input": 1200, "output": 300, "cached": 100}, "turns": 1}),
        ],
    );

    state.knowledge.insert("harbor".into(), json!({"entries": [
        {"id": "scroll-spec", "repo": "app", "path": "knowledge/scroll.md", "title": "Reader Scroll Spec", "category": "spec", "status": "final", "updated": "2026-12-01", "tags": ["reader"]},
        {"id": "constitution", "repo": "app", "path": "knowledge/constitution.md", "title": "Constitution", "category": "constitution", "status": "final", "updated": "2026-12-01", "tags": []},
        // The search box matches the title, a tag or the body; each of these holds the word
        // "review" in exactly one of them, and one holds it nowhere.
        {"id": "landing-note", "repo": "app", "path": "knowledge/review.md", "title": "Review the landing", "category": "design", "status": "draft", "updated": "2026-12-03", "tags": []},
        {"id": "tag-rule", "repo": "app", "path": "knowledge/tag-rule.md", "title": "Tag rule", "category": "spec", "status": "final", "updated": "2026-12-02", "tags": ["review"]},
        {"id": "body-note", "repo": "app", "path": "knowledge/body-note.md", "title": "A body note", "category": "design", "status": "final", "updated": "2026-12-02", "tags": []},
        {"id": "unrelated", "repo": "app", "path": "knowledge/unrelated.md", "title": "Unrelated notes", "category": "design", "status": "final", "updated": "2026-12-01", "tags": ["misc"]},
        {"id": "old-parser", "repo": "app", "path": "history/202612/old-parser.md", "title": "Closed the old parser", "category": "history", "status": "completed", "updated": "2026-12-02", "tags": [], "task": "t-done"}
    ], "roots": [
        {"id": "notes", "repo": "app", "path": "knowledge", "history": false},
        {"id": "history", "repo": "app", "path": "history", "history": true}
    ]}));
    state.docs.insert(("harbor".into(), "app".into(), "knowledge/scroll.md".into()), scrolled_body());
    state.docs.insert(("harbor".into(), "app".into(), "knowledge/constitution.md".into()), "# Constitution\n\nRead this first.\n".to_owned());
    state.docs.insert(("harbor".into(), "app".into(), "knowledge/review.md".into()), "---\ntitle: Review the landing\ncategory: design\n---\n\n# Review the landing\n\nA note about the landing.\n".to_owned());
    state.docs.insert(("harbor".into(), "app".into(), "knowledge/tag-rule.md".into()), "---\ntitle: Tag rule\ncategory: spec\n---\n\n# Tag rule\n\nThe tag says where the document belongs.\n".to_owned());
    state.docs.insert(("harbor".into(), "app".into(), "knowledge/body-note.md".into()), "---\ntitle: A body note\ncategory: design\n---\n\n# A body note\n\nThe reviewer reads the diff and the notes.\n".to_owned());
    state.docs.insert(("harbor".into(), "app".into(), "knowledge/unrelated.md".into()), "---\ntitle: Unrelated notes\ncategory: design\n---\n\n# Unrelated notes\n\nNothing to see here.\n".to_owned());
    state.docs.insert(("harbor".into(), "app".into(), "history/202612/old-parser.md".into()), "---\ntitle: Closed the old parser\ncategory: history\n---\n\n# Closed the old parser\n\nThe review found nothing.\n".to_owned());
    state.docs.insert(("harbor".into(), "app".into(), "README.txt".into()), "A file at the root of the application repository.\n".to_owned());
    // A repository with one changed file under src/ and a tree that does not change: the
    // folder on the way to the change is tinted, the other folder and the files are not.
    state.listings.insert(("harbor".into(), "app".into(), String::new()), json!([
        {"name": "README.txt", "kind": "file", "size": 46},
        {"name": "docs", "kind": "dir"},
        {"name": "src", "kind": "dir"}
    ]));
    state.listings.insert(("harbor".into(), "app".into(), "src".into()), json!([
        {"name": "lib.rs", "kind": "file", "size": 120},
        {"name": "rail.rs", "kind": "file", "size": 480}
    ]));
    state.listings.insert(("harbor".into(), "app".into(), "docs".into()), json!([{"name": "notes.md", "kind": "file", "size": 64}]));
    state.listings.insert(("harbor".into(), "app".into(), "knowledge".into()), json!([
        {"name": "body-note.md", "kind": "file", "size": 60},
        {"name": "diagram.png", "kind": "file", "size": 2048},
        {"name": "review.md", "kind": "file", "size": 80},
        {"name": "scroll.md", "kind": "file", "size": 900},
        {"name": "tag-rule.md", "kind": "file", "size": 70},
        {"name": "unrelated.md", "kind": "file", "size": 50}
    ]));
    state.listings.insert(("harbor".into(), "app".into(), "history".into()), json!([{"name": "202612", "kind": "dir"}]));
    state.listings.insert(("harbor".into(), "app".into(), "history/202612".into()), json!([{"name": "old-parser.md", "kind": "file", "size": 90}]));
    state.statuses.insert(("harbor".into(), "app".into()), json!({
        "branch": "feature/rail", "ahead": 1, "behind": 0,
        "entries": [{"path": "src/rail.rs", "status": " M"}]
    }));

    state
}

/// One request, answered from a snapshot of the rows.
fn answer(state: &State, req: &Request) -> (u16, &'static str, String) {
    if let Some(answer) = sent::answer(state, req) {
        return answer;
    }
    let (path, query) = match req.path.split_once('?') {
        Some((p, q)) => (p, q),
        None => (req.path.as_str(), ""),
    };
    let seg: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    // Every route lives under /v1.
    if seg.first() != Some(&"v1") {
        return not_found(req);
    }
    let rest = &seg[1..];
    let param = |name: &str| query_param(query, name);
    match (req.method.as_str(), rest) {
        ("GET", ["status"]) => (200, "application/json", json!({"sandbar": "fake", "version": "0.2.0", "build": "dev", "temporal": {"reachable": true}, "gateway": {"reachable": true}}).to_string()),
        ("GET", ["models"]) => (200, "application/json", json!({"models": ["deepseek-v4-flash"]}).to_string()),

        ("GET", ["projects"]) => (200, "application/json", Value::Array(state.projects.clone()).to_string()),
        ("GET", ["projects", id]) => match state.project_files.get(*id) {
            Some(p) => (200, "application/json", p.to_string()),
            None => not_found(req),
        },
        ("GET", ["projects", id, "tasks"]) => {
            let ts: Vec<Value> = state.tasks.iter().filter(|t| t.get("project").and_then(Value::as_str) == Some(*id)).cloned().collect();
            (200, "application/json", Value::Array(ts).to_string())
        }

        ("GET", ["tasks"]) => {
            let project = param("project").unwrap_or_default();
            let ts: Vec<Value> = state.tasks.iter().filter(|t| t.get("project").and_then(Value::as_str) == Some(project.as_str())).cloned().collect();
            (200, "application/json", Value::Array(ts).to_string())
        }
        ("GET", ["tasks", id]) => match state.tasks.iter().find(|t| t.get("id").and_then(Value::as_str) == Some(*id)) {
            Some(t) => {
                let mut t = t.clone();
                if let Some(a) = state.activities.get(*id) {
                    t["activities"] = a.clone();
                }
                (200, "application/json", t.to_string())
            }
            None => not_found(req),
        },
        ("GET", ["tasks", id, "diff"]) => {
            let repo = param("repo").unwrap_or_default();
            match state.diffs.get(&((*id).to_owned(), repo)) {
                Some(d) => (200, "text/plain; charset=utf-8", d.clone()),
                None => (200, "text/plain; charset=utf-8", String::new()),
            }
        }
        ("GET", ["tasks", id, "activities"]) => match state.activities.get(*id) {
            Some(a) => (200, "application/json", a.to_string()),
            None => (200, "application/json", "[]".into()),
        },
        ("POST", ["tasks", _, "approve"]) | ("POST", ["tasks", _, "continue"]) | ("POST", ["tasks", _, "reject"]) | ("POST", ["tasks", _, "cancel"]) => (200, "application/json", "{}".into()),

        ("GET", ["bots"]) if state.bots_route => {
            let project = param("project").unwrap_or_default();
            (200, "application/json", Value::Array(bot_rows(state, &project)).to_string())
        }

        ("GET", ["sessions"]) => {
            let project = param("project").unwrap_or_default();
            let ss: Vec<Value> = state.sessions.iter().filter(|s| s.get("project").and_then(Value::as_str) == Some(project.as_str())).cloned().collect();
            (200, "application/json", Value::Array(ss).to_string())
        }
        ("GET", ["sessions", id, "subscriptions"]) => (200, "application/json", Value::Array(state.subscriptions.get(*id).cloned().unwrap_or_default()).to_string()),
        ("GET", ["sessions", id]) => match state.sessions.iter().find(|s| s.get("id").and_then(Value::as_str) == Some(*id)) {
            Some(s) => {
                let all = state.messages.get(*id).cloned().unwrap_or_default();
                let total = all.len();
                let limit = param("limit").and_then(|v| v.parse::<usize>().ok()).filter(|n| *n > 0).unwrap_or(SESSION_PAGE_LIMIT).min(SESSION_PAGE_LIMIT);
                let before = param("before").and_then(|v| v.parse::<i64>().ok());
                let end = match before {
                    Some(cursor) => match all.iter().position(|m| m.get("id").and_then(Value::as_i64) == Some(cursor)) {
                        Some(i) => i,
                        None => return (400, "application/json", json!({"error": "session-cursor-invalid", "message": format!("message {cursor} is not in this session")}).to_string()),
                    },
                    None => total,
                };
                let start = end.saturating_sub(limit);
                let messages: Vec<Value> = all[start..end].to_vec();
                let cursor = if start > 0 { messages.first().and_then(|m| m.get("id").and_then(Value::as_i64)) } else { None };
                let mut s = s.clone();
                s["messages"] = Value::Array(messages);
                s["older_count"] = json!(start);
                s["total_messages"] = json!(total);
                s["limit"] = json!(limit);
                s["cursor"] = match cursor {
                    Some(id) => json!(id),
                    None => Value::Null,
                };
                let queue = queue::view(state, id);
                s["queue"] = queue["queue"].clone();
                s["queue_revision"] = queue["revision"].clone();
                (200, "application/json", s.to_string())
            }
            None => not_found(req),
        },
        ("POST", ["sessions"]) => {
            let body: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
            let project = body.get("project").and_then(Value::as_str).unwrap_or("harbor").to_owned();
            let role = body.get("role").and_then(Value::as_str).unwrap_or("developer").to_owned();
            let s = json!({
                "id": "s-new", "project": project, "role": role, "created_at": now(),
                "ended": false, "busy": false, "messages": [], "permission": "workspace-write"
            });
            (200, "application/json", s.to_string())
        }
        // A message while the turn runs: 202 `steered`, queued into the running loop (its
        // stream says `steered` when it is delivered); otherwise it opens a turn of its own.
        ("POST", ["sessions", id, "messages"]) if state.refusing.contains_key(*id) => {
            let (code, message) = state.refusing.get(*id).cloned().unwrap_or_default();
            (409, "application/json", json!({"error": code, "message": message}).to_string())
        }
        ("POST", ["sessions", id, "messages"]) if state.steering.contains(*id) => {
            let body: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
            let text = body.get("text").and_then(Value::as_str).unwrap_or("");
            (202, "application/json", json!({"id": id, "status": "steered", "text": text}).to_string())
        }
        ("POST", ["sessions", _, "messages"]) => (200, "text/event-stream", "event: text\ndata: \"pong\"\n\nevent: done\ndata: {\"status\":\"done\",\"turns\":1}\n\n".into()),
        ("POST", ["sessions", _, "stop"]) => (200, "application/json", json!({"stopped": true}).to_string()),

        ("GET", ["projects", id, "knowledge"]) => match state.knowledge.get(*id) {
            Some(k) => (200, "application/json", k.to_string()),
            None => (200, "application/json", json!({"entries": []}).to_string()),
        },
        ("GET", ["projects", id, "files"]) => {
            let repo = param("repo").unwrap_or_default();
            let dir = param("path").unwrap_or_default();
            match state.listings.get(&((*id).to_owned(), repo, dir)) {
                Some(l) => (200, "application/json", l.to_string()),
                None => (200, "application/json", "[]".into()),
            }
        }
        ("GET", ["projects", id, "status"]) => {
            let repo = param("repo").unwrap_or_default();
            let status = state.statuses.get(&((*id).to_owned(), repo)).cloned().unwrap_or_else(|| json!({"branch": "main", "ahead": 0, "behind": 0, "entries": []}));
            (200, "application/json", status.to_string())
        }
        ("GET", ["projects", id, "file"]) => {
            let repo = param("repo").unwrap_or_default();
            let path = param("path").unwrap_or_default();
            match state.docs.get(&((*id).to_owned(), repo.clone(), path.clone())) {
                Some(text) => (200, "text/plain; charset=utf-8", text.clone()),
                None => (404, "application/json", format!("{{\"error\":\"file-not-found\",\"message\":\"no {repo}:{path} here\"}}")),
            }
        }

        ("GET", ["events"]) => {
            let since: u64 = param("since").and_then(|s| s.parse().ok()).unwrap_or(0);
            let events: Vec<Value> = state.events.iter().filter(|e| e.get("id").and_then(Value::as_u64).is_some_and(|n| n > since)).cloned().collect();
            let next = events.iter().filter_map(|e| e.get("id").and_then(Value::as_u64)).max().unwrap_or(since);
            (200, "application/json", json!({"events": events, "next": next}).to_string())
        }

        _ => not_found(req),
    }
}
