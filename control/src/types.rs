//! Shared types: the workflow input/result, every activity's input/output, and the state names.
#![allow(unreachable_pub)]
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

// The agent runtime's types moved to the `sandbar-agent` crate with the rounds that read
// them; the activity inputs and the findings are re-exported here under their old names, so
// the workflow, the API, the history and the CLI do not change. The activity OUTPUTS
// (`AgentOut`, `ReviewOut`) are built here from a round's own result and stay here.
pub use sandbar_agent::types::default_permission;
pub use sandbar_agent::types::{
    AgentIn, ConflictResolutionReview, GithubAuthIn, PERMISSIONS, RepoTarget, ReviewContinuation, ReviewFinding, ReviewIn, ReviewNote, ReviewVerification,
    DEFAULT_AGENT_STALL_S, DEFAULT_AGENT_TOKEN_BUDGET, DEFAULT_AGENT_TURN_BUDGET,
    DEFAULT_REVIEW_STALL_S, DEFAULT_REVIEW_TOKEN_BUDGET, DEFAULT_REVIEW_TURN_BUDGET,
    DEFAULT_SESSION_BASH_TIMEOUT_S, DEFAULT_SESSION_JOB_WAIT_S, DEFAULT_SESSION_STALL_S,
    agent_budget_reason, review_budget_reason, stall_reason, task_worktree_dir,
    default_agent_stall_s, default_agent_token_budget, default_agent_turn_budget,
    default_review_stall_s, default_review_token_budget, default_review_turn_budget,
    default_session_bash_timeout_s, default_session_job_wait_s, default_session_stall_s,
    cause_of_reason, reason_without_cause, provider_quota, reset_time, round_cause, RoundCause,
};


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

pub const QUEUE: &str = "sandbar";
pub const WORKFLOW_NAME: &str = "quickdev";
pub const LAND_ONLY_WORKFLOW_NAME: &str = "land-only";
/// The built-in workflow of a merge ticket: verifies the bot branch, waits for a person,
/// then fast-forwards the project branch to it (261204-xLfa).
pub const MERGE_WORKFLOW_NAME: &str = "merge";
/// Marker id for `ctx.patched`: any change to the command sequence of a running execution
/// goes behind this one constant.
pub const PATCH_COMMAND_SEQUENCE: &str = "quickdev-v1-command-sequence";
/// Marker id for the approval wait inserted into quickdev: an execution that started before
/// it existed replays without the wait (it never recorded the marker), a new one records it.
pub const PATCH_APPROVAL_WAIT: &str = "quickdev-v2-approval-wait";
/// Marker id for the stale-base rebase and re-verification inserted after approval: an
/// execution that started before it existed keeps the old "land once, close canceled on a
/// refusal" shape.
pub const PATCH_STALE_BASE_REBASE: &str = "quickdev-v3-stale-base-rebase";
/// Marker id for keeping a non-done agent's work and waiting for a person: an execution that
/// started before it existed keeps closing blocked/failed agents canceled at once.
pub const PATCH_AGENT_RULING: &str = "quickdev-v4-agent-ruling";
/// Marker id for the review and rework rounds inserted between the verifications and the
/// approval wait: an execution that started before it existed replays without them.
pub const PATCH_REVIEW_ROUNDS: &str = "quickdev-v5-review-rounds";
/// Marker id for a red verification opening a rework round instead of closing the task:
/// an execution that started before it existed keeps closing a pre-approval red canceled.
pub const PATCH_VERIFICATION_REWORK: &str = "quickdev-v6-verification-rework";
/// Marker id for the split of the one Approve button into Continue and Approve: an execution
/// that started before it existed replays with the old rule (an approve continues a budget
/// stop and lands an unreviewed agent report), a new one waits for `continue` at a stopped
/// round and accepts `approve` only after a clean review.
pub const PATCH_CONTINUE_ROUND: &str = "quickdev-v7-continue-round";
/// Marker id for an infrastructure interruption of a round (the control plane restarted, the
/// connection to the model broke, a lost heartbeat) resuming by itself instead of waiting for
/// a person: an execution that started before it existed keeps the old wait at the first
/// interruption. Always after the continue rule: a resumed round starts through the continue
/// path. It carries the id 261204-LFsU wrote for the lost-heartbeat case (its only
/// infrastructure interruption then); 261204-WpSo widened the same marker to every
/// infrastructure cause, so an execution that recorded it keeps resuming on replay.
pub const PATCH_INFRASTRUCTURE_RETRY: &str = "quickdev-v8-heartbeat-resume";
/// Marker id for a landing's rebase conflict becoming its own cause and starting a bounded
/// resolution round (261204-f1WE). An execution that began before it keeps the old wait at a
/// rebase conflict (a person approves, which retries the same landing), so its recorded
/// commands replay exactly as they ran.
pub const PATCH_REBASE_CONFLICT: &str = "quickdev-v9-rebase-conflict";
pub const PATCH_BOT_SIGNING: &str = "quickdev-v10-bot-signing";
pub const PATCH_BOT_BRANCH_LANDING: &str = "quickdev-v11-bot-branch-landing";
pub const PATCH_RED_LANDING_CONTINUE: &str = "quickdev-v12-red-landing-continue";
pub const PATCH_ROUND_SLOTS: &str = "quickdev-v13-round-slots";
pub const PATCH_ROUND_QUEUE: &str = "quickdev-v14-round-queue";
pub const PATCH_EARNED_CHECKS_STAND: &str = "quickdev-v15-earned-checks-stand";
pub const PATCH_LANDING_WAITS_FOR_MERGE_TICKET: &str = "quickdev-v16-landing-waits-for-merge-ticket";
pub const PATCH_VERIFY_AGAIN: &str = "quickdev-v17-verify-again";
pub const PATCH_UNMEASURED_ITEMS: &str = "quickdev-v18-unmeasured-items";
pub const PATCH_SLOT_WAIT: &str = "quickdev-v19-slot-wait";
pub const PATCH_CONFLICT_REVIEW_CONTEXT: &str = "quickdev-v20-conflict-review-context";
#[doc = "Marker id for review-session continuity on rework re-reviews (`ReviewIn.continuation` with prior reviewer history and delta diff): an execution that started before it existed sends `continuation: None` on replay."]
pub const PATCH_REVIEW_CONTINUITY: &str = "quickdev-v21-review-continuity";
pub const PATCH_MERGE_UP_TO_DATE: &str = "merge-v2-up-to-date";
pub const PATCH_MERGE_ROUND_SLOTS: &str = "merge-v3-round-slots";
pub const PATCH_MERGE_VERIFY_AGAIN: &str = "merge-v5-verify-again";
pub const PATCH_MERGE_UNMEASURED_ITEMS: &str = "merge-v6-unmeasured-items";
pub const PATCH_MERGE_SLOT_WAIT: &str = "merge-v7-slot-wait";
pub const SIGNAL_MERGE_REBASE_RESOLVED: &str = "rebase_resolved";
pub const MERGE_FIX_POLL_S: u64 = 60;
pub const MERGE_TICKET_WAIT_POLL_S: u64 = 300;
pub fn bot_branch(name: &str) -> String {
    format!("bot/{name}")
}
pub fn is_bot_branch(branch: &str) -> bool {
    branch.trim().trim_start_matches("refs/heads/").starts_with("bot/")
}
pub fn bot_name_of_branch(branch: &str) -> Option<&str> {
    branch
        .trim()
        .trim_start_matches("refs/heads/")
        .strip_prefix("bot/")
        .map(str::trim)
        .filter(|name| !name.is_empty())
}

pub fn ordinal(n: i64) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// How many times a task's round may be interrupted by infrastructure before the task waits
/// for a person ("interrupted three times"). The counter lives on the task row and stops
/// here; each automatic retry runs the round again as its next round.
pub const INTERRUPT_LIMIT: i64 = 3;
/// The signal the control plane sends a waiting workflow: `{decision, reason}`. The decision
/// is `approve`, `reject`, or (since the continue rule) `continue`.
pub const SIGNAL_DECIDE: &str = "decide";
/// How many rework rounds a review may ask for when the project file names no `rework_limit`.
pub const DEFAULT_REWORK_LIMIT: i64 = 5;
/// How long a command verification gets when the project file names no `timeout`.
pub const DEFAULT_VERIFY_TIMEOUT_S: u64 = 540;
pub const RUNTIME_HOST: &str = "host";
pub const RUNTIMES: &[&str] = &[RUNTIME_HOST];
pub const ROUND_SLOT_POLL_S: u64 = 2;
/// What the history says when the project declares no reviewer role.
pub const NO_REVIEWER_NOTE: &str = "no reviewer role; not reviewed";

pub(crate) const MEASURED_TREES_DIR: &str = "measured";

pub const STATES: [&str; 8] = ["pending", "running", "verifying", "awaiting_ruling", "rework", "landed", "closed", "queued"];

/// What a task in `awaiting_ruling` waits for, as the workflow's `state` query
/// (`waiting_for`) says it and the task view's `approval.waiting_for` reports it. The view's
/// word is read from the task's rows (`api::waiting_for`), with the run's own only where the
/// rows cannot say: an execution that began before the continue rule calls every wait an
/// approval one, and its stopped rounds are stopped rounds all the same (261203-cYsS).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WaitKind {
    /// The landing approval: a review found nothing blocking (or the project has no
    /// reviewer and asks for approval), and the person's `approve` lands the change. A wait
    /// after a landing failure is the same gate again.
    Approval,
    /// An agent or review round stopped (a stall, a failure, a blocked report; a budget, on a
    /// round that stopped before 261204): nothing is reviewed yet, and `continue` runs the
    /// next round from the kept worktree.
    Round,
    /// The rework limit is reached with a red verification or a blocking finding: `continue`
    /// runs one more rework round.
    Rework,
    /// A landing's rebase conflicted with main (261204-f1WE): the approved work is clean and
    /// reviewed, but it cannot land until the conflict is resolved. `continue` starts a
    /// resolution round on the approved work (or, after the shared allowance is spent, one
    /// more by hand); `approve` is refused because nothing can land through the conflict.
    Rebase,
}

impl WaitKind {
    pub const APPROVAL: &'static str = "approval";
    pub const ROUND: &'static str = "round";
    pub const REWORK: &'static str = "rework";
    pub const REBASE: &'static str = "rebase";

    pub fn as_str(self) -> &'static str {
        match self {
            WaitKind::Approval => Self::APPROVAL,
            WaitKind::Round => Self::ROUND,
            WaitKind::Rework => Self::REWORK,
            WaitKind::Rebase => Self::REBASE,
        }
    }

    pub fn parse(s: &str) -> Option<WaitKind> {
        match s {
            Self::APPROVAL => Some(WaitKind::Approval),
            Self::ROUND => Some(WaitKind::Round),
            Self::REWORK => Some(WaitKind::Rework),
            Self::REBASE => Some(WaitKind::Rebase),
            _ => None,
        }
    }

    /// The decisions that end this wait. `reject` ends every one; `approve` only the landing
    /// approval, `continue` only a stopped round, the limit, and a rebase conflict. A decision
    /// this wait does not take is dropped and the task keeps waiting: an approve that reached
    /// a stopped round (the API refuses it; a signal can still race a state change) lands
    /// nothing.
    pub fn accepts(self, decision: &str) -> bool {
        match self {
            WaitKind::Approval => matches!(decision, "approve" | "reject"),
            WaitKind::Round | WaitKind::Rework | WaitKind::Rebase => matches!(decision, "continue" | "reject"),
        }
    }

    /// A wait `continue` is the way on at.
    pub fn continues(self) -> bool {
        matches!(self, WaitKind::Round | WaitKind::Rework | WaitKind::Rebase)
    }
}

/// The class a landing's rebase conflict has of its own (261204-f1WE): not the agent's
/// failure and not infrastructure. It needs a round that resolves the conflict.
pub const CAUSE_REBASE: &str = "rebase";

/// Why a landing wait is up, as the state query's `cause` carries it: a round's own class,
/// or the one a landing has of its own (`rebase`). A reason without a class is `None`.
pub fn cause_word_of_reason(reason: &str) -> Option<String> {
    if let Some(cause) = cause_of_reason(reason) {
        return Some(cause.as_str().to_owned());
    }
    reason.lines().next().and_then(|first| first.strip_suffix(" (cause: rebase)")).map(|_| CAUSE_REBASE.to_owned())
}

/// What the task's workflow needs, resolved by the control plane at `POST /v1/tasks`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskInput {
    pub task: String,
    pub project: String,
    pub workspace: String,
    pub title: String,
    pub desc: String,
    pub spec_files: Vec<String>,
    /// (repo id, branch, mode, base_commit, host worktree path). `branch` is the branch the
    /// work lands on: the project's declared branch, or `bot/<name>` for a bot's task.
    pub repos: Vec<RepoTarget>,
    /// Repo id -> the project's declared branch. A bot task lands on `bot/<name>`, which is
    /// created from this branch when it does not exist yet (261204-xLfa).
    #[serde(default)]
    pub base_branches: BTreeMap<String, String>,
    /// Repo id -> the bot branch a merge ticket would fast-forward from, and the source tip
    /// the verifications ran on. Empty for tasks.
    #[serde(default)]
    pub merge_sources: BTreeMap<String, String>,
    #[serde(default)]
    pub merge_commits: BTreeMap<String, String>,
    /// (verification id, repo id or "*", run command; empty for a built-in tool)
    pub verifications: Vec<(String, String, String)>,
    /// Verification item id -> built-in tool (`builtin.no-secrets`, `builtin.frontmatter`,
    /// `builtin.ui-events`). Command items are not listed here.
    #[serde(default)]
    pub verification_tools: BTreeMap<String, String>,
    #[serde(default)]
    pub verification_timeouts: BTreeMap<String, u64>,
    #[serde(default)]
    pub verification_runtimes: BTreeMap<String, String>,
    /// History location as the close activity needs it: `local` dir, or `knowledge` repo dir + sub dir.
    pub history: Value,
    pub run_dir: String,
    /// The approval the workflow waits for (`"landing"`), from the project file's
    /// `approve`; absent when the workflow needs no approval.
    #[serde(default)]
    pub approve: Option<String>,
    /// The role the task runs as (`developer`), and the model, prompt text and permission
    /// resolved from that role at creation. `model` already includes `model_overrides`.
    #[serde(default = "default_task_role")]
    pub role: String,
    #[serde(default)]
    pub role_prompt: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub fallback: Vec<String>,
    /// The thinking level the developer role's model is pinned to (`medium` when none).
    #[serde(default = "default_thinking_c")]
    pub thinking: String,
    #[serde(default = "default_permission_c")]
    pub permission: String,
    /// The project's `reviewer` role, resolved at task creation. Absent: the project declares
    /// no reviewer, so quickdev skips the review step and says so in the history.
    #[serde(default)]
    pub reviewer: Option<ReviewerRole>,
    /// The workflow's `rework_limit`, resolved at task creation.
    #[serde(default = "default_rework_limit")]
    pub rework_limit: i64,
    /// The workflow's `review_timeout`, resolved at task creation: an explicit wall-clock
    /// limit in seconds. Absent means no wall-clock limit; the review is stopped by its stall
    /// detector instead. Its cost thresholds are notice points (261204), not ceilings.
    #[serde(default)]
    pub review_timeout: Option<u64>,
    /// The workflow's `review_stall_s` / `review_token_budget` / `review_turn_budget`. The
    /// two budgets are the review's NOTICE POINTS (261204): a review that passes one records
    /// one notice line and runs on; a review is never failed for its cost.
    #[serde(default = "default_review_stall_s")]
    pub review_stall_s: u64,
    #[serde(default = "default_review_token_budget")]
    pub review_token_budget: u64,
    #[serde(default = "default_review_turn_budget")]
    pub review_turn_budget: u64,
    /// The workflow's `agent_timeout`, resolved at task creation: an explicit wall-clock
    /// limit in seconds. Absent means no wall-clock limit; the developer round is stopped by
    /// its stall detector instead. Its cost thresholds are notice points (261204).
    #[serde(default)]
    pub agent_timeout: Option<u64>,
    /// The workflow's `agent_stall_s` / `agent_token_budget` / `agent_turn_budget`. The two
    /// budgets are the round's NOTICE POINTS (261204): a round that passes one records one
    /// notice line and runs on; nothing stops, fails or waits for a person on them.
    #[serde(default = "default_agent_stall_s")]
    pub agent_stall_s: u64,
    #[serde(default = "default_agent_token_budget")]
    pub agent_token_budget: u64,
    #[serde(default = "default_agent_turn_budget")]
    pub agent_turn_budget: u64,
    /// Set by the workflow when it skipped the review because the project has no reviewer:
    /// carried into the close and the history.
    #[serde(default)]
    pub review_note: Option<String>,
    #[serde(default)]
    pub reattach: Option<Reattach>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reattach {
    pub report: AgentOut,
    #[serde(default)]
    pub approved: bool,
    #[serde(default)]
    pub line: String,
}

/// The permission a task runs under when the project file names none: the agent runtime's
/// `AgentIn` default, which the runtime's crate declares; a task input carries a resolved
/// role, so this is only the replay of an input from before the field existed.
fn default_permission_c() -> String {
    default_permission()
}

fn default_thinking_c() -> String {
    sandbar_agent::model::DEFAULT_THINKING.to_owned()
}

fn default_rework_limit() -> i64 {
    DEFAULT_REWORK_LIMIT
}


/// The workflow parameter, with the project file's value or the default.
pub fn rework_limit(def: &crate::project::WorkflowDef) -> i64 {
    def.rework_limit.unwrap_or(DEFAULT_REWORK_LIMIT)
}

/// The review's explicit wall-clock limit, if the project file names one.
pub fn review_timeout(def: &crate::project::WorkflowDef) -> Option<u64> {
    def.review_timeout
}

/// The review's stall window, with the project file's value or the default.
pub fn review_stall_s(def: &crate::project::WorkflowDef) -> u64 {
    def.review_stall_s.unwrap_or(DEFAULT_REVIEW_STALL_S)
}

/// The review's input-token ceiling, with the project file's value or the default.
pub fn review_token_budget(def: &crate::project::WorkflowDef) -> u64 {
    def.review_token_budget.unwrap_or(DEFAULT_REVIEW_TOKEN_BUDGET)
}

/// The review's turn ceiling, with the project file's value or the default.
pub fn review_turn_budget(def: &crate::project::WorkflowDef) -> u64 {
    def.review_turn_budget.unwrap_or(DEFAULT_REVIEW_TURN_BUDGET)
}

/// The developer round's explicit wall-clock limit, if the project file names one.
pub fn agent_timeout(def: &crate::project::WorkflowDef) -> Option<u64> {
    def.agent_timeout
}

/// The developer round's stall window, with the project file's value or the default.
pub fn agent_stall_s(def: &crate::project::WorkflowDef) -> u64 {
    def.agent_stall_s.unwrap_or(DEFAULT_AGENT_STALL_S)
}

/// The developer round's input-token ceiling, with the project file's value or the default.
pub fn agent_token_budget(def: &crate::project::WorkflowDef) -> u64 {
    def.agent_token_budget.unwrap_or(DEFAULT_AGENT_TOKEN_BUDGET)
}

/// The developer round's turn ceiling, with the project file's value or the default.
pub fn agent_turn_budget(def: &crate::project::WorkflowDef) -> u64 {
    def.agent_turn_budget.unwrap_or(DEFAULT_AGENT_TURN_BUDGET)
}


/// A role resolved for the review step: its prompt text, model, permission and agent.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct ReviewerRole {
    pub id: String,
    #[serde(default)]
    pub prompt: String,
    pub model: String,
    #[serde(default)]
    pub fallback: Vec<String>,
    /// The thinking level the reviewer role's model is pinned to (`medium` when none).
    #[serde(default = "default_thinking_c")]
    pub thinking: String,
    pub permission: String,
    pub agent: String,
}

fn default_task_role() -> String {
    crate::roles::TASK_ROLE.to_owned()
}


/// What a person decided while the task waited (the `decide` signal).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Decision {
    /// approve (lands; only after a review with no blocking finding) | continue (the next
    /// round of a stopped round, or one more rework round; nothing lands) | reject
    pub decision: String,
    /// Why, when rejected. Goes on the task and in the history as the cancel reason.
    #[serde(default)]
    pub reason: Option<String>,
    /// Who decided: the actor (`nightwatch` for a bot, `host` for a person; older rows say
    /// `cli`, `ui` or `api`). Absent on decisions made before this was recorded.
    #[serde(default)]
    pub actor: Option<String>,
}

/// `GET /v1/tasks/{id}` → `approval`: what the reviewer needs in order to decide.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalView {
    /// The task's workflow declares an approval point.
    pub required: bool,
    /// The task is waiting for the decision right now.
    pub waiting: bool,
    /// What the wait is for, while the task waits: `approval` (a clean review waits; approve
    /// lands), `round` (a round stopped; continue runs the next round), `rework` (the rework
    /// limit; continue runs one more round), or `rebase` (a landing's rebase conflicted;
    /// continue starts the resolution round, approve cannot land through it). Read from the
    /// task's rows, so it is said for every wait, on an execution that started before the
    /// continue rule too; absent when the task is not waiting.
    #[serde(default)]
    pub waiting_for: Option<String>,
    /// Why the round that waits here stopped, while a stopped round waits (261203-cYsS):
    /// `infrastructure` with the provider's reset time when its usage limit stopped the
    /// round, else `agent`. Absent at every other wait and when nothing waits.
    #[serde(default)]
    pub stop: Option<StopCause>,
    /// Why the task is waiting again (a conflict, red checks after a rebase, or a landing
    /// failure), when it is not the first wait.
    #[serde(default)]
    pub reason: Option<String>,
    /// The commit the change was rebased onto, after a clean rebase.
    #[serde(default)]
    pub rebased_onto: Option<String>,
    /// Who decided: the actor (`nightwatch` for a bot, `host` for a person). Absent on an old
    /// decision or one made by a test helper.
    #[serde(default)]
    pub actor: Option<String>,
    /// approve | continue | reject | cancel, when a person has decided (the latest on the
    /// task's rows).
    #[serde(default)]
    pub decision: Option<String>,
    /// One per changed worktree.
    pub changes: Vec<ChangeSummary>,
    /// `{id, repo, status}` of every verification item that ran, in order.
    pub verifications: Vec<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangeSummary {
    pub repo: String,
    pub branch: String,
    pub base_commit: String,
    pub commit: String,
    pub files: Vec<FileChange>,
    pub additions: u64,
    pub deletions: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    pub additions: u64,
    pub deletions: u64,
}

/// Workflow result: how the run ended, in plain words.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunResult {
    /// completed | canceled
    pub close_state: String,
    pub reason: Option<String>,
    /// (repo, landed commit)
    pub landed: Vec<(String, String)>,
    /// Why the close closed the task without writing its history. The task is closed; the
    /// workflow does not end as a success (the history is the one thing a close can lose).
    #[serde(default)]
    pub history_error: Option<String>,
}

// ---- activities -------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentOut {
    /// done | failed | blocked. A `budget` status comes only from a round that stopped before
    /// 261204 (the cost thresholds are notice points now); the workflow still reads it.
    pub status: String,
    pub commit: Option<String>,
    pub report: Value,
    pub session: String,
    /// Gateway token id bound to this task (to read usage and revoke later).
    pub token_id: String,
    pub activity_id: i64,
    /// The round this run recorded (1 for the first, then one per rework round).
    #[serde(default)]
    pub round: i64,
    #[serde(default)]
    pub rework: bool,
}

/// Why a round (an agent's or a review's) stopped, as the control plane classifies it from
/// the round's own words (261203-cYsS, 261203): its class, and — when the model provider's
/// usage limit is what stopped it — when the provider says the limit resets. Recorded on the
/// round's row, said in the reason the task waits on, and put on the task view while a
/// stopped round waits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StopCause {
    /// `infrastructure` when something under the round gave way: the control plane restarted
    /// while the round ran, the connection to the model broke, the model provider's usage limit
    /// (the provider's quota, not the agent's doing). `agent` for the round's own failure;
    /// `stall` for the stall detector, and `budget` for the round's own wall clock (and for the
    /// token/turn ceiling rounds had before 261204, whose rows still classify).
    pub class: RoundCause,
    /// When the provider says its limit resets, as the provider wrote it (on its own clock).
    /// Absent when the message names no time.
    #[serde(default)]
    pub reset_at: Option<String>,
    /// The provider's usage limit (its 429) is what stopped the round: said in the note.
    /// Not a field of the view: the class and the time say it there.
    #[serde(skip)]
    pub quota: bool,
}

impl StopCause {
    /// An ordinary stop: the round's own doing (a failure, a blocked report).
    pub fn agent() -> Self {
        Self { class: RoundCause::Agent, reset_at: None, quota: false }
    }

    /// Infrastructure: something under the round gave way (a lost heartbeat, a dead worker,
    /// the provider's quota). No reset time is part of the class itself.
    pub fn infrastructure() -> Self {
        Self { class: RoundCause::Infrastructure, reset_at: None, quota: false }
    }

    pub fn is_infrastructure(&self) -> bool {
        self.class.is_infrastructure()
    }

    /// What a stopped round's reason says of a provider's usage limit, in parentheses after
    /// the status: `(infrastructure: the model provider's usage limit, which resets at …)`.
    /// `None` for every other stop, whose reason says what it was in its own words (and its
    /// class as the line's last field).
    pub fn note(&self) -> Option<String> {
        if !self.quota {
            return None;
        }
        Some(match &self.reset_at {
            Some(at) => format!("infrastructure: the model provider's usage limit, which resets at {at}"),
            None => "infrastructure: the model provider's usage limit".to_owned(),
        })
    }

    /// `reason` with the note after the status it names: `run_agent ended with status
    /// "failed" (infrastructure: …): agent: http error 429: …`. A reason of another shape
    /// (a stall's, a budget's, a timeout's) is returned as it is: none of them is a provider's.
    pub fn noted(&self, status: &str, reason: &str) -> String {
        let Some(note) = self.note() else { return reason.to_owned() };
        let head = format!("ended with status \"{status}\"");
        match reason.find(&head) {
            Some(at) => format!("{}{head} ({note}){}", &reason[..at], &reason[at + head.len()..]),
            None => reason.to_owned(),
        }
    }
}

/// The interval at which the control plane's heartbeat task sends an activity heartbeat.
/// It must be well inside [`HEARTBEAT_TIMEOUT_S`], which Temporal enforces.
pub const HEARTBEAT_INTERVAL_S: u64 = 10;

/// The activity's heartbeat timeout, as `agent_options_for`/`review_options_for` set it: a
/// dead control plane is noticed after this long without a beat, and a live one must send
/// several beats inside it.
pub const HEARTBEAT_TIMEOUT_S: u64 = 60;

/// The round's progress, as carried on the activity heartbeat. A heartbeat timeout hands the
/// last payload back to the workflow (`TimeoutError::last_heartbeat_details`), so the reason
/// can name the step the heartbeat was lost at.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeartbeatProgress {
    pub state: String,
    /// The round's model turn, 1-based.
    pub step: i64,
}

/// The step a typed heartbeat timeout carries, when the worker's last heartbeat payload is
/// available. `None` for any other failure (or a heartbeat that never sent a payload).
pub fn heartbeat_lost_step(e: &temporalio_sdk::ActivityExecutionError) -> Option<i64> {
    let timeout = e.as_timeout()?;
    if timeout.timeout_type() != temporalio_sdk::TimeoutType::Heartbeat {
        return None;
    }
    timeout
        .last_heartbeat_details::<HeartbeatProgress>()
        .ok()
        .flatten()
        .map(|p| p.step)
}

/// The reason line a lost heartbeat carries. It is infrastructure (the control plane lost its
/// heartbeat, not the agent's model call), so the round resumes by itself.
pub fn heartbeat_lost_reason(step: Option<i64>) -> String {
    match step {
        Some(n) => format!("heartbeat lost at step {n}; resuming"),
        None => "heartbeat lost; resuming".to_owned(),
    }
}

/// Classify why a round stopped from its status and its report — the one classification the
/// control plane makes. The class is the one the runtime wrote on the report where its branch
/// knew it (`cause`, see `sandbar_agent::types::RoundCause`); else the status says it (a
/// budget, a blocked report, a round that ended `done`); else it is read from the words by the
/// same `round_cause` table the runtime uses (a stall, the round's own wall clock, an
/// interrupted SSE body, a reset connection, a gateway's 5xx, a lost heartbeat, a provider's
/// 429). A provider's HTTP 429 (its usage or rate limit, its quota) is `infrastructure` and
/// carries the reset time the message names.
///
/// The 429 of 261204 (`agent: http error 429: {"error":{"code":"1308","message":"Usage
/// limit reached for 5 hour. Your limit will reset at 2026-12-04 06:26:18"}}`) read as the
/// agent's failure: the task looked like one whose agent had failed, and the person had no
/// word that the provider's quota, with its reset time, was what stopped the round.
pub fn stop_cause(status: &str, report: &Value) -> StopCause {
    let class = round_cause_of(status, report);
    // The provider's quota is read from all the round's words, as the provider wrote them.
    let text = ["error", "summary", "wait_reason"]
        .iter()
        .filter_map(|k| report.get(*k).and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join(" ");
    if class.is_infrastructure() && provider_quota(&text) {
        return StopCause { class, reset_at: reset_time(&text), quota: true };
    }
    StopCause { class, reset_at: None, quota: false }
}

/// The class of a round's end from what the round handed back: the class the runtime wrote
/// (`cause`), else the status, else the words (the reason it was stopped with, else its
/// error, else its summary).
pub fn round_cause_of(status: &str, report: &Value) -> RoundCause {
    if let Some(cause) = report.get("cause").and_then(Value::as_str).and_then(RoundCause::parse) {
        return cause;
    }
    match status {
        "budget" => RoundCause::Budget,
        // A report the agent or the reviewer wrote itself (blocked) is the round's own end.
        "blocked" | "done" => RoundCause::Agent,
        _ => round_cause(&report_words(report)),
    }
}

/// The words of a round's end: the reason it was stopped with, else its error, else its
/// summary; empty when the round said nothing.
pub fn report_words(report: &Value) -> String {
    for key in ["wait_reason", "error", "summary"] {
        if let Some(w) = report.get(key).and_then(Value::as_str).map(str::trim).filter(|w| !w.is_empty()) {
            return w.to_owned();
        }
    }
    String::new()
}

/// The words of a round that stopped, with the open questions it left: [`report_words`], then
/// `Open questions:` and one `- ` line per question — the layout the front-end reads
/// (`ui/core`'s `agent_wait`) and the task history writes. A blocked round stops to ask a
/// person something, so its questions are part of its reason: a reason of the summary alone
/// showed "Needs a decision." and hid the decision (261204-VgX7). A report with questions but
/// no words stays empty, so the caller falls back to the sentence the workflow wrote for the
/// wait.
pub fn report_words_with_questions(report: &Value) -> String {
    let mut words = report_words(report);
    let questions: Vec<&str> = report
        .get("open_questions")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::trim).filter(|q| !q.is_empty()).collect())
        .unwrap_or_default();
    if !words.is_empty() && !questions.is_empty() {
        words.push_str("\nOpen questions:");
        for q in questions {
            words.push_str(&format!("\n- {q}"));
        }
    }
    words
}

/// The sentence a stopped agent round waits on when its status is `failed`: "this round did
/// not finish: …". It says the round itself did not finish, so it never inherits the words
/// of an earlier round (261204).
pub fn round_did_not_finish(reason: &str) -> String {
    format!("this round did not finish: {}", reason.trim())
}

/// The sentence a review that did not end `done` waits on: "the review did not finish: …".
/// A round that judged nothing never borrows an earlier review's blocking sentence.
pub fn review_did_not_finish(reason: &str) -> String {
    format!("the review did not finish: {}", reason.trim())
}

#[cfg(test)]
mod stop_cause_tests {
    use super::*;

    /// The provider's answer of 261204, as the agent's report carried it (rytB, WEA3, 7kSH,
    /// p6xS): the round's status is `failed`, and the words are the provider's quota.
    const QUOTA_429: &str = r#"agent: http error 429: {"error":{"code":"1308","message":"Usage limit reached for 5 hour. Your limit will reset at 2026-12-04 06:26:18"}}"#;

    #[test]
    fn the_429_usage_limit_is_infrastructure_and_carries_the_reset_time() {
        let cause = stop_cause("failed", &serde_json::json!({"error": QUOTA_429}));
        assert_eq!(cause, StopCause { class: RoundCause::Infrastructure, reset_at: Some("2026-12-04 06:26:18".into()), quota: true });
        assert!(cause.is_infrastructure());
        assert_eq!(cause.note().as_deref(), Some("infrastructure: the model provider's usage limit, which resets at 2026-12-04 06:26:18"));
        assert_eq!(
            cause.noted("failed", "run_agent ended with status \"failed\": agent: http error 429: …"),
            "run_agent ended with status \"failed\" (infrastructure: the model provider's usage limit, which resets at 2026-12-04 06:26:18): agent: http error 429: …"
        );
        // As JSON, on the task view: the class as a word, the time, and nothing else.
        assert_eq!(serde_json::to_value(&cause).unwrap(), serde_json::json!({"class": "infrastructure", "reset_at": "2026-12-04 06:26:18"}));
        // The class the runtime wrote says the same: it is read first, and the words add the time.
        let cause = stop_cause("failed", &serde_json::json!({"error": QUOTA_429, "cause": "infrastructure"}));
        assert_eq!((cause.class, cause.reset_at.as_deref()), (RoundCause::Infrastructure, Some("2026-12-04 06:26:18")));
        // A row's result from before (the class as the control plane recorded it) reads back.
        assert_eq!(round_cause_of("failed", &serde_json::json!({"error": "container died", "cause": "infrastructure"})), RoundCause::Infrastructure);
    }

    #[test]
    fn a_provider_quota_without_a_time_is_infrastructure_without_one() {
        let cause = stop_cause("failed", &serde_json::json!({"summary": "review: http error 429: {\"error\":{\"message\":\"Rate limit exceeded\"}}"}));
        assert_eq!(cause, StopCause { class: RoundCause::Infrastructure, reset_at: None, quota: true }, "the reviewer's round is classified by the same words");
        assert_eq!(cause.note().as_deref(), Some("infrastructure: the model provider's usage limit"));
        let cause = stop_cause("failed", &serde_json::json!({"error": "HTTP 429 Too Many Requests"}));
        assert!(cause.is_infrastructure() && cause.quota, "too many requests is a quota too");
        // Other spellings of the time.
        let cause = stop_cause("failed", &serde_json::json!({"error": "429 quota: resets at 2026-12-04T06:26:18Z."}));
        assert_eq!(cause.reset_at.as_deref(), Some("2026-12-04T06:26:18Z"));
        let cause = stop_cause("failed", &serde_json::json!({"error": "429 rate limit; reset_at=03:00 UTC; retry then"}));
        assert_eq!(cause.reset_at.as_deref(), Some("03:00 UTC"));
    }

    #[test]
    fn every_other_stop_is_the_rounds_own_and_a_done_round_has_no_cause() {
        for (status, report) in [
            ("failed", serde_json::json!({"error": "container died"})),
            ("failed", serde_json::json!({"wait_reason": sandbar_agent::types::stall_reason(300)})),
            // A row a round that stopped at its cost ceiling stored before 261204: history,
            // still read and still classified.
            ("budget", serde_json::json!({"wait_reason": sandbar_agent::types::agent_budget_reason(50_000_001, 12)})),
            ("blocked", serde_json::json!({"summary": "Needs a decision.", "open_questions": ["Truncate or wrap?"]})),
            // A number that happens to contain 429 is not a provider's answer.
            ("failed", serde_json::json!({"error": "the run used 1429 tokens over its limit reached"})),
            ("failed", serde_json::json!({"error": "agent: http error 401: token is unknown, revoked or expired"})),
        ] {
            let cause = stop_cause(status, &report);
            assert!(!cause.is_infrastructure() && !cause.quota && cause.reset_at.is_none(), "{status}: {report}");
            assert!(cause.note().is_none(), "{status}: nothing is added to its reason");
            let reason = agent_report_reason(status, &report);
            assert_eq!(cause.noted(status, &reason), reason, "the reason stays as it was");
        }
        assert_eq!(stop_cause("done", &serde_json::json!({"error": QUOTA_429})), StopCause::agent(), "a round that ended done stopped for nothing");
        assert_eq!(stop_cause("failed", &Value::Null), StopCause::agent(), "no report, no provider's words");
        // The other two classes of the round's own limits, read from the status or the words.
        assert_eq!(stop_cause("budget", &serde_json::json!({})).class, RoundCause::Budget);
        assert_eq!(stop_cause("failed", &serde_json::json!({"wait_reason": sandbar_agent::types::stall_reason(300)})).class, RoundCause::Stall);
        // 261204: a round that passed its cost thresholds ends with its own status and none of
        // the stop classes. The thresholds are notice points; the stored budget row above is
        // the only thing left that says `budget`.
        let notice = sandbar_agent::types::cost_notice("round", 52_100_000, 214, 50_000_000, 300).expect("the round's one notice line");
        let ran_on = serde_json::json!({"summary": "ran past the notice threshold", "notice": notice});
        assert_eq!(stop_cause("done", &ran_on), StopCause::agent(), "a done round past its thresholds did not stop");
        assert_eq!(round_cause_of("done", &ran_on), RoundCause::Agent, "and it carries no budget class");
        assert_eq!(agent_report_reason("done", &ran_on), agent_report_reason("done", &serde_json::json!({"summary": "ran past the notice threshold"})), "the notice key is not part of the reason a person reads");
    }

    /// Each class maps from what a failed round said, with the words an interruption of
    /// 261203 had: an interrupted SSE body, a reset connection, a gateway's 5xx, the serve
    /// process changed.
    #[test]
    fn each_class_maps_from_the_words_of_a_failed_round() {
        for (status, report, class) in [
            ("failed", serde_json::json!({"error": "agent: sse error: interrupted"}), RoundCause::Infrastructure),
            ("failed", serde_json::json!({"error": "agent: sse error: interrupted sse body: connection closed"}), RoundCause::Infrastructure),
            ("failed", serde_json::json!({"summary": "interrupted: the control plane restarted while the round ran (the serve process changed)"}), RoundCause::Infrastructure),
            // A gateway's 5xx is its own failure; it is not the provider's quota, so no time.
            ("failed", serde_json::json!({"error": "http error 500: the provider's limit reached internally"}), RoundCause::Infrastructure),
            ("failed", serde_json::json!({"error": "agent: task 7 panicked with message \"index out of bounds\""}), RoundCause::Agent),
            ("failed", serde_json::json!({"summary": "The agent ended without a valid final_report."}), RoundCause::Agent),
            ("blocked", serde_json::json!({"summary": "Needs a decision."}), RoundCause::Agent),
            // A stored row of a round that stopped at its cost ceiling before 261204.
            ("budget", serde_json::json!({"wait_reason": sandbar_agent::types::agent_budget_reason(50_000_001, 12)}), RoundCause::Budget),
            ("failed", serde_json::json!({"wait_reason": sandbar_agent::types::stall_reason(300)}), RoundCause::Stall),
        ] {
            assert_eq!(stop_cause(status, &report).class, class, "{status}: {report}");
            assert_eq!(stop_cause(status, &report), StopCause { class, reset_at: None, quota: false }, "{status}: {report}");
        }
        // The class the runtime wrote wins over the words of a report the agent wrote itself.
        assert_eq!(stop_cause("blocked", &serde_json::json!({"summary": "the sse error: interrupted made me stop and ask", "cause": "agent"})).class, RoundCause::Agent);
        // 261204: the words a round writes when it passes a threshold are a notice, not a
        // stop: they classify as the round's own end only because it ended, never as a budget.
        let notice = sandbar_agent::types::cost_notice("review", 12_000_000, 30, 10_000_000, 300).expect("the review's one notice line");
        assert_eq!(stop_cause("failed", &serde_json::json!({"wait_reason": notice})).class, RoundCause::Agent, "a notice is not a budget stop, nor any other");
    }

    fn agent_report_reason(status: &str, report: &Value) -> String {
        report.get("wait_reason").and_then(Value::as_str).map(str::to_owned).unwrap_or_else(|| format!("run_agent ended with status \"{status}\": {}", report.get("error").and_then(Value::as_str).unwrap_or("")))
    }

    /// The incident's two messages map to the same class through the one classification:
    /// a lost heartbeat is infrastructure, so the round resumes by itself, and the reason
    /// names the step when the typed payload has it.
    #[test]
    fn the_two_heartbeat_messages_are_infrastructure() {
        for text in [
            "activity Heartbeat timeout",
            "run_agent timed out (the worker died or lost its heartbeat)",
            "the worker lost the heartbeat",
            // The class the runtime writes for the same loss, and a review's.
            "heartbeat lost at step 7; resuming",
            "review activity failed: Activity task timed out",
        ] {
            assert_eq!(round_cause(text), RoundCause::Infrastructure, "{text}");
            assert_eq!(stop_cause("failed", &serde_json::json!({"error": text})).class, RoundCause::Infrastructure, "{text}");
        }
        assert_eq!(heartbeat_lost_reason(Some(7)), "heartbeat lost at step 7; resuming");
        assert_eq!(heartbeat_lost_reason(None), "heartbeat lost; resuming");
        assert!(StopCause::infrastructure().is_infrastructure());
        assert_eq!(StopCause::infrastructure().class, RoundCause::Infrastructure);
        // A lost heartbeat is not the provider's quota: no reset time is added.
        assert!(stop_cause("failed", &serde_json::json!({"error": "activity Heartbeat timeout"})).note().is_none());
    }
}

/// The task is resuming a round an infrastructure interruption stopped: which attempt of
/// the task's allowance is running. On the workflow's state and on the task view.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Resuming {
    /// The attempt now running: 2 for the first automatic retry, 3 for the second.
    pub attempt: i64,
    /// The task's allowance ([`INTERRUPT_LIMIT`]).
    pub limit: i64,
}

/// A round was interrupted by infrastructure: say so on the round's own row and step the
/// task's counter. Sent by the workflow once per interrupted round (agent or review).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InterruptedIn {
    pub task: String,
    /// `agent` or `review`.
    pub kind: String,
    /// The round that was interrupted.
    pub round: i64,
    /// What the round said (or what the workflow says of the activity's failure).
    pub reason: String,
    /// The class of the interruption, as the workflow classified it.
    pub cause: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InterruptedOut {
    /// The task's counter after this interruption (it stops at the limit).
    pub count: i64,
    /// The allowance: when `count` reaches it, the task waits for a person.
    pub limit: i64,
    /// The row of the round that was interrupted.
    pub activity_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MergeTicketWaitIn {
    pub task: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MergeTicketWaitOut {
    pub tickets: Vec<String>,
    pub branch: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RoundSlotIn {
    pub task: String,
    pub round: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SlotQueueIn {
    pub task: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SlotReleaseIn {
    pub task: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RoundSlotOut {
    pub started: bool,
    pub waited: bool,
    pub running: i64,
    pub max: i64,
    pub reason: String,
    #[serde(default)]
    pub place: i64,
    #[serde(default)]
    pub since: Option<String>,
}

/// A landing's rebase conflicted, and what the task's shared allowance says about resolving
/// it (261204-f1WE). The counter is the one infrastructure resumes also use: `used` is how
/// many automatic resolutions/interruptions the task had before this conflict.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RebaseConflictOut {
    /// The allowance used before this conflict. Below `limit`, this conflict starts an
    /// automatic resolution round; at the limit the task waits for a person.
    pub used: i64,
    /// The shared allowance ([`INTERRUPT_LIMIT`]).
    pub limit: i64,
    /// The rebase row that conflicted.
    pub activity_id: Option<i64>,
}
/// Keep a non-done agent's uncommitted work before anything else happens: commit it on the
/// task's kept branch, or write a patch when that would disturb the worktree.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreserveWipIn {
    pub task: String,
    pub repos: Vec<RepoTarget>,
    pub run_dir: String,
    /// The agent status (blocked, failed), or the close state when a person rejects/cancels.
    pub status: String,
    /// The report summary (or the close reason) used in the WIP commit subject.
    pub summary: String,
    /// The agent's report, recorded on its row with the WIP path.
    #[serde(default)]
    pub report: Value,
    /// The agent activity row, when the work belongs to one.
    #[serde(default)]
    pub agent_activity: Option<i64>,
}

/// One repository's kept uncommitted work: a branch commit, or a patch file, never both.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WipKept {
    pub repo: String,
    pub branch: String,
    #[serde(default)]
    pub commit: Option<String>,
    #[serde(default)]
    pub patch: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PreserveWipOut {
    pub kept: Vec<WipKept>,
    /// Repositories whose work could neither be committed nor written as a patch.
    #[serde(default)]
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifyIn {
    pub task: String,
    pub item: String,
    pub repo: RepoTarget,
    pub commit: String,
    /// A shell command for an ordinary verification; empty for a built-in tool.
    pub command: String,
    /// The built-in tool to run in this process, when this row is one.
    #[serde(default)]
    pub tool: Option<String>,
    /// The task workspace, for the project file and the history location.
    #[serde(default)]
    pub workspace: String,
    /// Seconds this verification may take: the project's `timeout` for a command item,
    /// else the default (which is also the short budget a built-in tool keeps).
    #[serde(default = "default_verify_timeout")]
    pub timeout_s: u64,
    #[serde(default = "default_verify_runtime")]
    pub runtime: String,
    pub run_dir: String,
}

fn default_verify_timeout() -> u64 {
    DEFAULT_VERIFY_TIMEOUT_S
}

fn default_verify_runtime() -> String {
    RUNTIME_HOST.to_owned()
}

/// Rebase one changed worktree onto its landing branch's current tip, when the branch has
/// moved. Host-side git only (no container): the workflow calls this after approval, before
/// any re-verification and before land.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RebaseIn {
    pub task: String,
    pub repo: RepoTarget,
    /// The commit the person approved (the worktree's current HEAD).
    pub commit: String,
    /// The project's declared branch, from which a missing landing branch (`bot/<name>`) is
    /// created after the rebase. Absent on an execution replayed from before it existed.
    #[serde(default)]
    pub base_branch: Option<String>,
    /// Which landing attempt this is (261204-f1WE): the row carries it so the shared
    /// resolution allowance counts each conflict once and a retried activity stays
    /// idempotent. Absent on an execution replayed from before it existed (round 1).
    #[serde(default)]
    pub round: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RebaseOut {
    /// up-to-date | rebased | conflict
    pub outcome: String,
    pub repo: String,
    pub branch: String,
    /// The commit before the rebase (what the person approved).
    pub old_commit: String,
    /// The rebased commit, when the rebase was clean.
    pub new_commit: Option<String>,
    /// The branch tip the change was rebased onto.
    pub onto: String,
    /// Its tree, so the workflow can key verification receipts on it.
    pub tree: Option<String>,
    /// The files that conflicted; empty unless `outcome` is conflict.
    pub conflicts: Vec<String>,
    /// A person-readable reason, on conflict or failure.
    pub reason: Option<String>,
    #[serde(default)]
    pub round_commit: Option<String>,
    #[serde(default)]
    pub worktree_commit: Option<String>,
    #[serde(default)]
    pub checks_stand: bool,
    pub activity_id: i64,
}

/// Which worktrees changed since the agent step: a worktree is changed when its HEAD
/// commit differs from its recorded base_commit.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangedIn {
    pub task: String,
    pub repos: Vec<RepoTarget>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangedOut {
    /// repo id -> HEAD commit, for every worktree whose HEAD is not its base_commit.
    pub changed: BTreeMap<String, String>,
    /// repo id -> tree of that HEAD commit (what a verification receipt and the landing
    /// precondition are keyed on).
    pub trees: BTreeMap<String, String>,
    #[serde(default)]
    pub repos: Vec<RepoTarget>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifyOut {
    pub receipt: Value,
    pub activity_id: i64,
    /// How long the item took, as the activity row measured it.
    #[serde(default)]
    pub elapsed_s: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LandIn {
    pub task: String,
    pub repo: RepoTarget,
    /// The agent's commit (the workflow holds the green receipt for its tree).
    pub commit: String,
    pub summary: std::collections::BTreeMap<String, String>,
    /// The green receipt, in memory from this run. Cross-checked against the activity
    /// table; `land` trusts the table, never this argument alone.
    pub receipt: Value,
    pub verifications: Vec<String>,
    pub run_dir: String,
    #[serde(default)]
    pub reds: Vec<String>,
    #[serde(default)]
    pub round_commit: Option<String>,
    #[serde(default)]
    pub worktree_commit: Option<String>,
    #[serde(default)]
    pub earned_on: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LandOut {
    pub receipt: Value,
    pub landed: Value,
    pub activity_id: i64,
    /// `green` for a landing this attempt performed, `already-landed` when the branch already
    /// carried this task's commit (a retry after the control plane died mid-landing). The
    /// workflow treats both the same: the repository is landed and the task closes completed.
    #[serde(default)]
    pub outcome: String,
    /// The branch tip the landing moved `<branch>` from, as the land step reported it. The
    /// main checkout's stale shape is exactly the tree of THIS commit, not the landed
    /// commit's parent (a task may land several commits). Absent only for a root landing;
    /// the refresh then falls back to the reflog, the first parent, or the task's base commit.
    #[serde(default)]
    pub previous_tip: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloseIn {
    pub task: String,
    pub project: String,
    pub workspace: String,
    pub title: String,
    pub desc: String,
    pub spec_files: Vec<String>,
    /// completed | canceled
    pub close_state: String,
    pub reason: Option<String>,
    pub landed: Vec<(String, String)>,
    pub history: Value,
    pub token_ids: Vec<String>,
    pub rounds: i64,
    /// The task ran no checks (the `land-only` workflow): the history says so in so many words.
    #[serde(default)]
    pub no_checks: bool,
    /// Who cancelled the task (cli | ui | api), on a close the control plane performs.
    #[serde(default)]
    pub actor: Option<String>,
    /// What the workflow says about the review: the no-reviewer sentence when it skipped,
    /// absent when the review ran or never was reached.
    #[serde(default)]
    pub review_note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloseOut {
    /// completed | canceled: the state actually recorded
    pub close_state: String,
    pub reason: Option<String>,
    pub history_path: String,
    pub history_committed: Option<String>,
    pub history_skipped: Option<String>,
    /// The history could not be written (the task is closed): the reason, surfaced on the
    /// close row, the event and `GET /v1/tasks/{id}`, and never a run's success.
    #[serde(default)]
    pub history_error: Option<String>,
    pub tokens_revoked: Vec<String>,
}

// ---- merge tickets --------------------------------------------------------

/// One repository a merge ticket would fast-forward: `source` (the bot branch) onto
/// `target` (the project's declared branch).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergeRepo {
    pub id: String,
    pub mode: String,
    pub target: String,
    pub source: String,
    /// The source tip the ticket was opened for and the verifications ran on.
    pub commit: String,
    pub worktree: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergeIn {
    pub task: String,
    pub repos: Vec<MergeRepo>,
    pub run_dir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergeOut {
    /// merged | not-fast-forward | error
    pub outcome: String,
    /// (repo id, the source commit the target now points at)
    pub moved: Vec<(String, String)>,
    pub reason: Option<String>,
    pub activity_id: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RebaseResolved {
    pub outcome: String,
    pub repos: Vec<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergeFixIn {
    pub ticket: String,
    pub fix_no: i64,
    pub project: String,
    pub owner: String,
    pub branch: String,
    pub reds: Vec<String>,
    pub red_briefs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergeFixOut {
    pub task: String,
    pub title: String,
    pub input: TaskInput,
    pub workflow_id: String,
    pub activity_id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergeFixStateIn {
    pub fix: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MergeFixStateOut {
    pub state: String,
    pub owner: Option<String>,
    pub reason: Option<String>,
    pub close_state: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MergeAutoApproveIn {
    pub ticket: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MergeAutoApproveOut {
    pub on: bool,
    pub fix_in_flight: Vec<String>,
}

// ---- approval --------------------------------------------------------------

/// The task starts waiting for a person: record the step and say what there is to review.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalRequiredIn {
    pub task: String,
    pub repos: Vec<RepoTarget>,
    /// (item id, repo id, status) of every verification item, from the workflow's own view.
    pub verifications: Vec<(String, String, String)>,
    /// Why the task is waiting again, when this is not the first wait.
    #[serde(default)]
    pub reason: Option<String>,
    /// The commit a rebase put the change onto, when the wait follows one.
    #[serde(default)]
    pub rebased_onto: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalRequiredOut {
    pub view: ApprovalView,
    pub activity_id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SigningIn {
    pub task: String,
    pub verifications: Vec<(String, String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SigningOut {
    pub signed_by: Option<String>,
    pub activity_id: Option<i64>,
    #[serde(default)]
    pub lands_on_bot_branch: bool,
}

/// The person decided: finish the waiting step and record which way it went.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalDecidedIn {
    pub task: String,
    pub decision: Decision,
    pub activity_id: i64,
}

// ---- review ----------------------------------------------------------------


/// A developer's answer to one finding of the review it is fixing.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct FindingAnswer {
    pub title: String,
    /// fixed | not a problem
    pub disposition: String,
    #[serde(default)]
    pub reason: String,
}

/// Where a finding stands across the review rounds of one task. Computed by
/// `review::review_rounds` from every review row, never stored.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FindingStatus {
    /// The latest review round reports it, or no completed round has come since one did.
    #[default]
    Open,
    /// An earlier round reported it and a later completed round did not: the rework fixed it.
    Resolved,
    /// It came back after a rework: a round after the rework reported it again.
    ReReported,
}

/// A finding as the task view and the history show it: the reviewer's words, what the
/// developer answered (no disposition when nobody answered it), and where it stands across
/// the rounds.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ReviewFindingView {
    /// The review round the finding came from.
    #[serde(default)]
    pub round: i64,
    #[serde(flatten)]
    pub finding: ReviewFinding,
    /// fixed | not a problem; absent (null) while no rework has answered the finding.
    #[serde(default)]
    pub disposition: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    /// open | resolved | re-reported, across every review round of the task.
    #[serde(default)]
    pub status: FindingStatus,
    /// The completed review round that did not report the finding again (the one that
    /// resolved it); absent while it is open or re-reported.
    #[serde(default)]
    pub resolved_round: Option<i64>,
    /// Every review round that reported a finding of this title, oldest first.
    #[serde(default)]
    pub rounds: Vec<i64>,
}

/// A note as the task view and the history show it: the reviewer's words and the round.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ReviewNoteView {
    /// The review round the note came from.
    #[serde(default)]
    pub round: i64,
    #[serde(flatten)]
    pub note: ReviewNote,
}

/// `review` on a task: the rounds run, every finding of every round with its disposition and
/// its status across the rounds, every non-blocking note, and how many findings block right
/// now (the latest review).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ReviewView {
    pub rounds: i64,
    pub findings: Vec<ReviewFindingView>,
    #[serde(default)]
    pub notes: Vec<ReviewNoteView>,
    pub blocking_now: usize,
}

/// One review round, for the history file.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ReviewRoundView {
    pub round: i64,
    pub status: String,
    pub findings: Vec<ReviewFindingView>,
    #[serde(default)]
    pub notes: Vec<ReviewNoteView>,
}



// ---- land-only ---------------------------------------------------------------

/// `land-only`: examine one repository's main checkout and commit what a session left there.
/// `repo.worktree` IS the main checkout `<workspace>/<repo id>`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LandOnlyIn {
    pub task: String,
    pub project: String,
    pub repo: RepoTarget,
    pub title: String,
    pub desc: String,
    pub run_dir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LandOnlyOut {
    /// landed | skipped | error
    pub outcome: String,
    /// HEAD before the commit (the task's `base_commit` for this repository).
    pub base_commit: String,
    /// The new commit, when one was made.
    pub commit: Option<String>,
    /// Why the repository was skipped, when it was.
    pub reason: Option<String>,
    pub activity_id: i64,
}

#[cfg(test)]
mod round_slot_tests {
    use super::*;

    #[test]
    fn a_slot_result_recorded_before_the_place_and_since_reads_back_without_them() {
        let old = serde_json::json!({"started": false, "waited": true, "running": 3, "max": 3, "reason": "waiting for a slot: 3 of nightwatch's tasks are running (at most 3 at once)"});
        let out: RoundSlotOut = serde_json::from_value(old).unwrap();
        assert_eq!((out.waited, out.place, out.since), (true, 0, None), "a wait recorded before the queue's place and time still reads back: an engine upgraded mid-wait must replay it");
    }
}
