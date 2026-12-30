//! The reviewer round of a task, in process on this host.
//!
//! A round builds an rpi-harness agent with the reviewer role's prompt plus the round's
//! budget sentence, the task spec, every task worktree path, the files each changed
//! repository changed (paths only, never a diff) and the verification results. Commands run
//! under `sandbox-exec` with a profile that allows reads everywhere and writes only in the
//! review's state directory (TMPDIR lives there); the first changed worktree is the working
//! directory. A command that outlives its call is a job ([`crate::jobs`]): the reviewer is
//! never held and is told when the job ends.
//!
//! The reviewer hands its result back through the Rust `review_report` tool
//! (`terminate: true`). A round that ends without that tool is a failed review: the task
//! waits for a person with the named reason. The transcript is rpi-harness's JSONL file at
//! `sessions/tasks/<YYYY>/<MM>/<task id>/review-<round>.jsonl`, indexed in the `session`
//! table with `kind = review`.
//!
//! The reviewer never writes code and never commits: the activity only records what it found.
//!
//! Moved here from `control/src/reviewer.rs` (engine restructure, step 2) with no change of
//! behaviour; `control::reviewer` re-exports it, and the round takes the store and gateway
//! through the traits in [`crate::services`].
#![allow(unreachable_pub)]
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::bail;
use async_trait::async_trait;
use rpi_agent::events::BroadcastEmitter;
use rpi_agent::{AgentEvent, AgentTool, AgentToolResult, TextContentOrImage, ToolResultPartial};
use rpi_ai::types::{Content, Schema, Tool};
use rpi_harness::agent_harness::{AgentHarness, AgentLane, HarnessRunOutcome};
use rpi_harness::session::jsonl::JsonlSessionStorage;
use rpi_harness::session::memory::SystemClock;
use rpi_harness::session::context::{SessionContextBuildOptions, build_session_context};
use rpi_harness::session::session::{DefaultIdGenerator, Session as HarnessSession};
use rpi_harness::session::types::Entry;
use rpi_harness::types::{AgentHarnessOptions, HarnessTool};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::jobs::{After, Jobs, RunHandle, await_run, close_jobs, continue_run, deliver_exits, settle_after_run};
use crate::model::{fake_model_url, gateway_model, gateway_provider, recorded_model, thinking_level};
use crate::round_token::Bearer;
use crate::task_agent::run_failure_cause;
use crate::types::{RoundCause, round_cause};
use crate::sandbox::{prepare_review_sandbox_with_cache, sandbox_exec_available};
use crate::experiment::ExperimentCopies;
use crate::services::{Ctx, Gateway, Heartbeat, SessionStore};
use crate::tools::{permission_tools_with, review_tools};
use crate::transcript::{create_transcript, prepare_transcript_writer, remove_transcript_lock, task_round_transcript_path, transcript_fs};
use crate::types::{RepoTarget, ReviewFinding, ReviewIn, ReviewNote};
use crate::waits::{WaitFigures, Waits};

/// What one in-process review round ended with.
#[derive(Debug, Clone)]
pub struct ReviewRoundOut {
    /// done | failed | blocked
    pub status: String,
    pub findings: Vec<ReviewFinding>,
    /// Non-blocking notes, kept apart from the findings.
    pub notes: Vec<ReviewNote>,
    /// The reviewer's report, for the reason a person reads.
    pub report: Value,
    /// The transcript path, also the round's resume handle in the session row.
    pub session: String,
    pub turns: i64,
    pub transcript: PathBuf,
    pub waits: WaitFigures,
}

#[derive(Debug, Clone, Deserialize)]
struct ReportArgs {
    status: String,
    summary: String,
    #[serde(default)]
    findings: Vec<ReviewFinding>,
    #[serde(default)]
    notes: Vec<ReviewNote>,
}

pub fn report_schema() -> Value {
    let finding = json!({
        "type": "object",
        "properties": {
            "blocking": {"type": "boolean", "description": "True when this finding must be fixed before the work can be accepted; never true on the basis of an experiment that changed a test rather than the product's own code"},
            "file": {"type": "string", "description": "Path of the file, relative to its worktree; empty when the finding is not about one file"},
            "line": {"type": "integer", "minimum": 0, "description": "Line in that file; 0 when there is no exact line"},
            "title": {"type": "string", "description": "One short sentence naming the problem"},
            "detail": {"type": "string", "description": "What is wrong and why it matters"},
            "spec_quote": {"type": "string", "description": "The sentence of the spec this finding relies on"},
            "reproduction": {"type": "string", "description": "How the problem was seen. An experiment exists to expose a defect in the product; changing a test until it goes red proves nothing about the product. When you proved the finding with an experiment, name what you changed in the copy, the command you ran and what happened, so a person can repeat it; a summary of the outcome is not enough. When you did not prove it, say it is a hypothesis. When your experiment changed a test rather than the product's own code, say so in your own words (\"I changed the test; the red is the test's, not the product's\"); such a finding is never blocking on that basis"}
        },
        "required": ["blocking", "file", "line", "title", "detail", "spec_quote", "reproduction"],
        "additionalProperties": false
    });
    let note = json!({
        "type": "object",
        "properties": {
            "file": {"type": "string", "description": "Path of the file, relative to its worktree; empty when the note is not about one file"},
            "line": {"type": "integer", "minimum": 0, "description": "Line in that file; 0 when there is no exact line"},
            "title": {"type": "string", "description": "One short sentence naming the suggestion"},
            "detail": {"type": "string", "description": "What could be better and why; notes never block"},
            "spec_quote": {"type": "string", "description": "The sentence of the spec it relates to, when there is one"},
            "reproduction": {"type": "string", "description": "How it was seen, when useful"}
        },
        "required": ["title", "detail"],
        "additionalProperties": false
    });
    json!({
        "type": "object",
        "properties": {
            "status": {"type": "string", "enum": ["done", "failed", "blocked"]},
            "summary": {"type": "string"},
            "findings": {"type": "array", "items": finding},
            "notes": {"type": "array", "items": note, "description": "Non-blocking notes: the commit message, naming, formatting, or a better way to write it. They never open a rework round."}
        },
        "required": ["status", "summary", "findings"],
        "additionalProperties": false
    })
}

/// The one way a reviewer hands its findings back and ends the round.
struct ReviewReportTool {
    schema: Tool,
}

#[async_trait]
impl AgentTool for ReviewReportTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "review_report"
    }
    async fn execute(
        &self,
        _id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, rpi_agent::AgentError> {
        let parsed: ReportArgs = serde_json::from_value(params.clone())
            .map_err(|e| rpi_agent::AgentError::tool(format!("review_report arguments do not match the schema: {e}")))?;
        if !matches!(parsed.status.as_str(), "done" | "failed" | "blocked") {
            return Err(rpi_agent::AgentError::tool("review_report.status must be done, failed or blocked"));
        }
        if let Some(bad) = parsed.findings.iter().find(|f| f.title.trim().is_empty()) {
            return Err(rpi_agent::AgentError::tool(format!(
                "review_report.findings[].title must not be empty (file {:?})",
                bad.file
            )));
        }
        if parsed.notes.iter().any(|n| n.title.trim().is_empty()) {
            return Err(rpi_agent::AgentError::tool("review_report.notes[].title must not be empty"));
        }
        Ok(AgentToolResult {
            content: vec![TextContentOrImage::text(format!("Review received (status: {}).", parsed.status))],
            details: params,
            usage: None,
            added_tool_names: vec![],
            terminate: true,
        })
    }
}

fn review_report_tool() -> Arc<dyn AgentTool> {
    Arc::new(ReviewReportTool {
        schema: Tool {
            name: "review_report".into(),
            description: "Hand in the review result and end the run. Call this exactly once, as your last action. \
                Use status \"done\" with your blocking findings in `findings` and your non-blocking notes in `notes` (empty arrays when there is nothing to say). \
                A note (commit message, naming, formatting, a better way to write it) never blocks. \
                A finding that rests on an experiment names the edit made in the copy, the command run and what happened; without those it is a hypothesis and says so. \
                A finding whose experiment changed a test rather than the product's own code says so in its own words and is never blocking on that basis. \
                Use status \"failed\" or \"blocked\" only when you could not review honestly; a person then decides."
                .into(),
            parameters: Schema::new(report_schema()),
            constrained_sampling: None,
        },
    })
}

struct ExperimentTool {
    copies: Arc<ExperimentCopies>,
    schema: Tool,
}

#[async_trait]
impl AgentTool for ExperimentTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "experiment"
    }
    async fn execute(
        &self,
        _id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, rpi_agent::AgentError> {
        let started_over = params.get("reset").and_then(Value::as_bool).unwrap_or(false);
        if started_over {
            self.copies.dispose();
        }
        let copies = self
            .copies
            .ensure()
            .map_err(|e| rpi_agent::AgentError::tool(format!("cannot make the experiment copy: {e:#}")))?;
        let mut text = String::new();
        if started_over {
            text.push_str("Started over at the commit under review: every edit made in the previous copy is gone.\n");
        }
        text.push_str("Writable copies of the changed worktrees at the commit under review. Edit and run in a copy; the reviewed worktrees stay read-only.\n");
        text.push_str("An experiment exists to expose a defect in the product: change the product's own code in the copy so the defect shows. Changing a test until it goes red proves nothing about the product.\n");
        for copy in &copies {
            let short: String = copy.commit.chars().take(12).collect();
            text.push_str(&format!("- {}: {} (at {short})\n", copy.repo, copy.path.display()));
        }
        text.push_str(
            "\nThese copies are kept for this round, so a second run of a check does not start from zero: whatever the \
             project's own toolchain left in a copy (its build directory, its caches) is still there for the next run. Run a \
             command in a copy with `cd <copy> && <command>` — anything the project itself would run there, whatever language it \
             is or whether it has a build step at all. Undo every edit by asking for the tool again with \"reset\": true; undo one \
             file by copying it back from the reviewed worktree. A command that writes the copy's git metadata (commit, checkout, \
             stash) is denied, as is any commit. The copies are removed when the round ends.",
        );
        let details = copies
            .iter()
            .map(|c| json!({"repo": c.repo, "path": c.path.to_string_lossy(), "commit": c.commit}))
            .collect::<Vec<_>>();
        Ok(AgentToolResult {
            content: vec![TextContentOrImage::text(text)],
            details: json!({"copies": details}),
            usage: None,
            added_tool_names: vec![],
            terminate: false,
        })
    }
}

fn experiment_tool(copies: Arc<ExperimentCopies>) -> Arc<dyn AgentTool> {
    Arc::new(ExperimentTool {
        copies,
        schema: Tool {
            name: "experiment".into(),
            description: "Make a writable copy of the changed worktrees at the commit under review, so you can expose a defect in the \
                product: change the product's own code in the copy so the defect shows, run what the project itself would run there (its \
                declared verification items, its test runner, a linter, a script of its own), and report what happened. No language or \
                build step is assumed. An experiment exists to expose a defect in the product: changing a test until it goes red proves \
                nothing about the product, and a finding whose experiment did that says so in its own words and is never blocking on that \
                basis. Call it once; later calls reuse the same copies, so a second run does not start from zero. The reviewed \
                worktrees stay read-only and the copies are removed when the round ends. A finding that rests on an \
                experiment carries it; without one it is a hypothesis."
                .into(),
            parameters: Schema::new(json!({
                "type": "object",
                "properties": {
                    "reset": {"type": "boolean", "description": "Throw the copies away and make them again at the commit under review, which undoes every edit made in them. Use it to start from the developer's tree again without spending a round."}
                },
                "required": [],
                "additionalProperties": false
            })),
            constrained_sampling: None,
        },
    })
}

/// The report as the review row keeps it: status, findings, notes and the reviewer's summary.
fn normalize_report(params: &Value) -> Option<(String, Vec<ReviewFinding>, Vec<ReviewNote>, Value)> {
    let r: ReportArgs = serde_json::from_value(params.clone()).ok()?;
    if !matches!(r.status.as_str(), "done" | "failed" | "blocked") {
        return None;
    }
    let findings = r.findings.into_iter().filter(|f| !f.title.trim().is_empty()).collect();
    let notes = r.notes.into_iter().filter(|n| !n.title.trim().is_empty()).collect();
    // The class of the review's end travels on the report (`cause`): a review the reviewer
    // ended itself (failed, blocked) is its own end; only the runtime's failures are read.
    let mut report = json!({"summary": r.summary});
    if r.status != "done" {
        report["cause"] = json!(RoundCause::Agent);
    }
    Some((r.status, findings, notes, report))
}

struct ChangedFile {
    path: String,
    deleted: bool,
}

pub const REVIEW_HEADS_ENTRY: &str = "sandbar_review_heads";
pub const REVIEW_DELTA_MAX_BYTES: usize = 60_000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoDelta {
    pub repo: String,
    pub from: String,
    pub to: String,
    pub changed_files: Vec<String>,
    pub diff: String,
    pub note: Option<String>,
}

fn short_sha(s: &str) -> &str {
    &s[..floor_char_boundary(s, 12)]
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn heads_of(worktrees: &[RepoTarget]) -> BTreeMap<String, String> {
    worktrees
        .iter()
        .filter_map(|r| crate::git::git(Path::new(&r.worktree), &["rev-parse", "HEAD"]).ok().map(|sha| (r.id.clone(), sha)))
        .collect()
}

fn heads_from_entries(entries: &[Entry]) -> BTreeMap<String, String> {
    for e in entries.iter().rev() {
        if let Entry::Custom(c) = e {
            if c.custom_type == REVIEW_HEADS_ENTRY {
                if let Some(map) = c.data.as_ref().and_then(|d| d.get("heads")).and_then(Value::as_object) {
                    return map.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_owned()))).collect();
                }
            }
        }
    }
    BTreeMap::new()
}

fn repo_deltas(worktrees: &[RepoTarget], prior_entries: &[Entry]) -> Vec<RepoDelta> {
    let prior_heads = heads_from_entries(prior_entries);
    worktrees
        .iter()
        .map(|r| {
            let dir = Path::new(&r.worktree);
            let to = crate::git::git(dir, &["rev-parse", "HEAD"]).unwrap_or_default();
            let from = prior_heads.get(&r.id).cloned().unwrap_or_else(|| r.base_commit.clone());
            let note = if prior_heads.get(&r.id).is_none() {
                Some(format!("no recorded HEAD from the prior review for {}; comparing from the task base commit", r.id))
            } else {
                None
            };
            if from.is_empty() || to.is_empty() || from == to {
                return RepoDelta {
                    repo: r.id.clone(),
                    from,
                    to,
                    changed_files: Vec::new(),
                    diff: String::new(),
                    note: if note.is_some() { note } else { Some("no commit change since the previous review".to_owned()) },
                };
            }
            let names = crate::git::git_raw(dir, &["diff", "--name-status", &from, &to]);
            let patch = crate::git::git_raw(dir, &["diff", "--no-color", "--no-ext-diff", &from, &to]);
            match (names, patch) {
                (Ok(names), Ok(patch)) => RepoDelta {
                    repo: r.id.clone(),
                    from,
                    to,
                    changed_files: names.lines().map(str::to_owned).filter(|l| !l.trim().is_empty()).collect(),
                    diff: patch,
                    note,
                },
                (Err(e), _) | (_, Err(e)) => RepoDelta {
                    repo: r.id.clone(),
                    from,
                    to,
                    changed_files: Vec::new(),
                    diff: String::new(),
                    note: Some(format!("could not compute git delta diff: {e}")),
                },
            }
        })
        .collect()
}

pub fn delta_section(deltas: &[RepoDelta], max_bytes: usize) -> String {
    if deltas.is_empty() {
        return String::from("## Delta diff since the previous review\n\n(no worktrees listed)\n");
    }
    let title = "## Delta diff since the previous review (git diff from the previous review's HEAD to this one)\n";
    let mut heads: Vec<String> = Vec::with_capacity(deltas.len());
    let mut lists: Vec<String> = Vec::with_capacity(deltas.len());
    for d in deltas {
        let mut f = format!("\n### {} ({})\nChanged files:\n", d.repo, if d.from.is_empty() { "unknown base".into() } else { format!("{}..{}", short_sha(&d.from), short_sha(&d.to)) });
        if d.changed_files.is_empty() {
            f.push_str("- (no changed files listed)\n");
        } else {
            for line in &d.changed_files {
                f.push_str(&format!("- {line}\n"));
            }
        }
        if let Some(note) = &d.note {
            f.push_str(&format!("Note: {note}\n"));
        }
        lists.push(f.clone());
        f.push_str("Delta diff:\n```diff\n");
        heads.push(f);
    }
    let fixed_total: usize = title.len() + heads.iter().map(|h| h.len()).sum::<usize>() + 4 * deltas.len();
    if fixed_total <= max_bytes {
        let mut out = String::from(title);
        let mut remaining = max_bytes - fixed_total;
        for (i, (d, h)) in deltas.iter().zip(heads.iter()).enumerate() {
            out.push_str(h);
            let repos_left = deltas.len() - i;
            let share = remaining / repos_left;
            let body: &str = if d.diff.is_empty() { "(empty diff)\n" } else { d.diff.as_str() };
            let full_len = body.len() + usize::from(!body.ends_with('\n'));
            if full_len <= share {
                out.push_str(body);
                if !body.ends_with('\n') {
                    out.push('\n');
                }
                remaining -= full_len;
            } else {
                let bound_stmt = format!("\n[delta diff truncated: showing {share} of {} bytes in this section; the changed file list above is complete, read the rest from the worktree]\n", d.diff.len());
                if bound_stmt.len() <= share {
                    let cap = share - bound_stmt.len();
                    let cut = floor_char_boundary(&d.diff, cap);
                    let stmt = format!("\n[delta diff truncated: showing {cut} of {} bytes in this section; the changed file list above is complete, read the rest from the worktree]\n", d.diff.len());
                    out.push_str(&d.diff[..cut]);
                    out.push_str(&stmt);
                    remaining -= cut + stmt.len();
                } else if share >= "(diff omitted)\n".len() {
                    out.push_str("(diff omitted)\n");
                    remaining -= "(diff omitted)\n".len();
                }
            }
            out.push_str("```\n");
        }
        if out.len() > max_bytes {
            out.truncate(floor_char_boundary(&out, max_bytes));
        }
        return out;
    }
    const MARKER: &str = "\n[file list truncated to fit byte cap]\n";
    const OMITTED: &str = "\n[diff bodies omitted: changed-file lists exceed the byte cap; read diffs from the worktree]\n";
    if max_bytes <= title.len() {
        return title[..floor_char_boundary(title, max_bytes)].to_string();
    }
    let mut out = String::from(title);
    let reserve = if OMITTED.len() <= max_bytes - title.len() { OMITTED.len() } else { 0 };
    let mut left = max_bytes - title.len() - reserve;
    for (i, l) in lists.iter().enumerate() {
        let share = left / (deltas.len() - i);
        if l.len() <= share {
            out.push_str(l);
            left -= l.len();
        } else if share >= MARKER.len() {
            let cap = share - MARKER.len();
            let raw_cut = floor_char_boundary(l, cap);
            let cut = l[..raw_cut].rfind('\n').map_or(raw_cut, |n| n + 1).min(raw_cut);
            out.push_str(&l[..cut]);
            out.push_str(MARKER);
            left -= cut + MARKER.len();
        } else if share > 0 {
            let cut = floor_char_boundary(l, share);
            out.push_str(&l[..cut]);
            left -= cut;
        }
    }
    if reserve > 0 {
        out.push_str(OMITTED);
    }
    if out.len() > max_bytes {
        out.truncate(floor_char_boundary(&out, max_bytes));
    }
    out
}

fn re_review_section(cont: &crate::types::ReviewContinuation, delta: &str) -> String {
    let mut s = format!("\n\n## Re-review after rework (continuing review round {} session)\n\nPrior blocking findings to verify as resolved:\n", cont.prior_round);
    if cont.prior_findings.is_empty() {
        s.push_str("- (none recorded; judge the incremental changes below and the spec)\n");
    } else {
        for f in &cont.prior_findings {
            s.push_str(&format!("- {} ({}:{}): {}\n", f.title, if f.file.is_empty() { "?" } else { &f.file }, f.line, f.detail));
        }
    }
    s.push('\n');
    s.push_str(delta);
    s.push_str(
        "\nRe-review instructions:\n\
         - Verify each prior blocking finding listed above is actually resolved in the new tree.\n\
         - Review the incremental delta diff and its direct interactions with the changed code for new blocking defects against the spec; read surrounding lines in the worktree where the delta or truncation note requires it.\n\
         - Do not re-run expensive experiments already run earlier in this session whose results still hold; re-run or add one when the delta touches the code or assumptions they relied on.\n\
         - Finish by calling review_report with your verdict, blocking findings and notes.\n",
    );
    s
}

fn infra_retry_prompt(note: &str) -> String {
    format!(
        "The previous model call in this review session failed with a transient gateway or provider error: {note}\n\
         Continue the review from where you stopped in this session. Your earlier turns, tool calls and experiment results are above in this conversation: reuse completed experiment results that still hold instead of starting over, finish checking what remains against the spec, and call review_report with your verdict, blocking findings and notes."
    )
}

fn changed_files(r: &RepoTarget) -> anyhow::Result<Vec<ChangedFile>> {
    let dir = Path::new(&r.worktree);
    let head = crate::git::git(dir, &["rev-parse", "HEAD"])?;
    let names = |args: &[&str]| crate::git::git_raw(dir, args);
    let deleted = names(&["diff", "--name-only", "-z", "--diff-filter=D", &r.base_commit, &head])?;
    let deleted: Vec<&str> = deleted.split('\0').filter(|p| !p.is_empty()).collect();
    names(&["diff", "--name-only", "-z", &r.base_commit, &head])?
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(|path| Ok(ChangedFile { path: path.to_owned(), deleted: deleted.contains(&path) }))
        .collect()
}

fn repository_brief(repos: &[RepoTarget], changed: &BTreeMap<String, Vec<ChangedFile>>, cwd: &Path) -> String {
    repos
        .iter()
        .map(|r| {
            let role = if Path::new(&r.worktree) == cwd { " (your current directory)" } else { "" };
            let state = if changed.contains_key(&r.id) { "changed" } else { "unchanged" };
            format!("- {}: {}{}, branch {}, base {}, {}", r.id, r.worktree, role, r.branch, r.base_commit, state)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn changed_brief(changed: &BTreeMap<String, Vec<ChangedFile>>) -> String {
    if changed.is_empty() {
        return "- none".into();
    }
    changed
        .iter()
        .map(|(repo, files)| {
            let paths: Vec<String> = files
                .iter()
                .map(|f| if f.deleted { format!("{} (deleted by this change)", f.path) } else { f.path.clone() })
                .collect();
            if paths.is_empty() {
                format!("- {repo}: (no path listed)")
            } else {
                format!("- {repo}: {}", paths.join(", "))
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn verification_brief(input: &ReviewIn) -> String {
    if input.verifications.is_empty() {
        return "- none declared".into();
    }
    input
        .verifications
        .iter()
        .map(|v| format!("- {}: {} ({:.2} s)", v.item, v.verdict, v.duration_s))
        .collect::<Vec<_>>()
        .join("\n")
}

fn prompt(input: &ReviewIn, repos: &[RepoTarget], changed: &BTreeMap<String, Vec<ChangedFile>>, cwd: &Path) -> String {
    let base = format!(
        "Review the change, read the code yourself, and run what you need to run.\n\
         The worktrees are on this host and are READ-ONLY under the sandbox: never write in one. Your tools are read, \
         bash and experiment; grep, find and ls are commands.\n\n\
         If you suspect a defect, prove it: call the experiment tool for a writable copy of the changed worktrees at the \
         commit under review (it is made on first use and reused for the round, so a second run does not start from \
         zero), change the product's own code in the copy so the defect shows, run what the project itself would run there \
         (its declared verification items, its test runner, a linter, a script of its own; no language and no build step \
         is assumed), and report what you saw. An experiment exists to expose a defect in the product: changing a test \
         until it goes red proves nothing about the product, and a finding whose experiment did that says so in its own \
         words (\"I changed the test; the red is the test's, not the product's\") and is never blocking on that basis. \
         Ask for the tool again with `reset` to undo your edits. The reviewed worktrees are untouched by it and the \
         copies are removed when the round ends. A finding that rests on an experiment carries it: what you changed in \
         the copy, the command you ran, and what happened, in its reproduction, enough for a person to repeat it and not \
         a summary of the outcome. A suspicion you did not prove is a hypothesis, and the finding must say so. You still \
         cannot commit, push or approve anything.\n\
         Do not approve, reject or cancel anything: a person decides. Do not invent findings.\n\n\
         Repository worktrees:\n{}\n\n\
         Changed files per repository (paths only; no diff and no file content is in this prompt). Each file is in its \
         repository's read-only worktree above, at the commit under review, where your read and bash tools already \
         reach: read it there yourself. A path marked deleted was removed by this change and is not in the \
         worktree.\n{}\n\n\
         Verification results:\n{}\n\n\
         Read the spec first, then the changed files; do not read the whole repository. End with exactly one \
         review_report call. Put a blocking finding in findings (blocking, file, line, title, detail, spec_quote, \
         reproduction); blocking means the code does not meet the spec, breaks, loses something, or claims a check \
         that was not run. Put everything else (commit message, naming, formatting, a better way to write it) in \
         notes: a note never blocks and never opens a rework round. When there is nothing wrong, report status \
         \"done\" with empty findings and notes.\n\n\
         The task's spec:\n{}",
        repository_brief(repos, changed, cwd),
        changed_brief(changed),
        verification_brief(input),
        input.spec,
    );
    let mut prompt = base;
    if let Some(resolution) = &input.conflict_resolution {
        prompt.push_str("\n\nConflict-resolution review focus:\nThis review follows a rebase-conflict resolution on a previously reviewed change. Verify both sides' intent were kept per spec, check for conflict markers and broken integration, and review the resolution's impact on spec compliance. A clean review and green verification are still required.\nConflict paths:\n");
        for path in &resolution.paths {
            prompt.push_str(&format!("- {path}\n"));
        }
        prompt.push_str("\nConflict-resolution delta diff (what the resolution round itself changed from the pre-resolution tree to the resolved tree");
        if resolution.truncated {
            prompt.push_str(", truncated at the size cap");
        }
        prompt.push_str("):\n");
        prompt.push_str(&resolution.delta_diff);
        if !resolution.delta_diff.ends_with('\n') {
            prompt.push('\n');
        }
    }
    prompt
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

/// Fold one event into the review's facts and say whether it was progress (a model call
/// completed or a tool call returned).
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
            if tool_name == "review_report" && !is_error {
                *report = Some(result.details.clone());
            }
            true
        }
        _ => crate::types::streamed_output(event),
    }
}

async fn release_harness(harness: &AgentHarness, path: &Path) {
    harness.drain_session().await;
    harness.session().storage().release_writer_lease();
    let _ = harness.close().await;
    remove_transcript_lock(path);
}

/// Run one review round to its end in this process. `heartbeat` is present in production:
/// the round heartbeats while the reviewer works, and a rejected heartbeat stops it.
pub async fn run_round<S: SessionStore, G: Gateway>(
    c: &Ctx<S, G>,
    input: &ReviewIn,
    token: impl Into<Bearer>,
    round: i64,
    heartbeat: Option<&dyn Heartbeat>,
) -> anyhow::Result<ReviewRoundOut> {
    let run_dir = PathBuf::from(&input.run_dir);
    let state_dir = run_dir.join("state").join(format!("review-{round}"));
    let control_dir = run_dir.join("state").join(format!("review-{round}-control"));
    // The review uses the shared build cache as a client only: it reaches the daemon the
    // control plane owns and starts nothing of its own.
    let cache_detected = crate::build_cache::client_only(&c.data_dir);
    let cache = cache_detected.as_ref().and_then(crate::sandbox::CacheClient::of);
    let runtime = prepare_review_sandbox_with_cache(&state_dir, &control_dir, cache.as_ref())?;
    run_round_with(c, input, token.into(), round, heartbeat, Some(runtime), None).await
}

/// The round without the sandbox when `sandbox-exec` cannot run (a Linux host): the review
/// tests use it so they still exercise the round's harness, prompt and report.
pub async fn run_round_for_test<S: SessionStore, G: Gateway>(
    c: &Ctx<S, G>,
    input: &ReviewIn,
    token: impl Into<Bearer>,
    round: i64,
) -> anyhow::Result<ReviewRoundOut> {
    if sandbox_exec_available() {
        return run_round(c, input, token, round, None).await;
    }
    run_round_with(c, input, token.into(), round, None, None, None).await
}

/// A review round for a test that needs a command where no sandbox can be applied (inside
/// an agent session's own, for one): no sandbox, the read-only tools, and the test's own
/// tools built against the round's job table — a bash tool through the real job wrapper.
pub async fn run_round_for_test_with_tools<S: SessionStore, G: Gateway>(
    c: &Ctx<S, G>,
    input: &ReviewIn,
    token: impl Into<Bearer>,
    round: i64,
    extra_tools: impl FnOnce(&Arc<crate::jobs::Jobs>) -> Vec<Arc<dyn rpi_agent::AgentTool>> + Send + 'static,
) -> anyhow::Result<ReviewRoundOut> {
    run_round_with(c, input, token.into(), round, None, None, Some(Box::new(extra_tools))).await
}

/// `extra_tools` is a test's (see [`run_round_for_test_with_tools`]); production passes none.
async fn run_round_with<S: SessionStore, G: Gateway>(
    c: &Ctx<S, G>,
    input: &ReviewIn,
    token: Bearer,
    round: i64,
    heartbeat: Option<&dyn Heartbeat>,
    runtime: Option<crate::sandbox::SandboxRuntime>,
    extra_tools: Option<Box<dyn FnOnce(&Arc<crate::jobs::Jobs>) -> Vec<Arc<dyn rpi_agent::AgentTool>> + Send>>,
) -> anyhow::Result<ReviewRoundOut> {
    // A marker belongs to the round that was running when it was written. A stop that
    // arrived as a previous round finished is still on disk; clear it before this review
    // does anything, so it cannot stop this round with a request a person made of an earlier
    // one. A marker written from here on belongs to this round and is honoured below.
    let stop_path = PathBuf::from(&input.run_dir).join("stop");
    let _ = fs::remove_file(&stop_path);
    let Some(first) = input.worktrees.first() else { bail!("no changed worktree to review") };
    let cwd = PathBuf::from(&first.worktree);
    let run_dir = PathBuf::from(&input.run_dir);
    fs::create_dir_all(&run_dir)?;
    let transcript = task_round_transcript_path(&c.data_dir, &input.task, "review", round);
    let transcript_id = format!("{}-review-{round}", input.task);
    create_transcript(&transcript, &transcript_id, &cwd).await?;
    prepare_transcript_writer(&transcript, &transcript_id);
    let model_id = input.model.trim();
    if model_id.is_empty() {
        bail!("the reviewer role has no model");
    }
    let fake_url = fake_model_url();
    let recorded = recorded_model(model_id, fake_url.is_some());
    c.store.upsert_task_round_transcript(
        &transcript_id,
        &input.task,
        &input.project,
        &input.role,
        &recorded,
        "review",
        &transcript.to_string_lossy(),
        &transcript.to_string_lossy(),
    )?;

    let repos = if input.repos.is_empty() { input.worktrees.clone() } else { input.repos.clone() };
    let state_dir = runtime
        .as_ref()
        .map(|rt| rt.state_dir.clone())
        .unwrap_or_else(|| run_dir.join("state").join(format!("review-{round}")));
    let experiments = Arc::new(ExperimentCopies::new(&state_dir, &input.worktrees));
    let changed: BTreeMap<String, Vec<ChangedFile>> = input
        .worktrees
        .iter()
        .map(|r| changed_files(r).map(|p| (r.id.clone(), p)))
        .collect::<anyhow::Result<_>>()?;
    let timeout_s = input.timeout_s.map(|t| t.max(1));
    let bash_timeout = timeout_s.map(|t| t as f64);
    // The review's declared timeout is the job timeout of a command that outlives its call.
    // The job table lives under the review's control directory (not writable by its
    // commands) and the output files under its state directory, both inside the task's run
    // directory, so the close sweep finds what the review left.
    let jobs = Jobs::open(
        run_dir.join("state").join(format!("review-{round}-control")).join("jobs"),
        run_dir.join("state").join(format!("review-{round}")).join("jobs"),
        crate::jobs::JobSettings::for_round(timeout_s),
        &transcript_id,
    )?;
    let _sweep = jobs.sweep().guard();
    // A job an earlier run of this review left running (the control plane died under it) is
    // watched by nobody: it is stopped here, and its row says why.
    let survivors = jobs.stop_survivors("its watcher died with the control plane; stopped when the review ran again");
    if !survivors.is_empty() {
        eprintln!("[agent] stopped the job(s) an earlier run of {transcript_id} left running: {:?}", survivors.iter().map(|r| r.name()).collect::<Vec<_>>());
    }
    let mut tools = match runtime.as_ref() {
        Some(rt) => review_tools(rt, &cwd, bash_timeout, &jobs),
        // Tests on a host without Seatbelt exercise the model/report/transcript path; the
        // production entry point above always prepares the read-only sandbox first.
        None => {
            assert!(!sandbox_exec_available() || extra_tools.is_some(), "a reachable sandbox must be used for the review");
            permission_tools_with("read-only", None, &cwd, bash_timeout, &jobs)?
        }
    };
    if let Some(extra) = extra_tools {
        tools.extend(extra(&jobs));
    }
    tools.push(review_report_tool());
    tools.push(experiment_tool(experiments.clone()));

    let proxy = c.gateway.proxy().to_owned();
    let (proxy, bearer) = match &fake_url {
        Some(url) => (url.clone(), Bearer::Fixed("fake".to_owned())),
        None => (proxy, token),
    };
    // The reviewer is read-only, and the web tools are read-only too: they are allowed here.
    // Its model entry is built text-only, so an image is described by type and size.
    tools.extend(crate::web::web_tools(crate::web::WebAccess::new(&proxy, bearer.clone(), false)));
    // The output-token limit, thinking format and effort map the model's provider declares,
    // read from the gateway's catalogue with this round's token; a fake model or a model the
    // catalogue does not list keeps the defaults.
    let settings = match &fake_url {
        Some(_) => crate::services::ModelSettings::default(),
        None => c.gateway.model_settings(model_id, &bearer.presented().await).await,
    };
    let model = gateway_model(model_id, &proxy, false, &settings);
    // One model request may stream for as long as the review is allowed. An explicit
    // wall-clock limit also bounds the HTTP client; otherwise the stall detector decides.
    let http = crate::http::client_with_timeout(timeout_s.map(|t| Duration::from_secs(t.saturating_add(60))))?;
    let provider = gateway_provider(model.clone(), &settings, bearer, http, None);
    let role_prompt = input.role_prompt.trim();
    let budget = match timeout_s {
        Some(t) => format!(
            "You have {t} s for this review: read the spec and the changed files first, keep the code reading \
             to what the spec touches, and report within the time you have."
        ),
        None => "Read the spec and the changed files first, keep the code reading to what the spec touches, and report as soon as you can."
            .to_owned(),
    };
    let system_prompt = if role_prompt.is_empty() { budget } else { format!("{role_prompt}\n\n{budget}") };
    let trim = crate::trim::TrimState::new(crate::history::estimate_tokens(&system_prompt), settings.context_window, settings.max_output_tokens);
    let storage = JsonlSessionStorage::load(
        transcript_fs(&cwd),
        &transcript.to_string_lossy(),
        Arc::new(SystemClock),
        Arc::new(DefaultIdGenerator::new()),
    )
    .await
    .map_err(|e| anyhow::anyhow!("cannot open transcript {}: {e}", transcript.display()))?;
    let hs = HarnessSession::new(Arc::new(storage), None);
    let prior_entries: Vec<Entry> = match (&input.continuation, &input.retry_note) {
        (Some(cont), None) if cont.prior_round > 0 && cont.prior_round != round => {
            let prior_path = task_round_transcript_path(&c.data_dir, &input.task, "review", cont.prior_round);
            crate::history::transcript_entries(&prior_path).await.unwrap_or_else(|e| {
                eprintln!("[review] could not read prior review transcript {}: {e}", prior_path.display());
                Vec::new()
            })
        }
        _ => Vec::new(),
    };
    if input.retry_note.is_none() {
        if !prior_entries.is_empty() {
            let prior_messages = build_session_context(&prior_entries, &SessionContextBuildOptions::default()).messages;
            for message in prior_messages {
                if let Err(e) = hs.append_message(message).await {
                    eprintln!("[review] could not seed prior review history into {}: {e}", transcript.display());
                    break;
                }
            }
        }
        let heads = heads_of(&input.worktrees);
        if let Err(e) = hs.append_custom_entry(REVIEW_HEADS_ENTRY, Some(json!({ "round": round, "heads": heads }))).await {
            eprintln!("[review] could not record reviewed heads in {}: {e}", transcript.display());
        }
    }
    trim.set_session(&hs);
    tools.push(trim.context_edit());
    let (emitter, mut rx) = BroadcastEmitter::new(2048);
    let waits = Arc::new(Waits::new(Arc::new(emitter)));
    let harness = match AgentHarness::create(AgentHarnessOptions {
        model: model.clone(),
        thinking_level: thinking_level(&input.thinking),
        tools: tools.into_iter().map(HarnessTool::new).collect(),
        system_prompt: Some(system_prompt),
        session: hs,
        models: vec![provider],
        allow_existing_session: true,
        agent_emitter: Some(waits.clone()),
        transform_context: Some(trim.hook()),
        ..Default::default()
    })
    .await
    {
        Ok(h) => h,
        Err(e) => {
            remove_transcript_lock(&transcript);
            bail!("harness: {e}");
        }
    };
    waits.set_harness(&harness);

    let prompt = if let Some(note) = &input.retry_note {
        infra_retry_prompt(note)
    } else {
        let base = prompt(input, &repos, &changed, &cwd);
        match &input.continuation {
            Some(cont) => {
                let deltas = repo_deltas(&input.worktrees, &prior_entries);
                format!("{base}{}", re_review_section(cont, &delta_section(&deltas, REVIEW_DELTA_MAX_BYTES)))
            }
            None => base,
        }
    };
    let h = harness.clone();
    // `None` while the runner waits for a job with no run in flight (the stall detector
    // rests then: nothing is in flight to be stuck).
    let mut run: Option<RunHandle> = Some(tokio::spawn(async move { h.prompt_text(&prompt, Vec::new()).await }));
    let mut stop_reason: Option<String> = None;
    let mut joined = None;
    let mut turns = 0i64;
    let mut tokens = 0u64;
    let mut last_text = String::new();
    let mut report = None;
    let mut job_exits: crate::jobs::JobExits = BTreeMap::new();
    let mut changes = jobs.subscribe();
    let wall_clock = timeout_s;
    let deadline = async move {
        match wall_clock {
            Some(t) => tokio::time::sleep(Duration::from_secs(t)).await,
            None => std::future::pending::<()>().await,
        }
    };
    tokio::pin!(deadline);
    let stall_s = input.stall_s.max(1);
    let stall = tokio::time::sleep(Duration::from_secs(stall_s));
    tokio::pin!(stall);
    let mut beat = tokio::time::interval(Duration::from_secs(10));
    beat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    beat.tick().await;
    let mut stop_tick = tokio::time::interval(Duration::from_millis(500));
    stop_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut silent = |_: crate::turn::StreamEvent| {};
    loop {
        let mut progress = false;
        let mut run_ended = false;
        let mut job_changed = false;
        let mut over = false;
        tokio::select! {
            result = await_run(run.as_mut()), if run.is_some() => {
                joined = Some(result);
                run_ended = true;
            }
            _ = &mut deadline => {
                let t = timeout_s.unwrap_or(1).max(1);
                stop_reason = Some(format!("review timed out after {t} s"));
                let _ = harness.stop_preserving_queue();
                // The run gets ten seconds to stop; a runner waiting for a job has no run to
                // wait for (the jobs are stopped when the round closes).
                if run.is_some() {
                    match tokio::time::timeout(Duration::from_secs(10), await_run(run.as_mut())).await {
                        Ok(result) => { joined = Some(result); run_ended = true; }
                        Err(_) => {}
                    }
                }
                over = true;
            }
            _ = &mut stall, if run.is_some() => {
                stop_reason = Some(crate::types::stall_reason(stall_s));
                let _ = harness.stop_preserving_queue();
                match tokio::time::timeout(Duration::from_secs(10), await_run(run.as_mut())).await {
                    Ok(result) => { joined = Some(result); run_ended = true; }
                    Err(_) => {}
                }
                over = true;
            }
            _ = stop_tick.tick() => {
                if stop_path.exists() {
                    let _ = fs::remove_file(&stop_path);
                    stop_reason = Some("stopped by a person".to_owned());
                    let _ = harness.stop_preserving_queue();
                    if run.is_some() {
                        match tokio::time::timeout(Duration::from_secs(10), await_run(run.as_mut())).await {
                            Ok(result) => { joined = Some(result); run_ended = true; }
                            Err(_) => {}
                        }
                    }
                    over = true;
                }
            }
            _ = beat.tick(), if heartbeat.is_some() => {
                if let Err(e) = heartbeat.unwrap().record_heartbeat("running", turns.max(1)).await {
                    stop_reason = Some(format!("activity cancelled or timed out while the reviewer ran (heartbeat rejected: {e})"));
                    let _ = harness.stop_preserving_queue();
                    if run.is_some() {
                        match tokio::time::timeout(Duration::from_secs(10), await_run(run.as_mut())).await {
                            Ok(result) => { joined = Some(result); run_ended = true; }
                            Err(_) => {}
                        }
                    }
                    over = true;
                }
            }
            _ = crate::jobs::Jobs::wait_change(&mut changes) => {
                job_changed = true;
            }
            ev = rx.recv() => match ev {
                Ok(event) => {
                    // The review counts its cost and runs on: the token and turn thresholds are
                    // notice points now (261204), read once at the end, never a failure.
                    progress = fold_event(&event, &mut report, &mut turns, &mut tokens, &mut last_text);
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
        if run_ended {
            run = None;
            waits.flush().await;
        } else if over {
            // The run would not end in ten seconds: abort it.
            if let Some(h) = run.take() {
                h.abort();
                joined = Some(h.await);
            }
        }
        if over {
            break;
        }
        if run_ended {
            // The run future winning the select must not skip events it already emitted (the
            // report tool's end in particular): fold everything still queued before deciding.
            while let Ok(event) = rx.try_recv() {
                progress |= fold_event(&event, &mut report, &mut turns, &mut tokens, &mut last_text);
            }
            if report.is_some() {
                break;
            }
            // The model stopped. A job that still runs keeps the review open (the model is
            // not held: it is told when the job ends); an exit queued for the loop starts the
            // continuation that delivers it. A report ends it whatever still runs: the jobs
            // it leaves are stopped below.
            match settle_after_run(&harness, &jobs, &mut job_exits, &mut silent).await {
                After::Run => {
                    run = Some(continue_run(&harness));
                    stall.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(stall_s));
                }
                After::Wait => {}
                After::Ended => break,
            }
        } else if job_changed {
            if run.is_some() {
                deliver_exits(&harness, &jobs, &mut job_exits, &mut silent).await;
                progress = true;
            } else {
                match settle_after_run(&harness, &jobs, &mut job_exits, &mut silent).await {
                    After::Run => {
                        run = Some(continue_run(&harness));
                        stall.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(stall_s));
                    }
                    After::Wait => {}
                    After::Ended => break,
                }
            }
        }
        if progress {
            // The heartbeat's payload follows the round's progress; the heartbeat itself is
            // sent by the control plane's own task, so this call does not send anything.
            if let Some(h) = heartbeat {
                let _ = h.record_heartbeat("running", turns.max(1)).await;
            }
            stall.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(stall_s));
        }
    }
    // A break with the run still in flight (the event stream closed under it): wait for the
    // run itself, as before jobs; the transcript is never released under a running loop.
    if joined.is_none() {
        if let Some(h) = run.take() {
            joined = Some(h.await);
        }
    }
    let result = joined;
    waits.flush().await;
    let figures = waits.figures();
    // The review's cost is counted, never a failure: a review that passed its notice threshold
    // records ONE line in its own transcript and its status is whatever it reported (261204).
    if let Some(line) = crate::types::cost_notice("review", tokens, turns, input.token_budget, input.turn_budget) {
        if let Err(e) = crate::transcript::append_round_notice(&harness, &line).await {
            eprintln!("[review] round {round} of task {}: the cost notice could not be written: {e:#}", input.task);
        }
    }
    // The review is over: a job still running is stopped, and an exit the loop never took is
    // kept in the transcript as a queued message.
    close_jobs(&harness, &jobs, job_exits, "the review ended", &mut silent).await;
    let processes_stopped = jobs.sweep().stopped();
    release_harness(&harness, &transcript).await;
    experiments.dispose();
    drop(runtime);

    let (status, findings, notes, report) = if let Some(reason) = stop_reason {
        // The stall detector, the wall clock, a person's stop marker, a rejected heartbeat.
        let cause = round_cause(&reason);
        ("failed".to_owned(), Vec::new(), Vec::new(), json!({"summary": reason, "wait_reason": reason, "cause": cause}))
    } else {
        match result {
            Some(Ok(Ok(result))) => match result.outcome {
                HarnessRunOutcome::Completed { .. } => match report.as_ref().and_then(normalize_report) {
                    Some((status, findings, notes, report)) => (status, findings, notes, report),
                    None => (
                        "failed".to_owned(),
                        Vec::new(),
                        Vec::new(),
                        json!({"summary": if last_text.is_empty() {
                            "The reviewer ended without a valid review_report.".to_owned()
                        } else {
                            format!("The reviewer ended without a valid review_report. Last assistant text: {}", last_text.chars().take(300).collect::<String>())
                        }, "cause": RoundCause::Agent}),
                    ),
                },
                HarnessRunOutcome::Aborted { .. } => (
                    "failed".to_owned(),
                    Vec::new(),
                    Vec::new(),
                    json!({"summary": "The reviewer run was aborted.", "cause": RoundCause::Agent}),
                ),
                // `interrupted` is the harness's own word for a run the process did not see
                // to the end; anything else is read from the message.
                HarnessRunOutcome::Failed { error, .. } => {
                    ("failed".to_owned(), Vec::new(), Vec::new(), json!({"summary": format!("review: {}", error.message), "cause": run_failure_cause(&error.code, &error.message)}))
                }
                HarnessRunOutcome::Suspended { .. } => (
                    "failed".to_owned(),
                    Vec::new(),
                    Vec::new(),
                    json!({"summary": "review: the run suspended", "cause": RoundCause::Agent}),
                ),
            },
            Some(Ok(Err(e))) => ("failed".to_owned(), Vec::new(), Vec::new(), json!({"summary": format!("review: {e}"), "cause": RoundCause::Agent})),
            Some(Err(e)) => ("failed".to_owned(), Vec::new(), Vec::new(), json!({"summary": format!("review: {e}"), "cause": RoundCause::Agent})),
            None => ("failed".to_owned(), Vec::new(), Vec::new(), json!({"summary": "review: the run did not finish", "cause": RoundCause::Agent})),
        }
    };

    Ok(ReviewRoundOut {
        status,
        findings,
        notes,
        report: {
            let mut report = report;
            report["processes_stopped"] = processes_stopped;
            report["trims"] = trim.report();
            report
        },
        session: transcript.to_string_lossy().into_owned(),
        turns,
        transcript,
        waits: figures,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delta_section_lists_every_repo_and_states_truncation_without_cutting_file_lists() {
        let deltas = vec![
            RepoDelta {
                repo: "app".into(),
                from: "111111111111abcd".into(),
                to: "222222222222abcd".into(),
                changed_files: vec!["M\tcalc.py".into(), "A\tnew file.rs".into()],
                diff: format!("diff --git a/calc.py b/calc.py\n{}", "+line\n".repeat(20_000)),
                note: None,
            },
            RepoDelta {
                repo: "web".into(),
                from: "333333333333abcd".into(),
                to: "444444444444abcd".into(),
                changed_files: vec!["M\tui.ts".into()],
                diff: "diff --git a/ui.ts b/ui.ts\n+hello\n".into(),
                note: None,
            },
        ];
        let out = delta_section(&deltas, 8_000);
        assert!(out.len() <= 8_000, "delta section respects byte cap: {}", out.len());
        assert!(out.contains("### app") && out.contains("### web"), "{out}");
        assert!(out.contains("M\tcalc.py") && out.contains("A\tnew file.rs") && out.contains("M\tui.ts"), "all changed files still listed");
        assert!(out.contains("delta diff truncated"), "truncation is stated explicitly");
        assert!(out.contains("```diff\n"));

        let unicode = RepoDelta {
            repo: "uni".into(),
            from: "a".repeat(40),
            to: "b".repeat(40),
            changed_files: vec!["A\té".into()],
            diff: "é".repeat(10_000),
            note: None,
        };
        let capped = delta_section(&[unicode], 2_500);
        assert!(capped.len() <= 2_500, "unicode truncation never panics and stays within cap");
    }

    #[test]
    fn delta_section_keeps_small_diffs_whole() {
        let d = RepoDelta {
            repo: "app".into(),
            from: "a".repeat(40),
            to: "b".repeat(40),
            changed_files: vec!["M\tcalc.py".into()],
            diff: "-old\n+new\n".into(),
            note: None,
        };
        let out = delta_section(&[d], REVIEW_DELTA_MAX_BYTES);
        assert!(out.contains("-old\n+new\n"));
        assert!(!out.contains("truncated"));
    }

    #[test]
    fn delta_section_stays_under_cap_and_keeps_repo_lists_when_headers_exceed_cap() {
        let deltas: Vec<RepoDelta> = (0..4).map(|i| RepoDelta {
            repo: format!("repo{i}"),
            from: "1".repeat(40),
            to: "2".repeat(40),
            changed_files: (0..20).map(|j| format!("M\tsrc/very/long/directory/name/component_{j}_file.rs")).collect(),
            diff: "+x\n".repeat(5_000),
            note: Some("prior review HEAD missing; comparing from base".into()),
        }).collect();
        for cap in [0, 40, 150, 500, 1_200, 2_400] {
            let out = delta_section(&deltas, cap);
            assert!(out.len() <= cap, "cap {cap} overshot by {} bytes", out.len() as i64 - cap as i64);
            assert!(!out.contains("the changed file list above is complete"), "never claim a list is complete when headers were clipped: {out}");
        }
        let roomy = delta_section(&deltas, 2_400);
        for i in 0..4 {
            assert!(roomy.contains(&format!("### repo{i}")), "every repo still gets a section: {roomy}");
        }
        assert!(roomy.contains("file list truncated to fit byte cap"));
        assert!(roomy.contains("diff bodies omitted"));
    }
}

#[cfg(test)]
mod conflict_prompt_tests {
    use super::*;

    #[test]
    fn prompt_carries_the_conflict_focus_paths_and_delta_diff_only_when_present() {
        let mut input = ReviewIn {
            task: "t".into(), project: "p".into(), round: 2, timeout_s: None,
            stall_s: 60, token_budget: 1000, turn_budget: 50,
            worktrees: vec![], repos: vec![], spec: "spec".into(),
            verifications: vec![], layout: String::new(), role: "reviewer".into(),
            role_prompt: "role".into(), model: "m".into(), fallback: vec![],
            thinking: "low".into(), permission: "read-only".into(), run_dir: "/tmp/r".into(),
            continuation: None,
            retry_note: None,
            conflict_resolution: None,
        };
        let cwd = Path::new("/tmp/r");
        let plain = prompt(&input, &[], &BTreeMap::new(), cwd);
        assert!(!plain.contains("Conflict-resolution review focus"));
        input.conflict_resolution = Some(crate::types::ConflictResolutionReview {
            paths: vec!["app:src/lib.rs".into(), "core:src/main.rs".into()],
            delta_diff: "--- a/src/lib.rs\n+++ b/src/lib.rs\n+resolved".into(),
            truncated: true,
        });
        let focused = prompt(&input, &[], &BTreeMap::new(), cwd);
        assert!(focused.starts_with(&plain[..200]));
        assert!(focused.contains("both sides' intent were kept per spec"));
        assert!(focused.contains("clean review and green verification are still required"));
        assert!(focused.contains("- app:src/lib.rs") && focused.contains("- core:src/main.rs"));
        assert!(focused.contains("+resolved") && focused.contains("truncated at the size cap"));
    }
}
