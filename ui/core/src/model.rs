//! Plain data: what the control plane API returns, as the UI reads it. Field names follow
//! the JSON exactly (`control/src/api.rs`); every field the UI does not use is skipped so
//! an added field on the server never breaks the client.

use serde::{Deserialize, Serialize};
pub use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Status {
    pub sandbar: Option<String>,
    /// The version the control plane reports (`0.2.0`); `build` says `dev` or `release`.
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub build: String,
    pub temporal: Option<Part>,
    pub gateway: Option<Part>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Part {
    #[serde(default)]
    pub reachable: bool,
}

impl Status {
    /// Every part answers. That is the only thing the user is told.
    pub fn all_green(&self) -> bool {
        self.temporal.as_ref().is_some_and(|p| p.reachable) && self.gateway.as_ref().is_some_and(|p| p.reachable)
    }
    /// Which parts are not answering, by name.
    pub fn failing_parts(&self) -> Vec<&'static str> {
        let mut v = Vec::new();
        if !self.temporal.as_ref().is_some_and(|p| p.reachable) {
            v.push("temporal");
        }
        if !self.gateway.as_ref().is_some_and(|p| p.reachable) {
            v.push("gateway");
        }
        v
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Project {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub workspace: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub last_opened_at: Option<String>,
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub project: Value,
    /// The role a new session of this project gets (the project view's `session_role`;
    /// the project file's `[sessions] role`). Missing: the only role, else the person picks.
    #[serde(default)]
    pub session_role: Option<String>,
    #[serde(default)]
    pub roles: Value,
    #[serde(default)]
    pub bot_role: Option<String>,
    #[serde(default)]
    pub bot_role_source: Option<String>,
    #[serde(default)]
    pub file: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotRoleSource {
    Builtin,
    ProjectFile(String),
}

impl Project {
    /// The role New session uses: the project's session role when it is a declared role,
    /// else the only role, else `None` (the person picks among several).
    pub fn new_session_role(&self) -> Option<String> {
        let roles = self.roles();
        match self.session_role.as_deref().filter(|r| roles.iter().any(|x| x == r)) {
            Some(r) => Some(r.to_owned()),
            None if roles.len() == 1 => roles.first().cloned(),
            None => None,
        }
    }

    /// The roles a person may pick for a new session when the project names several and
    /// no session role: every declared role.
    pub fn pickable_roles(&self) -> Vec<String> {
        self.roles()
    }

    pub fn bot_role(&self) -> String {
        if let Some(role) = self.bot_role.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
            return role.to_owned();
        }
        self.declared_bot_role().unwrap_or_else(|| "bot".to_owned())
    }

    pub fn bot_roles(&self) -> Vec<String> {
        vec![self.bot_role()]
    }

    pub fn bot_role_origin(&self) -> BotRoleSource {
        if let Some(source) = self.bot_role_source.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if source != "built-in" {
                return BotRoleSource::ProjectFile(source.to_owned());
            }
            return BotRoleSource::Builtin;
        }
        match self.declared_bot_role() {
            Some(_) => BotRoleSource::ProjectFile(if self.file.trim().is_empty() { "sandbar.project".to_owned() } else { self.file.clone() }),
            None => BotRoleSource::Builtin,
        }
    }

    fn declared_bot_role(&self) -> Option<String> {
        self.project
            .get("sessions")
            .and_then(|s| s.get("bot_role"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .map(str::to_owned)
    }
}

impl Project {
    /// Repository ids declared in the project file, in file order.
    pub fn repositories(&self) -> Vec<String> {
        self.project
            .get("repositories")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|r| r.get("id").and_then(Value::as_str).map(str::to_owned)).collect())
            .unwrap_or_default()
    }

    /// Role ids declared in the project file, in file order.
    pub fn roles(&self) -> Vec<String> {
        if let Some(roles) = self.roles.as_object() {
            return roles.keys().cloned().collect();
        }
        self.project
            .get("roles")
            .and_then(Value::as_object)
            .map(|o| o.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// Workflow keys of the project file that are runnable (the server refuses others), with
    /// whether they ask for approval before landing.
    pub fn workflows(&self) -> Vec<Workflow> {
        let builtins = ["builtin.quickdev", "builtin.land-only"];
        let mut out: Vec<Workflow> = self
            .project
            .get("workflows")
            .and_then(Value::as_object)
            .map(|o| {
                o.iter()
                    .filter_map(|(key, w)| {
                        let def = w.get("definition").and_then(Value::as_str).unwrap_or("");
                        if !builtins.contains(&def) {
                            return None;
                        }
                        Some(Workflow {
                            key: key.clone(),
                            definition: def.to_owned(),
                            approve: w.get("approve").and_then(Value::as_str).map(str::to_owned),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.sort_by(|a, b| a.key.cmp(&b.key));
        out
    }

    /// Verifications of the project file: id and repository.
    pub fn verifications(&self) -> Vec<(String, String)> {
        self.project
            .get("verifications")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .map(|v| {
                        (
                            v.get("id").and_then(Value::as_str).unwrap_or("").to_owned(),
                            v.get("repo").and_then(Value::as_str).unwrap_or("").to_owned(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workflow {
    pub key: String,
    pub definition: String,
    pub approve: Option<String>,
}

impl Workflow {
    pub fn asks_approval(&self) -> bool {
        self.approve.as_deref() == Some("landing")
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Task {
    pub id: String,
    #[serde(default)]
    pub project: String,
    /// Who opened it: `host`, or `session:<id>` when the agent opened it from a chat.
    #[serde(default)]
    pub created_by: String,
    /// The bot that owns the task, when one does; `None` for a person's own work and for a
    /// task an older control plane opened before owners existed. The control plane's
    /// `owner` field is authoritative: `created_by` is a record of who opened it, not who
    /// holds it now (a person can hand an existing task to a bot).
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub desc: String,
    #[serde(default)]
    pub workflow: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub modified_at: String,
    #[serde(default)]
    pub close_state: Option<String>,
    /// Derived by the server from the workflow: `pending`, `running`, `verifying`,
    /// `awaiting_ruling`, `landed`, `closed`…
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub approval: Option<Approval>,
    /// Why the task stopped or waits, when the row carries it: the list endpoint does not
    /// send it on every server, so a waiting row falls back to its state's words. The
    /// detail's copy is the same field (`TaskDetail::reason`).
    #[serde(default)]
    pub reason: Option<String>,
    /// `{repo, branch, base_commit, commit}` per repository the task worked in.
    #[serde(default)]
    pub worktrees: Vec<Value>,
    /// What the task's running round is doing now, while a round runs (`GET /v1/tasks/{id}`
    /// `live`); `None` between rounds, while the task waits, and once it is closed.
    #[serde(default)]
    pub live: Option<LiveRound>,
    #[serde(default)]
    pub worktree: Option<Vec<Worktree>>,
    #[serde(default)]
    pub checked_commits: Option<BTreeMap<String, String>>,
    /// When this row was read (epoch ms), so the round's times count on between two reads;
    /// never sent by the server.
    #[serde(skip)]
    pub live_at_ms: i64,
    /// A round an infrastructure interruption stopped is being resumed by the control plane
    /// (`{attempt, limit}`): the task says "Interrupted · resuming (attempt 2 of 3)" and offers
    /// no approve while it runs. Absent for every other task.
    #[serde(default)]
    pub resuming: Option<Resuming>,
    #[serde(default)]
    pub slot: Option<Slot>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub merge: Option<MergeView>,
    #[serde(default)]
    pub distance: Vec<MergeDistance>,
    #[serde(default)]
    pub commits: Vec<String>,
    #[serde(default)]
    pub prs: Vec<PrItem>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub struct PrItem {
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub number: i64,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub ci_state: String,
    #[serde(default)]
    pub review_state: String,
    #[serde(default)]
    pub merge_state: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub struct Slot {
    #[serde(default)]
    pub waiting: bool,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub running: Option<i64>,
    #[serde(default)]
    pub max: Option<i64>,
    #[serde(default)]
    pub place: Option<i64>,
    #[serde(default)]
    pub since: Option<String>,
    #[serde(default)]
    pub fronted: Option<Fronted>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub struct Fronted {
    #[serde(default)]
    pub by: String,
    #[serde(default)]
    pub at: Option<String>,
    #[serde(default)]
    pub from: Option<i64>,
}

/// Which attempt of a task's allowance is resuming an interrupted round.
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
pub struct Resuming {
    #[serde(default)]
    pub attempt: i64,
    #[serde(default)]
    pub limit: i64,
}

impl Resuming {
    /// The words of the task view and the chat's task card: "Interrupted · resuming (attempt
    /// 2 of 3)".
    pub fn words(&self) -> String {
        crate::strings::tf("task.state.resuming", &[("attempt", &self.attempt.to_string()), ("limit", &self.limit.to_string())])
    }
}

impl Task {
    /// Repository ids of the task's worktrees, in order.
    pub fn worktrees_repos(&self) -> Vec<String> {
        self.worktrees.iter().filter_map(|w| w.get("repo").and_then(Value::as_str).map(str::to_owned)).collect()
    }

    /// Whether this is a merge ticket: a branch of a bot's work, opened for a person to
    /// approve into the project's branch. Its worktrees name the bot branch as
    /// `merge_source` and the project branch as their own `branch`.
    pub fn is_merge(&self) -> bool {
        self.workflow == "merge" || self.worktrees.iter().any(|w| w.get("merge_source").and_then(Value::as_str).is_some_and(|s| !s.is_empty()))
    }

    /// The branch a merge ticket moves work into: the worktrees' own branch, when they
    /// name one.
    pub fn merge_target(&self) -> Option<String> {
        self.worktrees.iter().find_map(|w| w.get("branch").and_then(Value::as_str).filter(|b| !b.is_empty()).map(str::to_owned))
    }
}

/// The facts of a running round as the task view carries them (`live`), from which the step
/// in words, the counters, the files touched so far and the timeline are said
/// (`crate::live`). The control plane reads them off the round's transcript, its progress
/// sidecar and the worktrees' status; the words are made here.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct LiveRound {
    /// `agent` (a developer round) or `review`.
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub round: i64,
    #[serde(default)]
    pub started_at: String,
    /// Seconds the round has run when the view was read.
    #[serde(default)]
    pub elapsed_s: f64,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub model_calls: u64,
    #[serde(default)]
    pub tool_calls: u64,
    #[serde(default)]
    pub tokens: LiveTokens,
    #[serde(default)]
    pub step: LiveStep,
    /// The worktrees that still exist, each with the files its round touched.
    #[serde(default)]
    pub files: Vec<LiveChange>,
    /// The control plane's own reading of the run's stages. Kept as the view carries it; the
    /// Steps fold does not read it: it reads the rows themselves (`crate::timeline`), which
    /// can tell a continue from an approve and never calls a step "in progress" on another
    /// step's say-so.
    #[serde(default)]
    pub timeline: Vec<LiveStage>,
}

/// The tokens of the round so far, in an activity row's shape: `input` is the whole prompt
/// the model read, `cached` the share read from the cache, `output` what it wrote.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct LiveTokens {
    #[serde(default)]
    pub input: u64,
    #[serde(default)]
    pub output: u64,
    #[serde(default)]
    pub cached: u64,
}

/// The tool call that is running: its name and the arguments the step's words are made of.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct LiveTool {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
}

/// The step the round is on: its number (the model calls so far, the one in progress
/// counted), whether a tool call runs (`tool`), the model is thinking or writing, how long
/// that has been going, and the tool call when one runs.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct LiveStep {
    #[serde(default)]
    pub number: u64,
    /// `tool` | `thinking` | `writing`
    #[serde(default)]
    pub phase: String,
    #[serde(default)]
    pub for_s: f64,
    #[serde(default)]
    pub tool: Option<LiveTool>,
}

/// One file the round touched: `added`, `modified`, `deleted` or `renamed`, with the lines
/// added and removed (a binary file: `None`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct LiveFile {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub additions: Option<u64>,
    #[serde(default)]
    pub deletions: Option<u64>,
    #[serde(default)]
    pub from: Option<String>,
}

/// The files touched in one repository's worktree.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct LiveChange {
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub files: Vec<LiveFile>,
    #[serde(default)]
    pub additions: u64,
    #[serde(default)]
    pub deletions: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Worktree {
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub head: String,
    #[serde(default)]
    pub files: Vec<LiveFile>,
    #[serde(default)]
    pub additions: u64,
    #[serde(default)]
    pub deletions: u64,
    #[serde(default)]
    pub total_files: usize,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct MergeView {
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub target: String,
    #[serde(default)]
    pub level: bool,
    #[serde(default)]
    pub ready: bool,
    #[serde(default)]
    pub commits: u64,
    #[serde(default)]
    pub files: u64,
    #[serde(default)]
    pub repos: Vec<MergeRepo>,
    #[serde(default)]
    pub tasks: Vec<MergeTask>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct MergeRepo {
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub ahead: u64,
    #[serde(default)]
    pub behind: u64,
    #[serde(default)]
    pub level: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct MergeTask {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub commits: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct MergeDistance {
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub target: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub ahead: u64,
    #[serde(default)]
    pub behind: u64,
}

/// One stage of the run: `done`, `current`, `bad` or `pending`, and how long its rows took.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct LiveStage {
    /// `worked` | `checks` | `review` | `approval` | `land` | `history`
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub elapsed_s: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Approval {
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub waiting: bool,
    /// What the wait is for, when the task waits: `approval` (a clean review waits; approve
    /// lands), `round` (a round stopped; continue runs the next round) or `rework` (the
    /// rework limit; continue runs one more round). The control plane reads it from the
    /// task's rows, so it is said for every wait, an older run's too (261203-cYsS); absent
    /// when the task is not waiting, and on a server older than that reading.
    #[serde(default)]
    pub waiting_for: Option<String>,
    /// Why the round that waits stopped, while a stopped round waits: the control plane's
    /// classification of the round's own words (`infrastructure` when the model provider's
    /// usage limit stopped it — its quota, not the agent's doing — else `agent`), and the
    /// reset time the provider named, when it named one.
    #[serde(default)]
    pub stop: Option<Stop>,
    #[serde(default)]
    pub decision: Option<String>,
    #[serde(default)]
    pub actor: Option<String>,
    #[serde(default)]
    pub changes: Vec<ChangeSummary>,
    #[serde(default)]
    pub verifications: Vec<Value>,
}

/// Why a stopped round stopped, as the control plane classifies it (`approval.stop`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Stop {
    /// `infrastructure` | `agent`.
    #[serde(default)]
    pub class: String,
    /// When the provider's limit resets, in its own words (on its own clock).
    #[serde(default)]
    pub reset_at: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct ChangeSummary {
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub commit: String,
    #[serde(default)]
    pub files: Vec<FileChange>,
    #[serde(default)]
    pub additions: u64,
    #[serde(default)]
    pub deletions: u64,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct FileChange {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub additions: u64,
    #[serde(default)]
    pub deletions: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Done,
    WaitingForYou,
    Working,
    Queued,
    Stopped,
}

impl Task {
    pub fn is_open(&self) -> bool {
        self.close_state.is_none()
    }

    pub fn outcome(&self) -> Outcome {
        match self.close_state.as_deref() {
            Some("completed") => Outcome::Done,
            Some(_) => Outcome::Stopped,
            None => match self.state.as_str() {
                "awaiting_ruling" => Outcome::WaitingForYou,
                "queued" => Outcome::Queued,
                _ => Outcome::Working,
            },
        }
    }

    pub fn is_running(&self) -> bool {
        self.is_open() && !matches!(self.state.as_str(), "awaiting_ruling" | "queued")
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Note {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub actor: String,
    #[serde(default)]
    pub at: String,
    #[serde(default)]
    pub text: String,
}

impl Note {
    pub fn attribution(&self) -> String {
        let actor = if self.actor.trim().is_empty() { crate::strings::t("task.note_unknown_actor") } else { self.actor.trim() };
        let time = if self.at.trim().is_empty() { crate::strings::t("task.note_unknown_time").to_owned() } else { format!("{} {}", crate::strings::day(&self.at), crate::strings::clock(&self.at)) };
        crate::strings::tf("task.note_attribution", &[("actor", actor), ("time", &time)])
    }
}

/// The full task as `GET /v1/tasks/{id}` returns it: the row plus the extras.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct TaskDetail {
    #[serde(flatten)]
    pub task: Task,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub notes: Vec<Note>,
    #[serde(default)]
    pub rejected: Option<bool>,
    #[serde(default)]
    pub workflow_status: Option<String>,
    /// The review step's findings, when the task had a review.
    #[serde(default)]
    pub review: Option<crate::review::Review>,
    /// The model the task ran with, when the server says.
    #[serde(default)]
    pub model: Option<String>,
}

impl TaskDetail {
    /// Why the task stopped or waits, in words for a person: the control plane's own
    /// machine-written reasons are said plainly, an agent's or a person's text as it is.
    pub fn reason(&self) -> Option<String> {
        match self.reason.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
            Some(r) => Some(reason_words(r)),
            None => None,
        }
    }
}

/// The control plane writes `cancelled through POST /v1/tasks/{id}/cancel` (and, while the
/// workflow winds down, `… (workflow still winding down)`) when a person cancels from the
/// command line; the sentence for that is plain and does not name the route.
pub fn reason_words(reason: &str) -> String {
    let reason = &without_cause(reason);
    let base = "cancelled through POST /v1/tasks/{id}/cancel";
    if reason == base {
        return crate::strings::t("task.reason_canceled").to_owned();
    }
    if let Some(rest) = reason.strip_prefix(base) {
        return format!("{}{}", crate::strings::t("task.reason_canceled"), rest.replace("workflow still winding down", "the run is still stopping"));
    }
    reason.to_owned()
}

/// A reason the control plane ends with the class of a round's stop, ` (cause: …)`, is said
/// without it: the field is for machines (the task view reads the class as a field), not a
/// word for a person. Only a trailing field on the first line is removed; a person's own text
/// is kept as it is.
pub fn without_cause(reason: &str) -> String {
    let (first, rest) = match reason.split_once('\n') {
        Some((first, rest)) => (first, Some(rest)),
        None => (reason, None),
    };
    let Some(at) = first.rfind(" (cause: ") else { return reason.to_owned() };
    let word = first[at + " (cause: ".len()..].strip_suffix(')').unwrap_or("");
    let is_cause = !word.is_empty() && word.chars().all(|c| c.is_ascii_lowercase() || c == '_');
    if !is_cause {
        return reason.to_owned();
    }
    match rest {
        Some(rest) => format!("{}\n{rest}", &first[..at]),
        None => first[..at].to_owned(),
    }
}

#[cfg(test)]
mod reason_tests {
    use super::*;

    #[test]
    fn the_planes_own_cancel_reason_is_said_plainly_and_other_text_is_kept() {
        assert_eq!(reason_words("cancelled through POST /v1/tasks/{id}/cancel"), crate::strings::t("task.reason_canceled"));
        assert!(reason_words("cancelled through POST /v1/tasks/{id}/cancel (workflow still winding down)").starts_with(crate::strings::t("task.reason_canceled")));
        assert!(!reason_words("cancelled through POST /v1/tasks/{id}/cancel (workflow still winding down)").contains("POST"));
        assert_eq!(reason_words("run_agent ended with status \"blocked\": Stopped."), "run_agent ended with status \"blocked\": Stopped.");
    }

    #[test]
    fn the_class_of_a_rounds_stop_is_a_field_and_not_shown() {
        // The control plane's reason lines end with the class of the stop (261203).
        assert_eq!(without_cause("interrupted three times: agent: sse error: interrupted; continue to resume the round from its kept work, reject to stop (cause: infrastructure)"), "interrupted three times: agent: sse error: interrupted; continue to resume the round from its kept work, reject to stop");
        assert_eq!(without_cause("agent budget reached (50000001 tokens, 12 turns); it was still working; approve to continue, reject to stop (cause: budget)"), "agent budget reached (50000001 tokens, 12 turns); it was still working; approve to continue, reject to stop");
        let blocked = "run_agent ended with status \"blocked\": Stopped. (cause: agent)\nOpen questions:\n- Which way (cause: none of the two)?";
        assert_eq!(without_cause(blocked), "run_agent ended with status \"blocked\": Stopped.\nOpen questions:\n- Which way (cause: none of the two)?", "only the first line's trailing field goes; a person's text is kept");
        // A reason without the field is returned as it is.
        for same in ["verification red: control-tests: test_div", "cancelled through POST /v1/tasks/{id}/cancel", "stopped by a person", ""] {
            assert_eq!(without_cause(same), same);
        }
        assert_eq!(reason_words("interrupted three times: agent: sse error: interrupted; continue to resume the round from its kept work, reject to stop (cause: infrastructure)"), "interrupted three times: agent: sse error: interrupted; continue to resume the round from its kept work, reject to stop");
        assert_eq!(reason_words("stalled for 300 s: no model call or tool result (cause: stall)"), "stalled for 300 s: no model call or tool result", "a stopped round's reason is said without its class too");
        // The words of a task resuming an interrupted round.
        let task: Task = serde_json::from_value(serde_json::json!({"id": "t", "state": "running", "resuming": {"attempt": 2, "limit": 3}})).unwrap();
        assert_eq!(task.resuming, Some(Resuming { attempt: 2, limit: 3 }));
        assert_eq!(task.resuming.unwrap().words(), "Interrupted · resuming (attempt 2 of 3)");
        let plain: Task = serde_json::from_value(serde_json::json!({"id": "t", "state": "running"})).unwrap();
        assert_eq!(plain.resuming, None);
    }

    #[test]
    fn a_rows_reason_and_a_details_reason_are_the_same_field_in_each_place() {
        let row: Task = serde_json::from_value(serde_json::json!({"id": "t", "state": "awaiting_ruling", "reason": "stalled for 300 s"})).unwrap();
        assert_eq!(row.reason.as_deref(), Some("stalled for 300 s"), "the list row keeps the reason when the server sends one");
        let detail: TaskDetail = serde_json::from_value(serde_json::json!({"id": "t", "state": "awaiting_ruling", "reason": "stalled for 300 s", "approval": {"waiting": true}})).unwrap();
        assert_eq!(detail.reason(), Some("stalled for 300 s".to_owned()), "the detail's own reason is not swallowed by the flattened row");
        assert_eq!(detail.task.reason, None, "…and the row inside the detail is not given a second copy");
    }

    #[test]
    fn a_task_detail_carries_its_notes_in_the_order_they_were_written() {
        let detail: TaskDetail = serde_json::from_value(serde_json::json!({
            "id": "t",
            "state": "running",
            "notes": [
                {"id": 1, "actor": "host", "at": "2026-12-08T10:00:00Z", "text": "First."},
                {"id": 2, "actor": "nightwatch", "at": "2026-12-08T10:05:00Z", "text": "Second."}
            ]
        })).unwrap();
        assert_eq!(detail.notes.iter().map(|n| (n.id, n.actor.as_str(), n.text.as_str())).collect::<Vec<_>>(), vec![(1, "host", "First."), (2, "nightwatch", "Second.")]);
        assert!(detail.notes[1].attribution().contains("nightwatch") && !detail.notes[1].attribution().contains("time unknown"));
        let unknown = Note { actor: " ".into(), at: String::new(), ..Default::default() };
        assert_eq!(unknown.attribution(), format!("{} · {}", crate::strings::t("task.note_unknown_actor"), crate::strings::t("task.note_unknown_time")));
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Activity {
    pub id: i64,
    #[serde(default)]
    pub task_id: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub round: Option<i64>,
    #[serde(default)]
    pub started_at: String,
    #[serde(default)]
    pub elapsed_s: Option<f64>,
    #[serde(default)]
    pub tokens: Option<Value>,
    #[serde(default)]
    pub turns: Option<i64>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub attempt: Option<i64>,
    #[serde(default)]
    pub reason: Option<String>,
    /// What the activity concluded; the close row keeps `reason` and the history path here.
    #[serde(default)]
    pub result: Option<Value>,
}

impl Activity {
    /// The step an activity row belongs to: `agent`, `verify` (any item), `land`, `approval`,
    /// `close`, `changed`, `step`.
    pub fn step(&self) -> &'static str {
        if self.kind.starts_with("verify") {
            "verify"
        } else {
            match self.kind.as_str() {
                "agent" => "agent",
                "review" => "review",
                "land" => "land",
                "approval" => "approval",
                "close" => "close",
                "changed" => "changed",
                "step" => "step",
                _ => "other",
            }
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Session {
    pub id: String,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub role: String,
    /// The session's name (a sea animal the server picks), when the server has it.
    #[serde(default)]
    pub title: Option<String>,
    /// `session` (ordinary) or `super` (the project's super agent); the server does not
    /// send it yet, so missing is ordinary.
    #[serde(default)]
    pub kind: Option<String>,
    /// The model the session's next turn uses, and the models it may be set to. An entry
    /// of the list is a model id, or `{id, vision}` when the gateway says which models see
    /// images.
    #[serde(default)]
    pub model: Option<String>,
    /// The thinking level its next turn runs at (`medium` when the server names none).
    #[serde(default)]
    pub thinking: Option<String>,
    /// The permission its next turn runs under (`read-only`, `workspace-write`,
    /// `full-access`); an older server names none.
    #[serde(default)]
    pub permission: Option<String>,
    #[serde(default)]
    pub models_available: Option<Vec<ModelChoice>>,
    /// The tasks the agent opened from this session, when the server lists them.
    #[serde(default)]
    pub tasks_created: Option<Vec<String>>,
    /// A bot's name, when this session is one (`kind: "bot"`): the same field the bot
    /// list prints, and the name its branch and its tasks carry.
    #[serde(default)]
    pub bot_name: Option<String>,
    /// A bot's one-line goal, when this session is one. It lives on the session, never in
    /// the project file.
    #[serde(default)]
    pub bot_goal: Option<String>,
    /// The images uploaded to the session (`GET /v1/sessions/{id}`: id, name, media_type,
    /// bytes; the bytes themselves are not served).
    #[serde(default)]
    pub attachments: Vec<crate::attach::Uploaded>,
    /// How much of the model's context window the conversation occupies
    /// (`{used_tokens, window_tokens, turns}`), when the server says.
    #[serde(default)]
    pub context: Option<crate::context::Context>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub ended_at: Option<String>,
    #[serde(default)]
    pub ended: bool,
    #[serde(default)]
    pub ended_reason: Option<String>,
    #[serde(default)]
    pub reopened_as: Option<String>,
    #[serde(default)]
    pub busy: bool,
    #[serde(default)]
    pub preview: Option<String>,
    #[serde(default)]
    pub messages: Option<Vec<Message>>,
    #[serde(default)]
    pub older_count: usize,
    #[serde(default)]
    pub total_messages: usize,
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub cursor: Option<i64>,
    #[serde(default)]
    pub queue: Vec<Queued>,
    #[serde(default)]
    pub queue_revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Queued {
    pub id: u64,
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<String>,
    #[serde(default)]
    pub queued_at: String,
}

impl Session {
    /// What kind of session this is (missing or unknown: ordinary).
    pub fn kind(&self) -> crate::sidebar::Kind {
        crate::sidebar::Kind::parse(self.kind.as_deref())
    }
}

/// A bot as `GET /v1/bots` prints it: the session it is, plus the tasks it owns. The view
/// reads it to offer a bot in a sheet or a menu; the bot itself is the session, so the
/// sidebar draws it from the session list and never from a second list of bots.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub struct Bot {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_mode: Option<String>,
    #[serde(default)]
    pub goal: Option<String>,
    /// The session kind, `bot`.
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub ended: bool,
    #[serde(default)]
    pub open: bool,
    /// How many tasks the bot owns (the control plane's count, scoped to its project).
    #[serde(default)]
    pub tasks_owned: u64,
    #[serde(default)]
    pub work: Option<BotWork>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct BotGoal {
    pub name: String,
    pub session: String,
    #[serde(default)]
    pub goal: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct BotWork {
    #[serde(default)]
    pub repos: Vec<BotRepoWork>,
    #[serde(default)]
    pub uncommitted: u64,
    #[serde(default)]
    pub uncommitted_task: Option<String>,
    #[serde(default)]
    pub tasks: Vec<BotTaskWork>,
    #[serde(default)]
    pub as_of: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct BotTaskWork {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub red: bool,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct BotRepoWork {
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub ahead: u64,
    #[serde(default)]
    pub behind: u64,
}

impl Bot {
    pub fn is_bot(&self) -> bool {
        self.kind == "bot" || !self.name.is_empty()
    }
}

/// One entry of the project's knowledge (`GET /v1/projects/{id}/knowledge`): a Markdown
/// file under the project's knowledge paths or its history path. History entries carry
/// the task they are the record of.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub struct KnowledgeEntry {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub title: String,
    /// `constitution`, `spec`, `design`, `contract`, `role`, `note`, `history`.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub category: String,
    /// `final`, `draft`, `discussion`, `retired`; history: `completed` or `canceled`.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub status: String,
    #[serde(default, deserialize_with = "null_as_empty")]
    pub updated: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// The task a history entry is the record of.
    #[serde(default)]
    pub task: Option<String>,
}

fn null_as_empty<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.unwrap_or_default())
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub struct KnowledgeRoot {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub history: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KnowledgeListing {
    pub entries: Vec<KnowledgeEntry>,
    pub roots: Option<Vec<KnowledgeRoot>>,
}

/// One model the gateway serves (`GET /v1/models`): an id, and the provider when the
/// entry names one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct ModelEntry {
    pub id: String,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub health: Option<ModelHealth>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct ModelHealth {
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub routes: Vec<crate::gateway::RouteHealth>,
}

/// One model a session may be set to: its id, and whether it sees images (the gateway
/// declares vision per model; a plain string entry is a model without the flag).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelChoice {
    pub id: String,
    pub vision: bool,
}

impl<'de> Deserialize<'de> for ModelChoice {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        match serde_json::Value::deserialize(d)? {
            Value::String(id) => Ok(ModelChoice { id, vision: false }),
            Value::Object(o) => {
                let id = o.get("id").and_then(Value::as_str).ok_or_else(|| D::Error::custom("a model entry needs an id"))?.to_owned();
                let vision = o.get("vision").and_then(Value::as_bool).unwrap_or(false);
                Ok(ModelChoice { id, vision })
            }
            other => Err(D::Error::custom(format!("a model entry is a string or {{id, vision}}, not {other}"))),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub struct WakeSource {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub subscription: String,
    #[serde(default)]
    pub condition: String,
    #[serde(default)]
    pub coalesced: i64,
}

impl WakeSource {
    pub fn is_wake(&self) -> bool {
        matches!(self.kind.as_str(), "time" | "task")
    }
}

pub const REOPENED: &str = "reopened";

impl Session {
    pub fn reopened(&self) -> bool {
        self.ended_reason.as_deref() == Some(REOPENED)
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Message {
    pub id: i64,
    #[serde(default)]
    pub at: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub source: Option<WakeSource>,
    /// The thinking an assistant turn produced before its answer/tool calls.
    #[serde(default)]
    pub thinking: Option<String>,
    /// The tool calls an assistant turn made, as the transcript reader stores them.
    #[serde(default)]
    pub tool_calls: Option<Value>,
    /// The attachments the message went with (uploaded image ids), when the server lists them.
    #[serde(default)]
    pub attachments: Option<Vec<String>>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub usage: Option<Value>,
    #[serde(default)]
    pub turns: Option<i64>,
    #[serde(default)]
    pub meter: Option<Value>,
}

/// One SSE frame of a session turn.
#[derive(Debug, Clone, PartialEq)]
pub enum StreamEvent {
    Text(String),
    /// A thinking delta: the step is reasoning before it answers.
    Thinking(String),
    Tool { phase: String, name: String, summary: String, description: Option<String>, arguments: Option<Value> },
    Session(String),
    Opened,
    /// A steered message reached the running agent loop: the person's words. The composer's
    /// "Steering…" line goes and the message stands in the conversation from here on.
    Steered(String),
    /// The turn ended before the agent picked a steer up: it is queued for the next turn.
    /// The "Steering…" line goes and the person's words stand in the conversation as a
    /// queued message.
    Queued(String),
    /// A command that became a job (`start`: the summary is the command, `started_ms` when
    /// it began) and its end (`end`: the summary is its exit). The chat shows it as a row
    /// named `job 7`, running from its start and finished when its exit arrived.
    Job { id: u64, phase: String, summary: String, started_ms: i64 },
    Context(crate::context::Context),
    Attachment(crate::sent::SentFile),
    Done(Value),
    Error(String),
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct FileEntry {
    pub name: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub opaque: bool,
    /// A symbolic link (the server lists what it points at, and marks it).
    #[serde(default)]
    pub link: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RepoStatus {
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub ahead: u64,
    #[serde(default)]
    pub behind: u64,
    #[serde(default)]
    pub entries: Vec<StatusEntry>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct StatusEntry {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub status: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Event {
    pub id: u64,
    #[serde(default)]
    pub at: String,
    #[serde(default)]
    pub task: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub change: Value,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct EventsPage {
    #[serde(default)]
    pub events: Vec<Event>,
    #[serde(default)]
    pub next: u64,
    #[serde(default)]
    pub first: u64,
}

/// A named refusal: `{error, message}` with the HTTP status.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Refusal {
    pub error: String,
    pub message: String,
}

/// The appearance the person chose: follow the system (the default), or fixed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

/// Whether the dark palette is used: the system's when following it, else the choice.
pub fn dark_appearance(choice: Appearance, system_dark: bool) -> bool {
    match choice {
        Appearance::System => system_dark,
        Appearance::Light => false,
        Appearance::Dark => true,
    }
}

/// The app's own small config file (`ui.json` under the data directory).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiConfig {
    /// Project ids in tab order; projects not listed follow in server order.
    #[serde(default)]
    pub tab_order: Vec<String>,
    /// Colour name per project id.
    #[serde(default)]
    pub colours: BTreeMap<String, String>,
    /// Right rail width in px.
    #[serde(default = "default_rail")]
    pub rail_width: f32,
    /// Session sidebar width in px.
    #[serde(default = "default_sidebar")]
    pub sidebar_width: f32,
    #[serde(default)]
    pub selected: Option<String>,
    /// Start with every group of the task list unfolded (a command-line aid; never saved).
    #[serde(default, skip_serializing)]
    pub unfold: bool,
    /// Start the Files tree on the changed files only (a command-line aid; never saved).
    #[serde(default, skip_serializing)]
    pub changed_only: bool,
    /// Session titles by session id. The server has no title field yet (PATCH
    /// /v1/sessions/{id} {title} does not exist), so the front-end keeps them here.
    #[serde(default)]
    pub titles: BTreeMap<String, String>,
    /// The appearance chosen in Settings (persisted); the system's when `System`.
    #[serde(default)]
    pub appearance: Appearance,
    #[serde(default)]
    pub bot_block_open: bool,
    /// An appearance forced on the command line for this launch (never saved).
    #[serde(default, skip_serializing)]
    pub appearance_override: Option<Appearance>,
}

fn default_rail() -> f32 {
    640.0
}

fn default_sidebar() -> f32 {
    crate::sidebar::DEFAULT_WIDTH
}

impl Default for UiConfig {
    fn default() -> Self {
        UiConfig { tab_order: Vec::new(), colours: BTreeMap::new(), rail_width: 640.0, sidebar_width: crate::sidebar::DEFAULT_WIDTH, selected: None, unfold: false, changed_only: false, titles: BTreeMap::new(), appearance: Appearance::System, appearance_override: None, bot_block_open: false }
    }
}

impl UiConfig {
    pub fn parse(text: &str) -> UiConfig {
        serde_json::from_str(text).unwrap_or_default()
    }
}

/// The record `sandbar up` writes for serve: the port the API listens on.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ServeRecord {
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub api_port: Option<u16>,
}

#[cfg(test)]
mod prs_decode_tests {
    use super::*;

    #[test]
    fn task_without_prs_decodes_empty_vec() {
        let t: Task = serde_json::from_value(serde_json::json!({"id": "t1", "state": "running"})).unwrap();
        assert!(t.prs.is_empty());
    }

    #[test]
    fn task_and_merge_ticket_decode_prs_array() {
        let v = serde_json::json!({
            "id": "m1",
            "workflow": "merge",
            "state": "awaiting_ruling",
            "prs": [
                {"repo": "app", "number": 12, "url": "https://github.com/acme/app/pull/12", "state": "OPEN", "ci_state": "FAILURE", "review_state": "APPROVED", "merge_state": "CLEAN"},
                {"repo": "web", "number": 7, "url": "https://github.com/acme/web/pull/7", "state": "MERGED", "ci_state": "SUCCESS", "review_state": "", "merge_state": "CLEAN"}
            ]
        });
        let d: TaskDetail = serde_json::from_value(v).unwrap();
        assert_eq!(d.task.prs.len(), 2);
        assert_eq!(d.task.prs[0].repo, "app");
        assert_eq!(d.task.prs[0].number, 12);
        assert_eq!(d.task.prs[0].ci_state, "FAILURE");
        assert_eq!(d.task.prs[1].state, "MERGED");
    }
}
