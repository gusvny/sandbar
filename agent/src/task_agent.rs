//! The developer round of a task, in process on this host.
//!
//! A round builds an rpi-harness agent with the role's prompt, the task spec (plus the
//! findings on a rework round), the role's model and permission tool allowlist, and a
//! per-round gateway token. Commands run under `sandbox-exec`; the profile lets them write
//! only inside the task's worktree(s), the round's state directory and the transcript file.
//! The working directory is the first worktree; every other worktree is named in the prompt.
//! A command that outlives its call is a job ([`crate::jobs`]): the round's model is never
//! held, the round's declared timeout is the job's, and the exit reaches the loop as its next
//! input.
//!
//! The transcript is rpi-harness's JSONL file at
//! `sessions/tasks/<YYYY>/<MM>/<task id>/agent-<round>.jsonl`, indexed in the `session` table
//! with `kind = task`. The agent hands its result back through the Rust `final_report` tool
//! (`terminate: true`), replacing the TypeScript extension.
//!
//! After a `done` report the control plane commits every changed worktree as `sandbar-agent`
//! with a body built from the report: `ticket <id>: <summary>`, the summary, and one
//! `verified: ...` / `not verified: ...` line per verification the report names. A blocked or
//! failed round commits nothing and leaves the work for the workflow's preserve-WIP step.
//!
//! Moved here from `control/src/task_agent.rs` (engine restructure, step 2) with no change of
//! behaviour; `control::task_agent` re-exports it, and the round takes the store and gateway
//! through the traits in [`crate::services`].
#![allow(unreachable_pub)]
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, bail};
use async_trait::async_trait;
use rpi_agent::events::BroadcastEmitter;
use rpi_agent::{AgentEvent, AgentTool, AgentToolResult, TextContentOrImage, ToolResultPartial};
use rpi_ai::types::{Content, Schema, Tool};
use rpi_harness::agent_harness::{AgentHarness, AgentLane, HarnessRunOutcome};
use rpi_harness::session::jsonl::JsonlSessionStorage;
use rpi_harness::session::memory::SystemClock;
use rpi_harness::session::session::{DefaultIdGenerator, Session as HarnessSession};
use rpi_harness::types::{AgentHarnessOptions, HarnessTool};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::git::git;
use crate::jobs::{After, Jobs, RunHandle, await_run, close_jobs, continue_run, deliver_exits, settle_after_run};
use crate::model::{fake_model_url, gateway_model, gateway_provider, recorded_model, thinking_level};
use crate::round_token::Bearer;
use crate::sandbox::prepare_sandbox_with_cache;
use crate::services::{Ctx, Gateway, Heartbeat, SessionStore};
use crate::transcript::{create_transcript, prepare_transcript_writer, remove_transcript_lock, task_round_transcript_path, transcript_fs};
use crate::types::{AgentIn, RepoTarget, RoundCause, round_cause};
use crate::waits::{WaitFigures, Waits};

/// The identity every agent commit carries.
const AGENT_NAME: &str = "sandbar-agent";
const AGENT_EMAIL: &str = "agent@sandbar.invalid";

/// One worktree of the round: the repository and the commit the round starts from.
#[derive(Debug, Clone)]
struct PlanRepo {
    target: RepoTarget,
    base: String,
}

/// What one in-process round ended with.
#[derive(Debug, Clone)]
pub struct RoundOut {
    /// done | failed | blocked. A `budget` status is no longer produced (261204: the cost
    /// thresholds are notice points); the workflow still reads one from a round that stopped
    /// before it.
    pub status: String,
    pub commit: Option<String>,
    /// The agent's report, without its `status` field (the status is the round's).
    pub report: Value,
    /// The transcript path, also the round's resume handle in the agent row.
    pub session: String,
    pub turns: i64,
    pub transcript: PathBuf,
    pub waits: WaitFigures,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
struct ReportArgs {
    status: String,
    summary: String,
    #[serde(default)]
    files_changed: Vec<String>,
    /// Commands or checks that were run, with their results.
    #[serde(default)]
    verified: Vec<String>,
    /// What was not verified and why; the receipt must name it.
    #[serde(default)]
    not_verified: Vec<String>,
    /// The pre-`verified` name, kept so an older agent report still reaches the commit body.
    #[serde(default)]
    tests_run: Vec<String>,
    #[serde(default)]
    open_questions: Vec<String>,
    #[serde(default)]
    finding_answers: Option<Vec<FindingAnswer>>,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
struct FindingAnswer {
    title: String,
    disposition: String,
    reason: String,
}

fn session_model<'a>(declared: &'a str, chosen: &'a str) -> &'a str {
    let declared = declared.trim();
    if declared.is_empty() { chosen } else { declared }
}

fn report_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "status": {"type": "string", "enum": ["done", "blocked"]},
            "summary": {"type": "string"},
            "files_changed": {"type": "array", "items": {"type": "string"}},
            "verified": {"type": "array", "items": {"type": "string"}, "description": "Each check you ran, the command and its result (scope included). \"Tests pass\" without scope is not enough."},
            "not_verified": {"type": "array", "items": {"type": "string"}, "description": "Each check you did not run and why. Hands-on checks (front-end views, sandbox round-trip, the Dock) are not yours: say needs the host."},
            "tests_run": {"type": "array", "items": {"type": "string"}, "description": "The old name for the verified lines; an older report still uses it."},
            "open_questions": {"type": "array", "items": {"type": "string"}},
            "finding_answers": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "title": {"type": "string"},
                        "disposition": {"type": "string", "enum": ["fixed", "not a problem"]},
                        "reason": {"type": "string"}
                    },
                    "required": ["title", "disposition", "reason"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["status", "summary", "files_changed", "open_questions"],
        "additionalProperties": false
    })
}

/// The one way a task agent hands its result back and ends the round.
struct FinalReportTool {
    schema: Tool,
}

#[async_trait]
impl AgentTool for FinalReportTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "final_report"
    }
    async fn execute(
        &self,
        _id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, rpi_agent::AgentError> {
        let parsed: ReportArgs = serde_json::from_value(params.clone())
            .map_err(|e| rpi_agent::AgentError::tool(format!("final_report arguments do not match the schema: {e}")))?;
        if !matches!(parsed.status.as_str(), "done" | "blocked") {
            return Err(rpi_agent::AgentError::tool("final_report.status must be done or blocked"));
        }
        if let Some(answers) = &parsed.finding_answers {
            if let Some(bad) = answers.iter().find(|a| !matches!(a.disposition.as_str(), "fixed" | "not a problem")) {
                return Err(rpi_agent::AgentError::tool(format!(
                    "final_report.finding_answers[].disposition must be \"fixed\" or \"not a problem\" (got {:?})",
                    bad.disposition
                )));
            }
        }
        Ok(AgentToolResult {
            content: vec![TextContentOrImage::text(format!("Report received (status: {}).", parsed.status))],
            details: params,
            usage: None,
            added_tool_names: vec![],
            terminate: true,
        })
    }
}

fn final_report_tool() -> Arc<dyn AgentTool> {
    Arc::new(FinalReportTool {
        schema: Tool {
            name: "final_report".into(),
            description: "Hand in your final result and end the run. Call this exactly once, as your last action. \
                Use status \"blocked\" when the task cannot be done honestly or needs a decision you cannot make."
                .into(),
            parameters: Schema::new(report_schema()),
            constrained_sampling: None,
        },
    })
}

/// A report as the adapter used to hand it on: the status is the round's, not the report's.
pub fn normalize_report(params: &Value) -> Option<Value> {
    let r: ReportArgs = serde_json::from_value(params.clone()).ok()?;
    if !matches!(r.status.as_str(), "done" | "blocked") {
        return None;
    }
    let strings = |v: Vec<String>| Value::Array(v.into_iter().map(Value::String).collect());
    // `tests_run` was the old name for the verified lines: an old report still feeds the
    // commit body, and the new name wins when both are present.
    let verified = if r.verified.is_empty() { r.tests_run } else { r.verified };
    let mut out = json!({
        "summary": r.summary,
        "files_changed": strings(r.files_changed),
        "verified": strings(verified.clone()),
        "not_verified": strings(r.not_verified),
        "tests_run": strings(verified),
        "open_questions": strings(r.open_questions),
    });
    if let Some(answers) = r.finding_answers {
        let list: Vec<Value> = answers.into_iter().map(|a| json!({
            "title": a.title,
            "disposition": a.disposition,
            "reason": a.reason,
        })).collect();
        out["finding_answers"] = Value::Array(list);
    }
    Some(out)
}

fn empty_report(summary: impl Into<String>) -> Value {
    json!({"summary": summary.into(), "files_changed": [], "verified": [], "not_verified": [], "tests_run": [], "open_questions": []})
}

/// The class of a run the harness itself failed. `interrupted` is the harness's own word for a
/// run the process did not see to the end (the control plane restarted while it ran); anything
/// else is read from the message (`round_cause`, the one word-reader the control plane
/// classifies by too): an interrupted SSE body, a reset connection, a gateway's 5xx or the
/// provider's 429 is infrastructure, a panic or anything else is the round's own end.
pub fn run_failure_cause(code: &str, message: &str) -> RoundCause {
    if code == "interrupted" { RoundCause::Infrastructure } else { round_cause(message) }
}

/// The report of an agent run the harness failed, with its class on it.
pub fn run_failure_report(code: &str, message: &str) -> Value {
    json!({"error": format!("agent: {message}"), "cause": run_failure_cause(code, message)})
}

/// A report with the class of the round's end on it (see [`RoundCause`]).
trait WithCause {
    fn with_cause(self, cause: RoundCause) -> Value;
}

impl WithCause for Value {
    fn with_cause(self, cause: RoundCause) -> Value {
        match self {
            Value::Object(mut o) => {
                o.insert("cause".into(), json!(cause));
                Value::Object(o)
            }
            other => other,
        }
    }
}

/// The verification lines the control-plane commit body carries: every check the report says
/// it ran, then every check it says it did not run and why.
fn verification_lines(report: &Value) -> Vec<String> {
    let list = |key: &str| -> Vec<String> {
        report
            .get(key)
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect())
            .unwrap_or_default()
    };
    let mut verified = list("verified");
    if verified.is_empty() {
        // An older report carries the same fact as `tests_run`.
        verified = list("tests_run");
    }
    let mut out: Vec<String> = verified.into_iter().map(|v| format!("verified: {v}")).collect();
    out.extend(list("not_verified").into_iter().map(|v| format!("not verified: {v}")));
    out
}

/// The commit message for one repository: the ticket subject, the report's summary, and the
/// verification lines. A reviewer can therefore see the scope without reading the transcript,
/// and an empty body is no longer possible on a `done` round.
pub fn commit_message(task: &str, report: &Value) -> String {
    let summary = report.get("summary").and_then(Value::as_str).unwrap_or("").trim();
    let mut message = format!("ticket {task}: {}", subject_of(summary));
    let mut body: Vec<String> = Vec::new();
    if !summary.is_empty() {
        body.push(summary.to_owned());
    }
    body.extend(verification_lines(report));
    if !body.is_empty() {
        message.push_str("\n\n");
        message.push_str(&body.join("\n"));
    }
    message
}

fn verification_brief(input: &AgentIn) -> String {
    if input.verifications.is_empty() {
        return "Project verification items: none declared.\n\n".into();
    }
    let lines: Vec<String> = input
        .verifications
        .iter()
        .map(|(id, repo, run)| {
            let repo = if repo.is_empty() { String::new() } else { format!(" in {repo}") };
            let builtin = input.verification_tools.get(id).map(|t| format!(" (built-in tool {t})")).unwrap_or_default();
            let how = if run.is_empty() { "no shell command; use the built-in tool".to_owned() } else { run.clone() };
            format!("- {id}{repo}{builtin}: {how}")
        })
        .collect();
    format!("Project verification items (run the ones you can; report each result):\n{}\n\n", lines.join("\n"))
}

fn repository_brief(plan: &[PlanRepo], cwd: &Path) -> String {
    plan.iter()
        .map(|r| {
            let role = if Path::new(&r.target.worktree) == cwd { " (your current directory)" } else { "" };
            format!("- {}: {}{}, branch {}, base {}", r.target.id, r.target.worktree, role, r.target.branch, r.base)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

mod round;
pub use round::{HANDOVER_INSTRUCTION, HANDOVER_LEAD, NOTES_LEAD, run_round, run_round_with_tools};


/// The worktrees of this round, first the one the workflow named. A rework round starts from
/// the commit the earlier round left in each worktree, never from the task's original base.
/// A round resumed after its budget keeps the current HEAD and the uncommitted work as they
/// are: that is where the round stopped.
fn plan_repos(input: &AgentIn) -> Vec<PlanRepo> {
    let mut first = PlanRepo { target: input.repo.clone(), base: input.repo.base_commit.clone() };
    if input.resume {
        if let Ok(head) = git(Path::new(&first.target.worktree), &["rev-parse", "HEAD"]) {
            first.base = head;
        }
    }
    let mut out = vec![first];
    for r in &input.repos {
        if r.id == input.repo.id {
            continue;
        }
        let mut r = r.clone();
        if input.rework || input.resume {
            if let Ok(head) = git(Path::new(&r.worktree), &["rev-parse", "HEAD"]) {
                r.base_commit = head;
            }
        }
        out.push(PlanRepo { base: r.base_commit.clone(), target: r });
    }
    out
}

fn opened_repos(input: &AgentIn) -> Vec<RepoTarget> {
    let path = Path::new(&input.run_dir).join("repo-open.json");
    let Ok(text) = fs::read_to_string(path) else { return Vec::new() };
    serde_json::from_str::<Vec<RepoTarget>>(&text).unwrap_or_default()
}

fn plan_with_opened(plan: &[PlanRepo], input: &AgentIn) -> Vec<PlanRepo> {
    let mut out = plan.to_vec();
    for r in opened_repos(input) {
        if out.iter().any(|p| p.target.id == r.id) {
            continue;
        }
        out.push(PlanRepo { base: r.base_commit.clone(), target: r });
    }
    out
}

/// Put every worktree at its recorded base before the agent starts. A dirty worktree is
/// refused rather than committed into by accident. A resumed round is the exception: its
/// worktree keeps whatever the stopped round left, uncommitted work included.
fn prepare_worktrees(plan: &[PlanRepo], resume: bool) -> anyhow::Result<()> {
    for r in plan {
        let wt = Path::new(&r.target.worktree);
        if !wt.join(".git").exists() {
            bail!("worktree {} is not a git checkout", wt.display());
        }
        if resume {
            continue;
        }
        if r.base.trim().is_empty() {
            bail!("repository {} has no base_commit", r.target.id);
        }
        let dirty = git(wt, &["status", "--porcelain"])?;
        if !dirty.is_empty() {
            bail!("worktree {} is dirty before the run (reset or commit it first):\n{dirty}", wt.display());
        }
        let base = git(wt, &["rev-parse", "--verify", &format!("{}^{{commit}}", r.base)])
            .with_context(|| format!("base_commit not found for {}", r.target.id))?;
        let head = git(wt, &["rev-parse", "HEAD"])?;
        if head != base {
            git(wt, &["checkout", "-q", "--detach", &base])?;
        }
    }
    Ok(())
}

/// The paths `git add -A` would take: tracked changes plus untracked, non-ignored files.
fn changed_files(dir: &Path) -> anyhow::Result<Vec<String>> {
    let tracked = git(dir, &["diff", "--name-only", "HEAD"])?;
    let untracked = git(dir, &["ls-files", "--others", "--exclude-standard"])?;
    let mut files: BTreeSet<String> = BTreeSet::new();
    for line in tracked.lines().chain(untracked.lines()) {
        let line = line.trim();
        if !line.is_empty() {
            files.insert(line.to_owned());
        }
    }
    Ok(files.into_iter().collect())
}

fn task_base(input: &AgentIn, repo: &str) -> Option<String> {
    input.repos.iter().find(|r| r.id == repo).map(|r| r.base_commit.trim().to_owned()).filter(|b| !b.is_empty())
}

fn files_since(dir: &Path, base: &str) -> Vec<String> {
    if base.is_empty() || git(dir, &["rev-parse", "--verify", &format!("{base}^{{commit}}")]).is_err() {
        return Vec::new();
    }
    git(dir, &["-c", "core.quotepath=false", "diff", "--name-only", base, "HEAD"])
        .map(|text| text.lines().map(str::trim).filter(|p| !p.is_empty()).map(str::to_owned).collect())
        .unwrap_or_default()
}

fn conflict_marker_file(dir: &Path, files: &[String]) -> Option<(String, u64)> {
    for file in files {
        let Ok(text) = fs::read_to_string(dir.join(file)) else { continue };
        for (i, line) in text.lines().enumerate() {
            if line.starts_with("<<<<<<< ") || line == "=======" || line.starts_with("||||||| ") || line.starts_with(">>>>>>> ") {
                return Some((file.clone(), i as u64 + 1));
            }
        }
    }
    None
}

fn git_path(dir: &Path, name: &str) -> Option<PathBuf> {
    let path = PathBuf::from(git(dir, &["rev-parse", "--git-path", name]).ok()?);
    Some(if path.is_absolute() { path } else { dir.join(path) })
}

fn rebase_in_progress(dir: &Path) -> bool {
    ["rebase-merge", "rebase-apply"].iter().any(|name| git_path(dir, name).is_some_and(|p| p.exists()))
}

fn unmerged_paths(dir: &Path) -> anyhow::Result<Vec<String>> {
    let text = git(dir, &["-c", "core.quotepath=false", "diff", "--name-only", "--diff-filter=U"])?;
    Ok(text.lines().map(str::trim).filter(|p| !p.is_empty()).map(str::to_owned).collect())
}

fn scan_files(dir: &Path, input: &AgentIn, repo: &str) -> anyhow::Result<Vec<String>> {
    let mut files: BTreeSet<String> = changed_files(dir)?.into_iter().collect();
    match task_base(input, repo) {
        Some(base) => {
            let since = files_since(dir, &base);
            if since.is_empty() && git(dir, &["rev-parse", "--verify", &format!("{base}^{{commit}}")]).is_err() {
                files.extend(git(dir, &["-c", "core.quotepath=false", "ls-files"])?.lines().map(str::trim).filter(|p| !p.is_empty()).map(str::to_owned));
            }
            files.extend(since);
        }
        None => files.extend(git(dir, &["-c", "core.quotepath=false", "ls-files"])?.lines().map(str::trim).filter(|p| !p.is_empty()).map(str::to_owned)),
    }
    Ok(files.into_iter().collect())
}

fn tree_blocker(plan: &[PlanRepo], input: &AgentIn, require_clean: bool) -> anyhow::Result<Option<String>> {
    for r in plan {
        let wt = Path::new(&r.target.worktree);
        if rebase_in_progress(wt) {
            return Ok(Some(format!("a rebase is under way in {}", wt.display())));
        }
        let unmerged = unmerged_paths(wt)?;
        if !unmerged.is_empty() {
            return Ok(Some(format!("unmerged paths left: {}", unmerged.join(", "))));
        }
        let files = scan_files(wt, input, &r.target.id)?;
        if let Some((file, line)) = conflict_marker_file(wt, &files) {
            return Ok(Some(format!("conflict markers in {file}:{line}")));
        }
        if require_clean {
            let dirty = git(wt, &["status", "--porcelain", "--untracked-files=all"])?;
            if !dirty.is_empty() {
                return Ok(Some(format!("uncommitted changes in {}: {}", wt.display(), dirty.lines().next().unwrap_or("").trim())));
            }
        }
    }
    Ok(None)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ResolutionTree {
    Ready { files: Vec<String>, staged: Vec<String> },
    NotReady(String),
}

fn unstaged_paths(dir: &Path) -> anyhow::Result<Vec<String>> {
    let tracked = git(dir, &["-c", "core.quotepath=false", "diff", "--name-only"])?;
    let untracked = git(dir, &["-c", "core.quotepath=false", "ls-files", "--others", "--exclude-standard"])?;
    let files: BTreeSet<String> = tracked.lines().chain(untracked.lines()).map(str::trim).filter(|p| !p.is_empty()).map(str::to_owned).collect();
    Ok(files.into_iter().collect())
}

fn unmerged_at_start(plan: &[PlanRepo]) -> anyhow::Result<BTreeMap<String, Vec<String>>> {
    let mut out = BTreeMap::new();
    for r in plan {
        let wt = Path::new(&r.target.worktree);
        if rebase_in_progress(wt) {
            out.insert(r.target.id.clone(), unmerged_paths(wt)?);
        }
    }
    Ok(out)
}

fn resolution_tree(plan: &[PlanRepo], conflicted: &BTreeMap<String, Vec<String>>) -> anyhow::Result<ResolutionTree> {
    let not_ready = |why: String| Ok(ResolutionTree::NotReady(why));
    let mut per_repo: Vec<(&PlanRepo, Vec<String>, Vec<String>)> = Vec::new();
    let mut mid_rebase = false;
    for r in plan {
        let wt = Path::new(&r.target.worktree);
        let left = unstaged_paths(wt)?;
        if !rebase_in_progress(wt) {
            if left.is_empty() {
                continue;
            }
            return not_ready(format!(
                "changes left in {}, where no rebase is under way ({}): a resolution round leaves its changes only in the worktree whose rebase stopped",
                wt.display(),
                left.join(", ")
            ));
        }
        mid_rebase = true;
        let unmerged = unmerged_paths(wt)?;
        let touched: BTreeSet<String> = conflicted.get(&r.target.id).into_iter().flatten().chain(unmerged.iter()).chain(left.iter()).cloned().collect();
        if let Some((file, line)) = conflict_marker_file(wt, &touched.iter().cloned().collect::<Vec<_>>()) {
            return not_ready(format!("conflict markers in {file}:{line}"));
        }
        if !left.is_empty() {
            git(wt, &["add", "-A"])?;
        }
        let unmerged = unmerged_paths(wt)?;
        if !unmerged.is_empty() {
            return not_ready(format!("unmerged paths left: {}", unmerged.join(", ")));
        }
        per_repo.push((r, touched.into_iter().collect(), left));
    }
    if !mid_rebase {
        return not_ready("no worktree of the round is mid-rebase any more: the rebase this round resolves was quit or finished elsewhere, and nothing here can be staged for it".to_owned());
    }
    let many = per_repo.iter().filter(|(_, files, _)| !files.is_empty()).count() > 1;
    let files = per_repo
        .iter()
        .flat_map(|(r, here, _)| if many { here.iter().map(|f| format!("{}:{f}", r.target.id)).collect::<Vec<_>>() } else { here.clone() })
        .collect();
    let staged = per_repo.iter().flat_map(|(_, _, left)| left.clone()).collect();
    Ok(ResolutionTree::Ready { files, staged })
}

fn subject_of(summary: &str) -> String {
    let mut first = summary.lines().next().unwrap_or("").trim().split_whitespace().collect::<Vec<_>>().join(" ");
    if first.chars().count() > 72 {
        first = first.chars().take(72).collect();
        if let Some(i) = first.rfind(char::is_whitespace) {
            first.truncate(i);
        }
    }
    if first.is_empty() { "no summary".into() } else { first }
}

fn commit_all(dir: &Path, message: &str) -> anyhow::Result<String> {
    git(dir, &["add", "-A"])?;
    let mut cmd = Command::new("git");
    for (k, _) in std::env::vars().filter(|(k, _)| k.starts_with("GIT_")) {
        cmd.env_remove(k);
    }
    cmd.args([
        "-C",
        &dir.to_string_lossy(),
        "-c",
        &format!("user.name={AGENT_NAME}"),
        "-c",
        &format!("user.email={AGENT_EMAIL}"),
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-q",
        "--no-verify",
        "-m",
        message,
    ])
    .env("GIT_TERMINAL_PROMPT", "0")
    .stdin(Stdio::null());
    let out = cmd.output().context("cannot run git commit")?;
    if !out.status.success() {
        bail!(
            "git commit in {} exited {}: {} {}",
            dir.display(),
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stderr).trim(),
            String::from_utf8_lossy(&out.stdout).trim()
        );
    }
    git(dir, &["rev-parse", "HEAD"])
}

/// Fold one provider event into the round's facts. No event ends the round: `AgentEnd`
/// closes one harness *attempt*, and rpi-harness retries a transient failed attempt inside
/// the same run. Only the `prompt_text` future completing (the whole run, retries included)
/// is the end of the round; the report tool's own `terminate` makes that future return after
/// its tool result. Ending here on an attempt's `AgentEnd` revokes the round's token while
/// the harness is still running, so its retry gets a 401.
/// The whole prompt a model call consumed: fresh input plus cache reads and writes.
fn usage_input_tokens(usage: &rpi_ai::types::Usage) -> u64 {
    (usage.input + usage.cache_read + usage.cache_write).max(0) as u64
}

/// Fold one event into the round's facts and say whether it was progress (a model call
/// completed or a tool call returned). A completed model call also adds its input tokens
/// to the round's cost.
fn fold_event(event: &AgentEvent, report: &mut Option<Value>, turns: &mut i64, tokens: &mut u64, last_text: &mut String) -> bool {
    match event {
        AgentEvent::TurnStart => {
            *turns += 1;
            false
        }
        AgentEvent::MessageEnd { message, .. } => {
            if let rpi_agent::AgentMessage::Assistant(a) = message {
                *tokens = tokens.saturating_add(usage_input_tokens(&a.usage));
                let t = Content::text_only(&a.content, "\n");
                if !t.trim().is_empty() {
                    *last_text = t.trim().to_owned();
                }
            }
            true
        }
        AgentEvent::ToolExecutionEnd { tool_name, result, is_error, .. } => {
            if tool_name == "final_report" && !is_error {
                *report = Some(result.details.clone());
            }
            true
        }
        _ => crate::types::streamed_output(event),
    }
}

async fn release(harness: &AgentHarness, path: &Path) {
    harness.drain_session().await;
    harness.session().storage().release_writer_lease();
    let _ = harness.close().await;
    remove_transcript_lock(path);
}
