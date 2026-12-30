//! The types the agent runtime exchanges with the control plane, and the constants a round's
//! budget is made of.
//!
//! The activity inputs moved with the rounds that read them (`AgentIn`, `ReviewIn`, the
//! findings a reviewer hands back). The activity outputs (`AgentOut`, `ReviewOut`) stay in
//! `control::types`, which builds them from a round's own result. `control::types` re-exports
//! everything here under the same names, so the workflow, the API, the history and the CLI do
//! not change. `PERMISSIONS` is the role vocabulary the sandbox checks; `SESSION_PERMISSIONS`
//! is a session's own (it adds `full-access`, which runs no sandbox); `control::roles`
//! re-exports them for the project-file validation that stays there.
#![allow(unreachable_pub)]
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use rpi_agent::AgentEvent;

/// The permissions a role may declare, from narrowest to widest: the vocabulary the Seatbelt
/// sandbox makes a policy for. A task's agent rounds and the reviewer use this vocabulary.
pub const PERMISSIONS: &[&str] = &["read-only", "workspace-write", "extended"];

/// The permission a SESSION runs its turns under, from narrowest to widest: the two sandboxed
/// ones and `full-access`, which runs the turn's commands without `sandbox-exec` at all. It is
/// the session's own choice (261203: a session can be given full access); a task's agent
/// rounds and the reviewer never leave `PERMISSIONS`.
pub const SESSION_PERMISSIONS: &[&str] = &["read-only", "workspace-write", "full-access"];

/// The session permission that runs commands unsandboxed, in the host's own environment.
pub const FULL_ACCESS: &str = "full-access";

/// Whether a session may run under this permission.
pub fn is_session_permission(permission: &str) -> bool {
    SESSION_PERMISSIONS.contains(&permission)
}

/// How long a round may go with no completed model call and no returned tool call before it
/// is stalled and stopped, when the project file names no `agent_stall_s`.
pub const DEFAULT_AGENT_STALL_S: u64 = 300;
/// The developer round's input-token NOTICE POINT when the project file names no
/// `agent_token_budget`: a round that passes it records one notice line and runs on (261204:
/// it is counted, not a ceiling; nothing stops, fails or waits on it).
pub const DEFAULT_AGENT_TOKEN_BUDGET: u64 = 50_000_000;
/// The developer round's turn notice point when the project file names no
/// `agent_turn_budget`: counted like the token one, and never a reason to stop.
pub const DEFAULT_AGENT_TURN_BUDGET: u64 = 300;
/// How long a review may go with no completed model call and no returned tool call before it
/// is stalled, when the project file names no `review_stall_s`.
pub const DEFAULT_REVIEW_STALL_S: u64 = 300;
/// A session job's default timeout: a command that became a job is killed when it has run
/// this long and its exit is delivered as a timeout. A session has no declared command
/// budget: one command that never returns must not live for ever. The task round keeps its
/// own declared timeout instead.
pub const DEFAULT_SESSION_BASH_TIMEOUT_S: u64 = 10 * 60;
/// How long a session's bash call waits for its command before the command becomes a job.
pub const DEFAULT_SESSION_JOB_WAIT_S: u64 = crate::jobs::INLINE_WAIT_S;
/// How long a session turn may go with no completed model call and no returned tool call
/// before it is stalled. A job never counts: while the runner waits for one the detector
/// rests, and a job dies at its own timeout first.
pub const DEFAULT_SESSION_STALL_S: u64 = 600;
/// The review's input-token NOTICE POINT when the project file names no
/// `review_token_budget`: a review that passes it records one notice line and runs on to its
/// own report (261204: counted, not a ceiling; a review is never failed for its cost).
pub const DEFAULT_REVIEW_TOKEN_BUDGET: u64 = 10_000_000;
/// The review's turn notice point when the project file names no `review_turn_budget`.
pub const DEFAULT_REVIEW_TURN_BUDGET: u64 = 300;

/// Host directory of one task's worktree, inside that task's run directory:
/// `<task-dir>/<task-id>-<repo-id>`, where `<task-dir>` is `<runs-root>/<task-id>`.
/// The directory basename is the git-internal worktree name, so it is unique per task:
/// a new task on the same repository never reuses the previous task's worktree name.
pub fn task_worktree_dir(task_dir: &Path, task_id: &str, repo_id: &str) -> PathBuf {
    task_dir.join(format!("{task_id}-{repo_id}"))
}

pub fn default_agent_stall_s() -> u64 {
    DEFAULT_AGENT_STALL_S
}

pub fn default_agent_token_budget() -> u64 {
    DEFAULT_AGENT_TOKEN_BUDGET
}

pub fn default_agent_turn_budget() -> u64 {
    DEFAULT_AGENT_TURN_BUDGET
}

pub fn default_review_stall_s() -> u64 {
    DEFAULT_REVIEW_STALL_S
}

pub fn default_session_bash_timeout_s() -> u64 {
    DEFAULT_SESSION_BASH_TIMEOUT_S
}

pub fn default_session_job_wait_s() -> u64 {
    DEFAULT_SESSION_JOB_WAIT_S
}

pub fn default_session_stall_s() -> u64 {
    DEFAULT_SESSION_STALL_S
}

pub fn default_review_token_budget() -> u64 {
    DEFAULT_REVIEW_TOKEN_BUDGET
}

pub fn default_review_turn_budget() -> u64 {
    DEFAULT_REVIEW_TURN_BUDGET
}

/// Why a round that made no progress is stopped. Named once so the activity and the task's
/// wait say exactly the same thing.
pub fn stall_reason(seconds: u64) -> String {
    format!("stalled for {seconds} s: no model call or tool result")
}

pub fn streamed_output(event: &AgentEvent) -> bool {
    matches!(event, AgentEvent::MessageUpdate { .. })
}

/// The words a developer round that stopped at its cost ceiling wrote (before 261204).
/// NOTHING writes them now: a round counts its cost and runs on, and this is kept only so
/// the rows and reasons old rounds stored still read and still classify (`RoundCause::Budget`).
pub fn agent_budget_reason(tokens: u64, turns: i64) -> String {
    format!("agent budget reached ({tokens} tokens, {turns} turns); it was still working; approve to continue, reject to stop")
}

/// The words a review that reached its cost ceiling wrote (before 261204). Nothing writes
/// them now; kept so the reason an old round stored still reads and still classifies.
pub fn review_budget_reason(tokens: u64, turns: i64) -> String {
    format!("review budget reached ({tokens} tokens, {turns} turns); it was still working; a person must decide")
}

/// A count as the notice line writes it: `52.1M`, `980k`, `512`.
fn notice_count(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{}k", n / 1_000)
    } else {
        n.to_string()
    }
}

/// The ONE notice line a round records when it passed its token or turn notice point, else
/// `None` (261204). The thresholds are notice points, not ceilings: the round counts its cost
/// and runs on, and this line is what a person reads to see that a run got expensive. It stops
/// nothing, fails nothing and asks nobody; the round's status and its stall detector, a
/// person's Stop, its own report and an infrastructure failure are untouched.
///
/// `what` is the round's own noun (`round`, `review`), `tokens` its whole input over the
/// round (`input` plus cache reads and writes) and `turns` its model turns.
pub fn cost_notice(what: &str, tokens: u64, turns: i64, token_threshold: u64, turn_threshold: u64) -> Option<String> {
    let turns = turns.max(0) as u64;
    if tokens <= token_threshold && turns <= turn_threshold {
        return None;
    }
    Some(format!(
        "this {what} used {} tokens and {turns} turns; it passed the notice threshold ({} tokens, {} turns): counted, not stopped",
        notice_count(tokens),
        notice_count(token_threshold),
        turn_threshold,
    ))
}

/// Why a round stopped, as the workflow decides what happens next (261203: infrastructure
/// interruptions resume by themselves; a stall and the agent's own failure ask a person).
/// The class travels on the reason line as a field a machine reads back
/// (`cause: infrastructure`), so no caller has to parse the prose. `Budget` covers the round's
/// own wall clock and the token/turn ceiling rounds had before 261204.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RoundCause {
    /// The control plane restarted or the connection to the model broke, or the model
    /// provider's usage limit (its 429) stopped the round: not the round's doing, so the
    /// round runs again from the kept work.
    Infrastructure,
    /// The round's own end: a reported error, an invalid final report, a tool panic, a stop
    /// by a person, anything that is not one of the other three.
    Agent,
    /// The round stopped at a budget: its wall-clock limit, or (before 261204) its tokens or
    /// its turns. The cost thresholds are notice points now and stop nothing, so a round
    /// reaches this class only through its declared wall clock; the token/turn stops of older
    /// rounds are kept so their rows and reasons still read and display.
    Budget,
    /// The round stopped because it made no progress.
    Stall,
}

impl RoundCause {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Infrastructure => "infrastructure",
            Self::Agent => "agent",
            Self::Budget => "budget",
            Self::Stall => "stall",
        }
    }

    pub fn is_infrastructure(self) -> bool {
        self == Self::Infrastructure
    }

    pub fn parse(word: &str) -> Option<Self> {
        match word.trim() {
            "infrastructure" => Some(Self::Infrastructure),
            "agent" => Some(Self::Agent),
            "budget" => Some(Self::Budget),
            "stall" => Some(Self::Stall),
            _ => None,
        }
    }

    /// The field a reason line ends with: ` (cause: infrastructure)`, on the reason's first
    /// line whatever follows it.
    pub fn on_reason(self, reason: &str) -> String {
        let (first, rest) = match reason.split_once('\n') {
            Some((first, rest)) => (first, Some(rest)),
            None => (reason, None),
        };
        match rest {
            Some(rest) => format!("{first} ({})\n{rest}", self.field()),
            None => format!("{first} ({})", self.field()),
        }
    }

    pub fn field(self) -> String {
        format!("cause: {}", self.as_str())
    }
}

/// What a reason said before the class was written after it: `cause_of_reason` reads the
/// field back, `reason_without_cause` removes it. A reason without the field is returned as it
/// is (a reason from before the field existed, or one that is not a round's stop).
pub fn cause_of_reason(reason: &str) -> Option<RoundCause> {
    let first = reason.lines().next()?;
    let at = first.rfind(" (cause: ")?;
    let word = first[at + " (cause: ".len()..].strip_suffix(')')?;
    RoundCause::parse(word)
}

pub fn reason_without_cause(reason: &str) -> String {
    if cause_of_reason(reason).is_none() {
        return reason.to_owned();
    }
    match reason.split_once('\n') {
        Some((first, rest)) => {
            let first = first.rfind(" (cause: ").map(|at| &first[..at]).unwrap_or(first);
            format!("{first}\n{rest}")
        }
        None => reason.rfind(" (cause: ").map(|at| reason[..at].to_owned()).unwrap_or_else(|| reason.to_owned()),
    }
}

/// Classify why a round stopped from what it said: its first line only. A message may go on
/// to quote what it found — a worktree the round refused lists the dirty files, and a file may
/// be called `timeout.rs` — and a class read from such a list would retry a round that is the
/// agent's own end. A budget and a stall say so in so many words and are read first (an
/// infrastructure message may say "timed out" too); then the marks of infrastructure (the
/// control plane restarted or the connection to the model broke: an interrupted SSE body, a
/// reset connection, a gateway's 5xx, the serve process changed, a worker that lost its
/// heartbeat, the model provider's 429 usage limit — 261204: the provider's quota is not
/// the agent's doing either); everything else is the round's own end.
pub fn round_cause(text: &str) -> RoundCause {
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let t = first.to_lowercase();
    if t.contains("budget reached") || t.contains("timed out after") {
        return RoundCause::Budget;
    }
    if t.contains("stalled for ") {
        return RoundCause::Stall;
    }
    if is_infrastructure_text(&t) {
        return RoundCause::Infrastructure;
    }
    RoundCause::Agent
}

/// The words of an infrastructure failure, lower case — the one table both rounds read
/// (261203's interruptions and 261204-LFsU's lost heartbeat). `timed out` is among them: a
/// model request or an activity that timed out is the connection or the worker, never the
/// round's own wall clock (that one says "timed out after N s" and was read as a budget
/// first). A lost heartbeat says so in Temporal's words (`activity Heartbeat timeout`), in
/// the control plane's older sentence (`run_agent timed out (the worker died or lost its
/// heartbeat)`) or in the runtime's own reason (`heartbeat lost at step N; resuming`).
const INFRASTRUCTURE_MARKS: &[&str] = &[
    "interrupted",
    "sse error",
    "sse body",
    "connection reset",
    "reset by peer",
    "broken pipe",
    "connection closed",
    "connection aborted",
    "connection refused",
    "unexpected eof",
    "error sending request",
    "timed out",
    "timeout",
    "bad gateway",
    "service unavailable",
    "database_unavailable",
    "database unavailable",
    "workspace_billing",
    "gateway timeout",
    "gateway error",
    "internal server error",
    "upstream",
    "heartbeat",
    "heartbeat timeout",
    "heartbeat timed out",
    "lost its heartbeat",
    "lost the heartbeat",
    "worker died",
    "worker shutdown",
    "serve process changed",
    "control plane restarted",
    "control-plane restart",
    "writer lease is already held",
];

fn is_infrastructure_text(t: &str) -> bool {
    if INFRASTRUCTURE_MARKS.iter().any(|m| t.contains(m)) {
        return true;
    }
    // The model provider's 429: its usage limit, the provider's quota (261204).
    if provider_quota(t) {
        return true;
    }
    // `http error 502: …` (the gateway's own failure) and `http error 503: …` are
    // infrastructure; a 4xx is the request's own problem. `http error: …` with no status is a
    // transport failure (the connection to the model broke).
    let mut rest = t;
    while let Some(at) = rest.find("http error ") {
        let after = &rest[at + "http error ".len()..];
        let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() {
            return after.starts_with(':');
        }
        if let Ok(status) = digits.parse::<u16>() {
            if (500..600).contains(&status) {
                return true;
            }
        }
        rest = after;
    }
    false
}

/// Whether a round's words name a provider's quota: an HTTP 429 that says what it is (a
/// usage limit, a rate limit, a quota, too many requests). The 429 is read as the status it
/// is — a number on its own — so a token count that happens to contain the digits is not one.
pub fn provider_quota(text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    let status_429 = t.match_indices("429").any(|(at, _)| {
        let before = at > 0 && t[..at].ends_with(|c: char| c.is_ascii_digit());
        let after = t[at + 3..].starts_with(|c: char| c.is_ascii_digit());
        !before && !after
    });
    status_429 && ["usage limit", "rate limit", "quota", "too many requests", "limit reached", "limit exceeded"].iter().any(|k| t.contains(k))
}

/// The reset time a provider's message names (`… will reset at 2026-12-04 06:26:18`), read up
/// to the quote, brace or sentence end that follows it.
pub fn reset_time(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let at = ["resets at", "reset at", "reset_at"]
        .iter()
        .filter_map(|k| lower.find(k).map(|i| i + k.len()))
        .min()?;
    let rest = text[at..].trim_start_matches([' ', ':', '=']);
    let end = rest.find([ '"', '\\', '}', ';', ',', '(', ')' ]).unwrap_or(rest.len());
    let when = rest[..end].trim().trim_end_matches('.').trim();
    (!when.is_empty()).then(|| when.to_owned())
}

pub fn default_permission() -> String {
    "workspace-write".to_owned()
}

/// The permission a session starts with when neither the request nor the project's `[sessions]`
/// names one: today's default, the sandbox as it is.
pub fn default_session_permission() -> String {
    "workspace-write".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoTarget {
    pub id: String,
    pub branch: String,
    pub mode: String,
    pub base_commit: String,
    pub worktree: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentIn {
    pub task: String,
    pub project: String,
    /// The repository the agent works in (quickdev: the first repository that has verifications,
    /// else the first declared one).
    pub repo: RepoTarget,
    /// Every repository of the task, in mount order: the working repository first, then the
    /// rest in declaration order. Empty on an execution replayed from before this field
    /// existed; the activity then mounts the working repository alone.
    #[serde(default)]
    pub repos: Vec<RepoTarget>,
    #[serde(default)]
    pub declared_repos: Vec<String>,
    pub spec: String,
    pub run_dir: String,
    pub role: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub fallback: Vec<String>,
    #[serde(default)]
    pub declared_model: String,
    /// The thinking level this round runs at (`medium` when nothing pins one).
    #[serde(default = "default_thinking")]
    pub thinking: String,
    /// The role's prompt text, read at task creation.
    #[serde(default)]
    pub role_prompt: String,
    /// The role's permission: the in-process agent's tool allowlist.
    #[serde(default = "default_permission")]
    pub permission: String,
    /// The project's declared verification items, as (id, repo id or "*", command).
    #[serde(default)]
    pub verifications: Vec<(String, String, String)>,
    /// Verification id -> built-in tool name, for the items that are built-ins.
    #[serde(default)]
    pub verification_tools: BTreeMap<String, String>,
    #[serde(default)]
    pub checks_summary: Option<String>,
    /// The agent round: 1 for the first run, one more for every rework round.
    #[serde(default = "default_agent_round")]
    pub round: i64,
    /// True for an agent run that follows a review with blocking findings.
    #[serde(default)]
    pub rework: bool,
    /// True when this run continues a round that stopped at its budget: the worktree keeps
    /// its uncommitted work and is not reset before the agent starts.
    #[serde(default)]
    pub resume: bool,
    #[serde(default)]
    pub rebase_resolution: bool,
    /// An explicit wall-clock limit in seconds. Absent means no wall-clock limit.
    #[serde(default)]
    pub agent_timeout: Option<u64>,
    /// Stop when no model call completes and no tool call returns for this many seconds.
    #[serde(default = "default_agent_stall_s")]
    pub agent_stall_s: u64,
    /// The round's input-token NOTICE POINT (the project file's `agent_token_budget`): when
    /// the round's whole input passes it, the round records one notice line and runs on.
    /// It stops nothing and asks nobody (261204): it is a threshold to be seen, not a ceiling.
    #[serde(default = "default_agent_token_budget")]
    pub agent_token_budget: u64,
    /// The round's turn notice point (`agent_turn_budget`): counted and noticed like the
    /// token one, never a reason to stop.
    #[serde(default = "default_agent_turn_budget")]
    pub agent_turn_budget: u64,
    #[serde(default)]
    pub build_cache: Option<crate::build_cache::BuildCache>,
    #[serde(default)]
    pub github_auth: Option<GithubAuthIn>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GithubAuthIn {
    pub token_path: String,
    pub host: String,
}

pub fn default_agent_round() -> i64 {
    1
}

pub fn default_thinking() -> String {
    crate::model::DEFAULT_THINKING.to_owned()
}

/// One finding a reviewer handed back. `blocking` is the reviewer's claim; the workflow
/// decides whether it opens a rework round.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ReviewFinding {
    #[serde(default)]
    pub blocking: bool,
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub line: u64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub spec_quote: String,
    #[serde(default)]
    pub reproduction: String,
}

/// One note a reviewer handed back: a finding that never blocks. It has no `blocking`
/// flag, so the workflow cannot mistake it for one by accident.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ReviewNote {
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub line: u64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub spec_quote: String,
    #[serde(default)]
    pub reproduction: String,
}

/// One verification result as the reviewer sees it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ReviewVerification {
    pub item: String,
    pub verdict: String,
    #[serde(default)]
    pub duration_s: f64,
}

/// One review activity: the reviewer judges the changed worktrees, never writes them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewContinuation {
    pub prior_round: i64,
    pub prior_findings: Vec<ReviewFinding>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewIn {
    pub task: String,
    pub project: String,
    /// 1 for the first review, one more per rework round.
    pub round: i64,
    /// An explicit wall-clock limit in seconds, from the workflow's `review_timeout`.
    /// Absent means no wall-clock limit.
    #[serde(default)]
    pub timeout_s: Option<u64>,
    /// Stop when no model call completes and no tool call returns for this many seconds.
    #[serde(default = "default_review_stall_s")]
    pub stall_s: u64,
    /// The review's input-token NOTICE POINT (the project file's `review_token_budget`).
    /// A review that passes it records one notice line and runs on to its own report; it is
    /// never failed for its cost (261204).
    #[serde(default = "default_review_token_budget")]
    pub token_budget: u64,
    /// The review's turn notice point (`review_turn_budget`): counted, never a ceiling.
    #[serde(default = "default_review_turn_budget")]
    pub turn_budget: u64,
    /// The worktrees the task changed, in declaration order. The first is the reviewer's cwd.
    pub worktrees: Vec<RepoTarget>,
    #[serde(default)]
    pub repos: Vec<RepoTarget>,
    /// The task's spec (its description plus the names of its spec files).
    pub spec: String,
    /// Item, verdict and duration of every verification that ran.
    pub verifications: Vec<ReviewVerification>,
    /// Repository layout: one line per declared repository and worktree.
    pub layout: String,
    pub role: String,
    pub role_prompt: String,
    pub model: String,
    #[serde(default)]
    pub fallback: Vec<String>,
    /// The thinking level this review runs at (`medium` when nothing pins one).
    #[serde(default = "default_thinking")]
    pub thinking: String,
    pub permission: String,
    pub run_dir: String,
    #[serde(default)]
    pub continuation: Option<ReviewContinuation>,
    #[serde(skip)]
    pub retry_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict_resolution: Option<ConflictResolutionReview>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConflictResolutionReview {
    pub paths: Vec<String>,
    pub delta_diff: String,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewOut {
    /// done | failed (anything but done is a failed review: a person decides).
    pub status: String,
    pub findings: Vec<ReviewFinding>,
    /// Non-blocking findings, kept apart so they can never open a rework round.
    #[serde(default)]
    pub notes: Vec<ReviewNote>,
    /// The reviewer's report, for the reason a person reads.
    #[serde(default)]
    pub report: Value,
    #[serde(default)]
    pub session: String,
    pub token_id: String,
    pub activity_id: i64,
    #[serde(default)]
    pub round: i64,
}

#[cfg(test)]
mod streamed_output_tests {
    use super::*;
    use std::sync::Arc;

    use rpi_ai::types::{Api, AssistantMessage, AssistantMessageEvent};

    fn partial() -> Arc<AssistantMessage> {
        Arc::new(AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "m", 0))
    }

    fn update(event: AssistantMessageEvent) -> AgentEvent {
        AgentEvent::MessageUpdate { message_id: None, message: partial(), assistant_message_event: Box::new(event) }
    }

    #[test]
    fn a_delta_of_a_call_in_flight_shows_the_call_is_alive() {
        for event in [
            AssistantMessageEvent::TextDelta { content_index: 0, delta: "a".into(), partial: partial() },
            AssistantMessageEvent::ThinkingDelta { content_index: 0, delta: "a".into(), partial: partial() },
            AssistantMessageEvent::ToolCallDelta { content_index: 0, delta: "{".into(), partial: partial() },
        ] {
            assert!(streamed_output(&update(event)), "a streamed delta is output of a live call");
        }
    }

    #[test]
    fn an_event_that_is_not_streamed_output_is_not_progress() {
        assert!(!streamed_output(&AgentEvent::TurnStart));
        assert!(!streamed_output(&AgentEvent::AgentStart));
        assert!(!streamed_output(&AgentEvent::ToolExecutionStart { tool_call_id: "c".into(), tool_name: "bash".into(), args: serde_json::json!({}) }));
    }
}

#[cfg(test)]
mod round_cause_tests {
    use super::*;

    #[test]
    fn each_class_maps_from_the_error_text() {
        // Infrastructure: the control plane restarted or the connection to the model broke.
        for text in [
            "agent: sse error: interrupted",
            "agent: sse error: interrupted sse body: connection closed",
            "agent: sse error: error reading sse body: error reading a frame",
            "agent: http error: error sending request for url (http://127.0.0.1:8793/v1/chat/completions): connection reset by peer",
            "agent: http error 502: Bad Gateway",
            "agent: http error 503: Service Unavailable",
            "agent: http error 500: Internal Server Error: upstream connect error",
            "run_agent failed: Activity task failed: heartbeat timed out",
            "activity Heartbeat timeout",
            "the worker lost the heartbeat",
            "heartbeat lost at step 7; resuming",
            "run_agent timed out (the worker died or lost its heartbeat while the agent ran)",
            "interrupted: the control plane restarted while the round ran (the serve process changed)",
            // The model provider's usage limit (261204): the provider's quota, not the agent's
            // doing, with the time it resets.
            "agent: http error 429: {\"error\":{\"code\":\"1308\",\"message\":\"Usage limit reached for 5 hour. Your limit will reset at 2026-12-04 06:26:18\"}}",
            "review: http error 429: Rate limit exceeded",
            "HTTP 429 Too Many Requests",
            // The words may start on the second line.
            "\nagent: sse error: interrupted\n(what followed is not read)",
        ] {
            assert_eq!(round_cause(text), RoundCause::Infrastructure, "{text}");
        }
        // The reset time the provider names, and none when it names none.
        assert_eq!(reset_time("agent: http error 429: {\"error\":{\"message\":\"Usage limit reached for 5 hour. Your limit will reset at 2026-12-04 06:26:18\"}}").as_deref(), Some("2026-12-04 06:26:18"));
        assert_eq!(reset_time("review: http error 429: Rate limit exceeded"), None);
        // The agent's own failure: a reported error, an invalid final report, a tool panic.
        for text in [
            "The agent ended without a valid final_report.",
            "agent: task 123 panicked with message \"index out of bounds\"",
            "run_agent ended with status \"blocked\": Implemented the change but could not reach the knowledge repository.",
            "agent: http error 401: token is unknown, revoked or expired",
            "agent: http error 400: bad request",
            // A number that happens to contain 429 is not a provider's answer.
            "the run used 1429 tokens over its limit reached",
            "stopped by a person",
            "Agent reported done but changed nothing.",
            "The agent moved HEAD itself in app (forbidden)",
            "worktree /tmp/app is dirty before the run",
            // What a refusal goes on to list is not what it says: a dirty file may be called
            // `timeout.rs`, and the list is not an interruption.
            "worktree /tmp/app is dirty before the run (reset or commit it first):\n M src/timeout.rs\n?? heartbeat.rs\n M upstream/mod.rs",
        ] {
            assert_eq!(round_cause(text), RoundCause::Agent, "{text}");
        }
        // A budget: the cost ceiling, or the round's own wall clock (never an infrastructure
        // failure, though it says "timed out").
        assert_eq!(round_cause("agent budget reached (50000001 tokens, 12 turns); it was still working; approve to continue, reject to stop"), RoundCause::Budget);
        assert_eq!(round_cause("agent round timed out after 3600 s"), RoundCause::Budget);
        assert_eq!(round_cause("review timed out after 1800 s"), RoundCause::Budget);
        // A stall.
        assert_eq!(round_cause("stalled for 300 s: no model call or tool result"), RoundCause::Stall);
    }

    #[test]
    fn a_transcript_writer_lease_the_harness_refused_is_infrastructure() {
        let lease = "writer lease is already held for /Users/x/Library/Application Support/sandbar/sessions/chat/sandbar/2026/12/261205-5EgR/transcript.jsonl";
        for text in [
            format!("harness: {lease}"),
            format!("run_agent failed: harness: {lease}"),
            format!("cannot open transcript /x/transcript.jsonl: {lease}"),
            format!("\nagent: {lease}\n(what followed is not read)"),
        ] {
            assert_eq!(round_cause(&text), RoundCause::Infrastructure, "{text}");
        }
        assert_eq!(round_cause("agent: the writer released its lease and the file reopened"), RoundCause::Agent, "only the refusal is infrastructure");
    }

    #[test]
    fn the_cause_is_a_field_on_the_reason_and_comes_back_off_it() {
        let reason = RoundCause::Infrastructure.on_reason("interrupted three times: the connection to the model broke; approve to resume the round, reject to stop");
        assert_eq!(reason, "interrupted three times: the connection to the model broke; approve to resume the round, reject to stop (cause: infrastructure)");
        assert_eq!(cause_of_reason(&reason), Some(RoundCause::Infrastructure));
        assert_eq!(reason_without_cause(&reason), "interrupted three times: the connection to the model broke; approve to resume the round, reject to stop");

        // The field sits at the end of the reason's first line; what follows is untouched.
        let blocked = RoundCause::Agent.on_reason("run_agent ended with status \"blocked\": Stopped.\nOpen questions:\n- Which way?");
        assert_eq!(blocked, "run_agent ended with status \"blocked\": Stopped. (cause: agent)\nOpen questions:\n- Which way?");
        assert_eq!(reason_without_cause(&blocked), "run_agent ended with status \"blocked\": Stopped.\nOpen questions:\n- Which way?");

        // A reason with no field is returned as it is.
        let old = "verification red: control-tests: test_div";
        assert_eq!(cause_of_reason(old), None);
        assert_eq!(reason_without_cause(old), old);
        for (cause, word) in [(RoundCause::Infrastructure, "infrastructure"), (RoundCause::Agent, "agent"), (RoundCause::Budget, "budget"), (RoundCause::Stall, "stall")] {
            assert_eq!(cause.as_str(), word);
            assert_eq!(RoundCause::parse(word), Some(cause));
        }
        assert_eq!(RoundCause::parse("nope"), None);
    }

    /// 261204: the cost thresholds are notice points. A round that passes one gets ONE line
    /// with its numbers, and the line says it is counted, not stopped; a round under both
    /// points gets none. The words of an old stop are not part of it.
    #[test]
    fn a_round_past_its_thresholds_gets_one_notice_line_and_nothing_else() {
        assert_eq!(cost_notice("round", 50_000_000, 300, 50_000_000, 300), None, "at the point is not past it");
        assert_eq!(cost_notice("round", 1_000, 1, 50_000_000, 300), None, "a cheap round has nothing to notice");
        let line = cost_notice("round", 52_100_000, 214, 50_000_000, 300).expect("past the token point");
        assert_eq!(line, "this round used 52.1M tokens and 214 turns; it passed the notice threshold (50.0M tokens, 300 turns): counted, not stopped");
        assert!(!line.contains('\n'), "one line, not one per step: {line}");
        assert!(!line.to_lowercase().contains("budget reached"), "a notice is not the words of a stop: {line}");
        assert_eq!(round_cause(&line), RoundCause::Agent, "the notice is not a stop of any class");
        assert!(cost_notice("round", 1, 301, 50_000_000, 300).is_some(), "the turn point counts too");
        let review = cost_notice("review", 12_000_000, 30, 10_000_000, 300).expect("past the review point");
        assert!(review.starts_with("this review used 12.0M tokens and 30 turns"), "{review}");
        // The old stop's words are still the old stop's words: the class still reads them.
        assert_eq!(round_cause(&agent_budget_reason(50_000_001, 12)), RoundCause::Budget);
        assert_eq!(round_cause(&review_budget_reason(10_000_001, 12)), RoundCause::Budget);
    }
}
