//! Task history: one Markdown file per task, written by the control plane when the task
//! closes (completed or canceled). Pure rendering here; the writer decides the location.
#![allow(unreachable_pub)]
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use serde_json::Value;

use sandbar_agent::waits::WaitKind;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RebaseChecks {
    RunAgain,
    Stood { earned_on: String },
    NotRunAgain,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryRebase {
    pub repo: String,
    pub branch: String,
    pub approved: String,
    pub rebased: String,
    pub onto: String,
    pub checks: RebaseChecks,
}

/// Everything the history needs, already gathered from the store.
#[derive(Debug, Clone, Default)]
pub struct HistoryFacts {
    pub task_id: String,
    pub project: String,
    pub title: String,
    pub desc: String,
    pub spec_files: Vec<String>,
    pub close_state: String,
    pub cancel_reason: Option<String>,
    /// The reason a task stopped for a person after a red verification (the rework limit),
    /// kept even when the person later rejected or the task was canceled.
    pub stopped_for_person: Option<String>,
    /// (repo, branch, base_commit, commit Option)
    pub worktrees: Vec<(String, String, String, Option<String>)>,
    pub rebases: Vec<HistoryRebase>,
    /// (kind, status, elapsed_s, tokens Option, round Option)
    pub activities: Vec<(String, String, Option<f64>, Option<Value>, Option<i64>)>,
    pub agent_summary: Option<String>,
    pub agent_files_changed: Vec<String>,
    pub agent_open_questions: Vec<String>,
    pub agent_session: Option<String>,
    /// The model the agent ran with; empty when it is not known.
    pub model: String,
    pub model_switches: Vec<String>,
    pub model_rounds: Vec<crate::fallback::RoundSource>,
    /// Who signed the landing approval: the bot's own name, or `host` for a person
    /// (261204-xLfa). Absent when the workflow asked for no approval.
    pub approved_by: Option<String>,
    /// The task ran no checks (the `land-only` workflow): said in the first lines.
    pub no_checks: bool,
    /// (repo, why) for repositories a `land-only` task examined and did not land.
    pub skipped: Vec<(String, String)>,
    /// Repositories a task landed that declare no verification item: their land row and this
    /// history say so instead of pretending a green row existed.
    pub unverified: Vec<String>,
    /// The review rounds, with each finding's disposition (fixed, not a problem, open) and
    /// the non-blocking notes kept apart from the findings.
    pub review_rounds: Vec<crate::types::ReviewRoundView>,
    /// "no reviewer role; not reviewed" when the workflow skipped the review, else absent.
    pub review_note: Option<String>,
}

/// The sentence a landing row and the history use for a repository with no verification item.
pub const NO_VERIFICATION_NOTE: &str = "no verification declared for this repository";

/// The token totals of a history file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TokenTotals {
    pub input: u64,
    pub output: u64,
    pub cached: u64,
}

impl TokenTotals {
    pub fn add(&mut self, tokens: Option<&Value>) {
        let Some(t) = tokens else { return };
        self.input += t.get("input").and_then(Value::as_u64).unwrap_or(0);
        self.output += t.get("output").and_then(Value::as_u64).unwrap_or(0);
        self.cached += t.get("cached").and_then(Value::as_u64).unwrap_or(0);
    }
}

/// The facts the front matter carries. `include_facts` is false only for a history file whose
/// task is no longer in the store: it then keeps just the document keys and a comment.
#[derive(Debug, Clone, Default)]
pub struct HistoryMeta {
    pub title: String,
    pub status: Option<String>,
    pub updated: String,
    pub task: String,
    pub project: String,
    pub closed_at: String,
    pub model: String,
    pub commits: Vec<String>,
    pub approved_by: Option<String>,
    pub duration_s: f64,
    pub tokens: TokenTotals,
    pub tags: Vec<String>,
    pub comment: Option<String>,
    pub include_facts: bool,
}

fn yaml_plain(s: &str) -> bool {
    let starts_special = s.chars().next().is_some_and(|c| "-?:,[]{}#&*!|>'\"%@`".contains(c));
    !s.is_empty()
        && s == s.trim()
        && !starts_special
        && !s.chars().any(|c| matches!(c, '\n' | '\r' | '\t'))
        && !s.contains(": ")
        && !s.contains(" #")
        && !s.chars().any(|c| matches!(c, '[' | ']' | '{' | '}' | ','))
}

fn yaml_scalar(s: &str) -> String {
    if yaml_plain(s) {
        s.to_owned()
    } else {
        serde_json::to_string(s).unwrap_or_else(|_| format!("\"{}\"", s.replace('"', "\\\"")))
    }
}

fn yaml_list(items: &[String]) -> String {
    let each: Vec<String> = items.iter().map(|x| yaml_scalar(x)).collect();
    format!("[{}]", each.join(", "))
}

/// Render the YAML front matter of a history file.
pub fn history_front_matter(m: &HistoryMeta) -> String {
    let mut o = String::from("---\n");
    o.push_str(&format!("title: {}\n", yaml_scalar(&m.title)));
    o.push_str("category: history\n");
    if let Some(status) = &m.status {
        o.push_str(&format!("status: {}\n", yaml_scalar(status)));
    }
    o.push_str(&format!("updated: {}\n", yaml_scalar(&m.updated)));
    o.push_str(&format!("tags: {}\n", yaml_list(&m.tags)));
    if let Some(comment) = &m.comment {
        o.push_str(&format!("# {}\n", comment.replace('\n', " ")));
    }
    if m.include_facts {
        o.push_str(&format!("task: {}\n", yaml_scalar(&m.task)));
        o.push_str(&format!("project: {}\n", yaml_scalar(&m.project)));
        o.push_str(&format!("closed_at: {}\n", yaml_scalar(&m.closed_at)));
        o.push_str(&format!("model: {}\n", yaml_scalar(&m.model)));
        o.push_str(&format!("commits: {}\n", yaml_list(&m.commits)));
        if let Some(by) = &m.approved_by {
            o.push_str(&format!("approved_by: {}\n", yaml_scalar(by)));
        }
        o.push_str(&format!("duration_s: {:.2}\n", m.duration_s));
        o.push_str(&format!(
            "tokens: {{input: {}, output: {}, cached: {}}}\n",
            m.tokens.input, m.tokens.output, m.tokens.cached
        ));
    }
    o.push_str("---\n\n");
    o
}

/// The facts of a just-closed task, in the shape the front matter uses.
pub fn facts_meta(f: &HistoryFacts, now: chrono::DateTime<chrono::Utc>) -> HistoryMeta {
    let mut totals = TokenTotals::default();
    let mut duration_s = 0.0;
    for (kind, _status, elapsed, tokens, _round) in &f.activities {
        totals.add(tokens.as_ref());
        if kind == "agent" || kind.starts_with("verify") {
            duration_s += elapsed.unwrap_or(0.0);
        }
    }
    let commits = f
        .worktrees
        .iter()
        .filter_map(|(repo, _branch, _base, commit)| commit.as_ref().filter(|c| !c.is_empty()).map(|c| format!("{repo}:{c}")))
        .collect();
    HistoryMeta {
        title: f.title.clone(),
        status: Some(f.close_state.clone()),
        updated: now.format("%Y-%m-%d").to_string(),
        task: f.task_id.clone(),
        project: f.project.clone(),
        closed_at: now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        model: f.model.clone(),
        commits,
        approved_by: f.approved_by.clone(),
        duration_s,
        tokens: totals,
        tags: Vec::new(),
        comment: None,
        include_facts: true,
    }
}

/// One repository's kept work, for the history. `note` is set when no branch could be kept
/// (the task branch already pointed at a commit this task did not produce, or git failed).
#[derive(Debug, Clone, Default)]
pub struct KeptBranch {
    pub repo: String,
    pub branch: String,
    pub sha: String,
    pub note: Option<String>,
}

/// The sentence a reader of a `land-only` history cannot miss.
pub const NO_CHECKS_SENTENCE: &str = "Landed from a session without checks: no agent run, no verification, no approval.";

/// The five-column commit body of a landing, as land-only writes it.
pub fn land_only_body(title: &str, desc: &str) -> String {
    format!("What: {title}\nWhy: {}\nEvidence: landed from a session without checks\nRulings: none\nLeftovers: none", desc.trim())
}

fn yyyymm(now: chrono::DateTime<chrono::Utc>) -> String {
    now.format("%Y%m").to_string()
}

/// Relative path of the history file for a task closing now: `<yyyymm>/<task-id>.md`.
pub fn relative_path(task_id: &str, now: chrono::DateTime<chrono::Utc>) -> PathBuf {
    PathBuf::from(yyyymm(now)).join(format!("{task_id}.md"))
}

fn esc(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}

fn elapsed_cell(elapsed: f64, tokens: Option<&Value>) -> String {
    let waited = tokens.and_then(|t| t.get("wait_s")).and_then(Value::as_f64).filter(|w| *w > 0.0);
    match waited {
        Some(waited) => {
            let waits = tokens.and_then(|t| t.get("waits")).map(wait_words).unwrap_or_default();
            let waits = if waits.is_empty() { String::new() } else { format!(": {waits}") };
            format!("{elapsed:.2} ({waited:.2} s waiting{waits})")
        }
        None => format!("{elapsed:.2}"),
    }
}

fn wait_words(waits: &Value) -> String {
    let Some(counts) = waits.as_object() else { return String::new() };
    [(WaitKind::Retry, "retry", "retries"), (WaitKind::TransportFallback, "transport fallback", "transport fallbacks"), (WaitKind::ThrottleWait, "throttle wait", "throttle waits")]
        .into_iter()
        .filter_map(|(kind, one, many)| {
            let n = counts.get(kind.as_str())?.as_u64().filter(|n| *n > 0)?;
            Some(format!("{n} {}", if n == 1 { one } else { many }))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn waited_s(activities: &[(String, String, Option<f64>, Option<Value>, Option<i64>)]) -> f64 {
    activities.iter().filter_map(|(_, _, _, tokens, _)| tokens.as_ref().and_then(|t| t.get("wait_s")).and_then(Value::as_f64)).filter(|w| *w > 0.0).sum()
}

/// Render the Markdown document, with front matter dated now.
pub fn render(f: &HistoryFacts) -> String {
    render_at(f, &[], chrono::Utc::now())
}

/// Render the Markdown document with the branches the close kept (or could not keep).
pub fn render_with_kept(f: &HistoryFacts, kept: &[KeptBranch]) -> String {
    render_at(f, kept, chrono::Utc::now())
}

/// Render the complete file: front matter for `now`, then the body exactly as before.
pub fn render_at(f: &HistoryFacts, kept: &[KeptBranch], now: chrono::DateTime<chrono::Utc>) -> String {
    let mut o = history_front_matter(&facts_meta(f, now));
    o.push_str(&render_body(f, kept));
    o
}

/// The Markdown body, without front matter.
pub fn render_body(f: &HistoryFacts, kept: &[KeptBranch]) -> String {
    let mut o = String::new();
    o.push_str(&format!("# Task {} — {}\n\n", f.task_id, f.title));
    o.push_str(&format!("- project: {}\n- close_state: **{}**\n", f.project, f.close_state));
    if f.no_checks {
        o.push_str(&format!("\n> **{NO_CHECKS_SENTENCE}**\n"));
    }
    if let Some(r) = &f.cancel_reason {
        o.push_str(&format!("- canceled because: {}\n", r));
    }
    if let Some(r) = &f.stopped_for_person {
        o.push_str(&format!("- stopped for a person after a red verification: {r}\n"));
    }
    o.push_str("\n## What was asked\n\n");
    o.push_str(&format!("{}\n", f.desc.trim()));
    if !f.spec_files.is_empty() {
        o.push_str("\nSpec files:\n");
        for s in &f.spec_files {
            o.push_str(&format!("- `{s}`\n"));
        }
    }
    o.push_str("\n## What was done\n\n");
    if f.no_checks {
        o.push_str("_Nothing was run: no agent, no verification. Uncommitted work found in the checkout(s) was committed as it was._\n");
    } else {
        match &f.agent_summary {
            Some(s) if !s.trim().is_empty() => o.push_str(&format!("{}\n", s.trim())),
            _ => o.push_str("_No agent report was produced._\n"),
        }
    }
    if !f.agent_files_changed.is_empty() {
        o.push_str("\nFiles changed by the agent:\n");
        for s in &f.agent_files_changed {
            o.push_str(&format!("- `{s}`\n"));
        }
    }
    if !f.agent_open_questions.is_empty() {
        o.push_str("\nOpen questions:\n");
        for s in &f.agent_open_questions {
            o.push_str(&format!("- {}\n", s));
        }
    }
    if let Some(s) = &f.agent_session {
        o.push_str(&format!("\nAgent session: `{s}`\n"));
    }
    o.push_str("\nLanded commit per repository:\n");
    for (repo, branch, base, commit) in &f.worktrees {
        match commit {
            Some(c) => o.push_str(&format!("- `{repo}` (`{branch}`): landed `{c}` (base `{base}`)\n")),
            None => o.push_str(&format!("- `{repo}` (`{branch}`): not landed (base `{base}`)\n")),
        }
    }
    for k in kept {
        match &k.note {
            Some(note) => o.push_str(&format!("- Work NOT kept on branch {} in {}: {note}\n", k.branch, k.repo)),
            None => o.push_str(&format!("- Work kept on branch {} in {} at {}\n", k.branch, k.repo, k.sha)),
        }
    }
    for (repo, why) in &f.skipped {
        let branch = f.worktrees.iter().find(|(r, ..)| r == repo).map(|(_, b, ..)| b.as_str()).unwrap_or("-");
        o.push_str(&format!("- `{repo}` (`{branch}`): skipped: {why}\n"));
    }
    if !f.rebases.is_empty() {
        o.push_str("\n## Rebase\n\n");
        let mut moved: Vec<String> = Vec::new();
        for r in &f.rebases {
            let line = format!("`{}` had moved to `{}`", r.branch, r.onto);
            if !moved.contains(&line) {
                moved.push(line);
            }
        }
        o.push_str(&format!("{} while the task waited to land. The change was rebased onto the tip that moved.\n", moved.join(" and ")));
        if f.rebases.iter().all(|r| matches!(r.checks, RebaseChecks::RunAgain)) {
            o.push_str("Every verification was run again on the rebased tree.\n");
        }
        if f.rebases.iter().all(|r| matches!(r.checks, RebaseChecks::Stood { .. })) {
            o.push_str("On a bot's own branch the checks the task had earned stand for the landing: nothing was run again on the rebased tree, and the merge ticket measures the whole branch before anything reaches the project's branch.\n");
        }
        for r in &f.rebases {
            o.push_str(&format!("- `{}` (`{}`): the approved commit `{}` was rebased onto `{}` as `{}`", r.repo, r.branch, r.approved, r.onto, r.rebased));
            match &r.checks {
                RebaseChecks::RunAgain => o.push_str("; the checks were run again on the rebased tree.\n"),
                RebaseChecks::Stood { earned_on } => o.push_str(&format!("; the checks were earned on `{earned_on}` and were not run again on the rebased tree.\n")),
                RebaseChecks::NotRunAgain => o.push_str("; the checks were not run again on the rebased tree.\n"),
            }
        }
    }
    o.push_str("\n## Verification\n\n");
    let verifies: Vec<_> = f.activities.iter().filter(|(k, ..)| k.starts_with("verify")).collect();
    if verifies.is_empty() {
        if f.unverified.is_empty() {
            o.push_str(if f.no_checks { "_No verification was run (land-only: no checks by design)._\n" } else { "_No verification was run._\n" });
        }
    } else {
        o.push_str("| item | verdict | elapsed s |\n|---|---|---|\n");
        for (kind, status, elapsed, ..) in &verifies {
            let item = kind.split(':').nth(1).unwrap_or(kind);
            o.push_str(&format!("| {} | {} | {} |\n", esc(item), esc(status), elapsed.map(|e| format!("{e:.2}")).unwrap_or_default()));
        }
    }
    for repo in &f.unverified {
        o.push_str(&format!("- `{repo}`: {NO_VERIFICATION_NOTE}.\n"));
    }
    o.push_str("\n## Review\n\n");
    if let Some(note) = &f.review_note {
        o.push_str(&format!("- {note}\n"));
    }
    if f.review_rounds.is_empty() {
        if f.review_note.is_none() {
            o.push_str("_No review round ran._\n");
        }
    } else {
        for r in &f.review_rounds {
            let blocking = r.findings.iter().filter(|x| x.finding.blocking).count();
            // Everything that does not block is a note: the reviewer's separate `notes` list
            // plus any non-blocking finding an older round still carried in `findings`.
            let notes = r.notes.len() + r.findings.iter().filter(|x| !x.finding.blocking).count();
            let note_word = if notes == 1 { "note" } else { "notes" };
            o.push_str(&format!("### Round {} — {} ({blocking} blocking, {notes} {note_word})\n\n", r.round, r.status));
            if r.findings.is_empty() && r.notes.is_empty() {
                o.push_str("_No findings._\n");
            }
            for x in &r.findings {
                let where_ = if x.finding.file.is_empty() { "-".to_owned() } else { format!("{}:{}", x.finding.file, x.finding.line) };
                let disposition = x.disposition.as_deref().filter(|d| !d.trim().is_empty()).unwrap_or("open");
                let disposition = match &x.answer {
                    Some(a) if !a.trim().is_empty() => format!("{disposition} ({a})"),
                    _ => disposition.to_owned(),
                };
                o.push_str(&format!(
                    "- [{}] {} — {where_} — {}\n",
                    if x.finding.blocking { "blocking" } else { "non-blocking" },
                    x.finding.title,
                    disposition
                ));
                if !x.finding.detail.trim().is_empty() {
                    o.push_str(&format!("  {}\n", x.finding.detail.trim()));
                }
                if !x.finding.spec_quote.trim().is_empty() {
                    o.push_str(&format!("  spec: {}\n", x.finding.spec_quote.trim()));
                }
                if !x.finding.reproduction.trim().is_empty() {
                    o.push_str(&format!("  reproduction: {}\n", x.finding.reproduction.trim()));
                }
            }
            if !r.notes.is_empty() {
                o.push_str("\nNotes (non-blocking):\n");
                for n in &r.notes {
                    let where_ = if n.note.file.is_empty() { "-".to_owned() } else { format!("{}:{}", n.note.file, n.note.line) };
                    o.push_str(&format!("- {} — {where_}\n", n.note.title));
                    if !n.note.detail.trim().is_empty() {
                        o.push_str(&format!("  {}\n", n.note.detail.trim()));
                    }
                    if !n.note.spec_quote.trim().is_empty() {
                        o.push_str(&format!("  spec: {}\n", n.note.spec_quote.trim()));
                    }
                    if !n.note.reproduction.trim().is_empty() {
                        o.push_str(&format!("  reproduction: {}\n", n.note.reproduction.trim()));
                    }
                }
            }
            o.push('\n');
        }
    }
    if !f.model_switches.is_empty() || !f.model_rounds.is_empty() {
        o.push_str("\n## Model\n\n");
        for round in &f.model_rounds {
            let on = if round.sources.is_empty() { String::new() } else { format!(" on {}", round.sources.join(", ")) };
            let model = if round.model.is_empty() { "-" } else { round.model.as_str() };
            o.push_str(&format!("- round {}: {model}{on}\n", round.round));
            for moved in &round.moved_from {
                o.push_str(&format!("  - moved from {} ({})\n", moved.from, moved.why));
            }
        }
        for line in &f.model_switches {
            o.push_str(&format!("- {line}\n"));
        }
    }
    o.push_str("\n## Cost\n\n");
    let (mut secs, mut ti, mut to, mut tc) = (0.0, 0u64, 0u64, 0u64);
    o.push_str("| step | status | elapsed s | tokens in/out/cached |\n|---|---|---|---|\n");
    for (kind, status, elapsed, tokens, ..) in &f.activities {
        secs += elapsed.unwrap_or(0.0);
        // Usage numbers only when the gateway measured them (a row cut short holds just the token id).
        let tok = match tokens.as_ref() {
            Some(t) if t.get("usage_source").and_then(Value::as_str) == Some(crate::gateway::USAGE_SOURCE_NONE) => crate::gateway::USAGE_UNKNOWN.to_owned(),
            Some(t) if t.get("input").is_some_and(|v| !v.is_null()) => format!("{}/{}/{}", t["input"], t["output"], t["cached"]),
            _ => String::new(),
        };
        if let Some(t) = tokens {
            ti += t["input"].as_u64().unwrap_or(0);
            to += t["output"].as_u64().unwrap_or(0);
            tc += t["cached"].as_u64().unwrap_or(0);
        }
        o.push_str(&format!("| {kind} | {} | {} | {tok} |\n", esc(status), elapsed.map(|e| elapsed_cell(e, tokens.as_ref())).unwrap_or_default()));
    }
    let waiting = waited_s(&f.activities);
    let waiting = if waiting > 0.0 { format!(", {waiting:.2} s of it waiting on the model") } else { String::new() };
    o.push_str(&format!("\nTotal: {secs:.2} s of activity{waiting}; tokens input {ti}, output {to}, cached {tc}.\n"));
    o
}

/// Where the file goes and who commits it.
#[derive(Debug, Clone)]
pub enum Location {
    /// Committed on the repository's checked-out branch; the commit names the record's own file
    /// under `path` and nothing else.
    Knowledge { repo_dir: PathBuf, sub_dir: PathBuf, on_branch: Option<HistoryBranch> },
    /// `<workspace>/.sandbar/history/`, not in git.
    Local(PathBuf),
}

/// A bot's task commits its history on the bot's own branch instead of the checked-out one
/// (261204-xLfa): `bot/<name>` is where the task's work landed, so the history travels with
/// it to main through the merge ticket, and main is not moved by a bot's task. The branch is
/// committed in the task's worktree, which still exists when the close writes the file.
#[derive(Debug, Clone)]
pub struct HistoryBranch {
    /// The task's worktree of the repository the history lives in.
    pub worktree: PathBuf,
    /// The branch the task landed on (`bot/<name>`).
    pub branch: String,
}

pub struct Written {
    pub path: PathBuf,
    pub committed: Option<String>,
    /// Why the commit was skipped, when it was: only the narrow cases (a merge or rebase under
    /// way, this record's own file not quiet, the same content already at HEAD, git failing, a
    /// bot branch that cannot be used). Never the state of the rest of the tree.
    pub skipped: Option<String>,
}

/// The one piece of dirt the history commit stands back from (261205-ZWox): this record's own
/// file, changed or staged before the close. The file is then neither written over nor
/// committed, and the close row says so by name. Nothing else in the tree holds the commit
/// back: it names exactly this one path, so nothing else can be captured by it.
pub const OWN_FILE_DIRTY: &str = "this task's history file had uncommitted changes; not committed";

/// Why a closed task's history was not written: the `history_error` its last close row recorded
/// (the task is closed; the file is not there). `task show` and `GET /v1/tasks/{id}` read the
/// same fact from here.
pub fn history_error(acts: &[crate::store::ActivityRow]) -> Option<String> {
    let last_close = acts.iter().rev().find(|a| a.kind == "close")?;
    last_close.result.as_ref()?.get("history_error")?.as_str().filter(|e| !e.is_empty()).map(str::to_owned)
}

/// Write the file; commit when the location says so and this record's own path is quiet.
pub fn write(f: &HistoryFacts, loc: &Location, now: chrono::DateTime<chrono::Utc>) -> anyhow::Result<Written> {
    write_with_kept(f, loc, now, &[])
}

/// Write the history with the branches the close kept (or could not keep).
pub fn write_with_kept(f: &HistoryFacts, loc: &Location, now: chrono::DateTime<chrono::Utc>, kept: &[KeptBranch]) -> anyhow::Result<Written> {
    let rel = relative_path(&f.task_id, now);
    let text = render_at(f, kept, now);
    match loc {
        Location::Local(root) => {
            let path = root.join(&rel);
            if let Some(p) = path.parent() {
                std::fs::create_dir_all(p)?;
            }
            std::fs::write(&path, &text)?;
            Ok(Written { path, committed: None, skipped: None })
        }
        Location::Knowledge { repo_dir, sub_dir, on_branch } => {
            // The history path must lie inside the repository it names: checked before the file
            // is written, so a declaration that points elsewhere leaves nothing behind
            // (261203-Uvhy: the old spelling wrote the file outside and then failed the close).
            let sub_rel = sub_dir.strip_prefix(repo_dir).with_context(|| format!("{} is not inside {}", sub_dir.display(), repo_dir.display()))?;
            // A bot's task has a branch of its own; its history goes there when that branch
            // exists, so the merge ticket carries the work and its record together and main is
            // not moved. Anything else (a person's task, a branch that does not exist) keeps
            // the checked-out branch, exactly as before.
            if let Some(hb) = on_branch.as_ref() {
                if branch_has(repo_dir, &hb.branch) {
                    // The bot's branch exists: its history goes there and nowhere else. A
                    // checked-out branch is moved only when there is no bot branch (below);
                    // a bot branch whose worktree is gone is said, not worked around, so a
                    // retry can never move main in the bot's name.
                    if !hb.worktree.join(".git").exists() {
                        let path = sub_dir.join(&rel);
                        return Ok(Written {
                            path,
                            committed: None,
                            skipped: Some(format!("bot branch {} exists but its worktree is gone; the history was not committed, and the checked-out branch was not moved", hb.branch)),
                        });
                    }
                    return write_on_branch(f, sub_dir, sub_rel, hb, now, &text);
                }
            }
            let path = sub_dir.join(&rel);
            let rel_in_repo = path.strip_prefix(repo_dir).with_context(|| format!("{} is not inside {}", path.display(), repo_dir.display()))?;
            let file = rel_in_repo.to_string_lossy().into_owned();
            // The one guard, read before anything is written (261205-ZWox): this record's own
            // path. The commit below names exactly this file (`git commit -- <file>`), so nothing
            // else in the tree can be captured by it, and nothing else holds the commit back:
            // not a dirty checkout, not another task's record left uncommitted in the path, not
            // a file a person staged. All of that is left exactly as it was found, staged or not.
            // A person editing this one record is another matter: the file is neither written
            // over nor committed, and the close says so by name.
            let own_status = crate::project::git(repo_dir, &["status", "--porcelain", "--untracked-files=all", "--", &file])?;
            if !own_status.is_empty() {
                return Ok(Written { path, committed: None, skipped: Some(OWN_FILE_DIRTY.to_owned()) });
            }
            if let Some(p) = path.parent() {
                std::fs::create_dir_all(p)?;
            }
            std::fs::write(&path, &text)?;
            // A merge or a rebase under way means somebody is working: the file stays uncommitted
            // and the activity says so.
            if crate::project::operation_in_progress(repo_dir).is_some() {
                return Ok(Written { path, committed: None, skipped: Some("repository is mid-rebase or merging; history written, commit skipped".into()) });
            }
            // The same history committed twice is recognised: the file's content already at HEAD.
            let head_version = crate::project::git(repo_dir, &["show", &format!("HEAD:{}", rel_in_repo.display())]).ok();
            if head_version.as_deref().map(str::trim_end) == Some(text.trim_end()) {
                return Ok(Written { path, committed: None, skipped: Some("this history is already committed; nothing to do".into()) });
            }
            let add = crate::project::git(repo_dir, &["add", "--", &rel_in_repo.display().to_string()]);
            if let Err(e) = add {
                return Ok(Written { path, committed: None, skipped: Some(format!("git add failed: {e}")) });
            }
            let msg = format!("history: task {} {}", f.task_id, f.close_state);
            let dir_s = repo_dir.to_string_lossy().into_owned();
            // Only this path is committed, whatever else is staged or modified in the tree.
            let out = std::process::Command::new("git")
                .args(["-C", &dir_s, "-c", "user.name=sandbar", "-c", "user.email=sandbar@localhost", "-c", "commit.gpgsign=false", "commit", "-q", "-m", &msg, "--", &file])
                .output().context("cannot run git commit")?;
            if !out.status.success() {
                let _ = crate::project::git(repo_dir, &["reset", "-q", "--", &rel_in_repo.display().to_string()]);
                return Ok(Written { path, committed: None, skipped: Some(format!("git commit failed (status {:?}): {} {}", out.status.code(), String::from_utf8_lossy(&out.stderr).trim(), String::from_utf8_lossy(&out.stdout).trim())) });
            }
            let sha = crate::project::git(repo_dir, &["rev-parse", "HEAD"])?;
            Ok(Written { path, committed: Some(sha), skipped: None })
        }
    }
}

/// Does the repository have this branch? The bot's branch is checked before the history is
/// written onto it; a branch that is not there is not created here.
fn branch_has(repo_dir: &Path, branch: &str) -> bool {
    crate::project::git(repo_dir, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).is_ok()
}

/// Commit the history file on the bot's branch, in the task's worktree (261204-xLfa).
///
/// The file is reported at the repository path it will have once the merge ticket brings the
/// branch to main, and `committed` carries the branch's new tip, so the close row says where
/// it went. Every refusal is a `skipped` reason, never a fall-back to the checked-out branch:
/// a bot's task must not move main, and the close says what happened instead.
fn write_on_branch(
    f: &HistoryFacts,
    sub_dir: &Path,
    sub_rel: &Path,
    hb: &HistoryBranch,
    now: chrono::DateTime<chrono::Utc>,
    text: &str,
) -> anyhow::Result<Written> {
    let wt = &hb.worktree;
    let rel = relative_path(&f.task_id, now);
    let path = sub_dir.join(&rel);
    let skip = |why: String| Ok(Written { path: path.clone(), committed: None, skipped: Some(why) });
    let rel_in_repo = sub_rel.join(&rel);
    let file = rel_in_repo.to_string_lossy().into_owned();
    // The one guard, as in the main checkout (261205-ZWox): this record's own path, read before
    // anything is written. The commit names this file alone, so dirt elsewhere in the worktree
    // and other records left uncommitted in the path are not its business: the worktree is left
    // exactly as it was found, staged or not.
    let Ok(own_status) = crate::project::git(wt, &["status", "--porcelain", "--untracked-files=all", "--", &file]) else {
        return skip(format!("bot branch {}: cannot read the worktree's status; history not committed", hb.branch));
    };
    if !own_status.is_empty() {
        return skip(format!("bot branch {}: {OWN_FILE_DIRTY}", hb.branch));
    }
    if crate::project::operation_in_progress(wt).is_some() {
        return skip(format!("bot branch {}: the worktree is mid-rebase or merging; history not committed", hb.branch));
    }
    // Attach the branch in the task's worktree so the commit moves the branch itself. It is
    // never checked out anywhere else (every task worktree is detached), so this is the
    // branch's own move; a branch somebody holds is left alone and the close says so.
    if crate::project::git(wt, &["checkout", "-q", &hb.branch]).is_err() {
        return skip(format!("bot branch {}: cannot check it out in the task's worktree; history not committed", hb.branch));
    }
    let head_version = crate::project::git(wt, &["show", &format!("HEAD:{file}")]).ok();
    if head_version.as_deref().map(str::trim_end) == Some(text.trim_end()) {
        return skip("this history is already committed; nothing to do".into());
    }
    let path_in_wt = wt.join(&rel_in_repo);
    if let Some(p) = path_in_wt.parent() {
        if std::fs::create_dir_all(p).is_err() || std::fs::write(&path_in_wt, text).is_err() {
            return skip(format!("bot branch {}: cannot write the history file in the worktree; history not committed", hb.branch));
        }
    }
    if crate::project::git(wt, &["add", "--", &file]).is_err() {
        let _ = std::fs::remove_file(&path_in_wt);
        return skip(format!("bot branch {}: git add failed; history not committed", hb.branch));
    }
    let msg = format!("history: task {} {}", f.task_id, f.close_state);
    let dir_s = wt.to_string_lossy().into_owned();
    // Only this path is committed, whatever else is staged or modified in the worktree.
    let out = std::process::Command::new("git")
        .args(["-C", &dir_s, "-c", "user.name=sandbar", "-c", "user.email=sandbar@localhost", "-c", "commit.gpgsign=false", "commit", "-q", "-m", &msg, "--", &file])
        .output();
    let committed = matches!(&out, Ok(o) if o.status.success());
    if !committed {
        let _ = crate::project::git(wt, &["reset", "-q", "--", &file]);
        let _ = std::fs::remove_file(&path_in_wt);
        let why = out.ok().map(|o| String::from_utf8_lossy(&o.stderr).trim().to_owned()).unwrap_or_default();
        return skip(format!("bot branch {}: git commit failed{}; history not committed", hb.branch, if why.is_empty() { String::new() } else { format!(" ({why})") }));
    }
    Ok(Written { path, committed: Some(crate::project::git(wt, &["rev-parse", "HEAD"])?), skipped: None })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> HistoryFacts {
        HistoryFacts {
            task_id: "251129-aB3d".into(),
            project: "demo".into(),
            title: "Make div return the exact quotient".into(),
            desc: "In calc.py, make div return the exact quotient as a float instead of truncating. Do not change the tests.".into(),
            spec_files: vec!["app/docs/x.md".into()],
            close_state: "canceled".into(),
            cancel_reason: Some("verification red: tests (test_div_returns_exact_quotient)".into()),
            stopped_for_person: None,
            worktrees: vec![("app".into(), "main".into(), "111".into(), None)],
            rebases: Vec::new(),
            activities: vec![
                ("agent".into(), "done".into(), Some(5.2), Some(serde_json::json!({"input":13465,"output":590,"cached":12160})), Some(5)),
                ("verify:tests".into(), "red".into(), Some(0.1), None, None),
            ],
            agent_summary: Some("Added mul; left div alone".into()),
            agent_files_changed: vec!["calc.py".into()],
            agent_open_questions: vec![],
            agent_session: Some("uuid-1".into()),
            model: "deepseek-v4-flash".into(),
            model_switches: Vec::new(),
            model_rounds: Vec::new(),
            approved_by: None,
            no_checks: false,
            skipped: Vec::new(),
            unverified: Vec::new(),
            review_rounds: Vec::new(),
            review_note: None,
        }
    }

    #[test]
    fn a_chain_move_is_one_quiet_line_in_the_history() {
        let mut f = facts();
        f.model_switches = vec!["turn 3: glm-5.4 reported its provider's usage limit (resets at 2026-12-07 06:26:18); the next round ran on deepseek-v4-flash".into()];
        let md = render(&f);
        assert!(md.contains("## Model"), "{md}");
        assert!(md.contains("- turn 3: glm-5.4 reported its provider's usage limit (resets at 2026-12-07 06:26:18); the next round ran on deepseek-v4-flash"), "{md}");
        assert!(!render(&facts()).contains("## Model"), "a task whose chain never moved gets no section");
    }

    #[test]
    fn a_history_lists_each_agent_round_on_the_source_that_ran_it_and_its_moves_under_it() {
        let mut f = facts();
        f.close_state = "completed".into();
        f.cancel_reason = None;
        f.model_rounds = vec![
            crate::fallback::RoundSource { round: 1, role: "developer".into(), model: "glm-5.4".into(), sources: vec!["zai-a/glm-5.4".into()], moved_from: Vec::new() },
            crate::fallback::RoundSource { round: 2, role: "developer".into(), model: "glm-5.4".into(), sources: vec!["zai-b/glm-5.4".into()], moved_from: vec![crate::fallback::MovedFrom { from: "zai-a/glm-5.4".into(), why: "quota".into() }] },
            crate::fallback::RoundSource { round: 3, role: "developer".into(), model: "glm-5.4".into(), sources: Vec::new(), moved_from: Vec::new() },
        ];
        f.model_switches = vec!["turn 2: glm-5.4 reported its provider's usage limit; the next round ran on deepseek-v4-flash".to_owned()];
        let md = render(&f);
        let model = md.split("## Model\n\n").nth(1).unwrap().split("## Cost").next().unwrap();
        assert_eq!(
            model,
            "- round 1: glm-5.4 on zai-a/glm-5.4\n- round 2: glm-5.4 on zai-b/glm-5.4\n  - moved from zai-a/glm-5.4 (quota)\n- round 3: glm-5.4\n- turn 2: glm-5.4 reported its provider's usage limit; the next round ran on deepseek-v4-flash\n\n",
            "each round's lines sit together in the Model section, a round the gateway answered nothing for gets no source and no move line, and the switches follow"
        );
        assert!(!render(&facts()).contains("## Model"), "a task with no round source and no switch gets no Model section");
    }

    #[test]
    fn the_cost_table_says_unknown_for_a_round_the_gateway_did_not_answer_and_adds_nothing_to_its_totals() {
        let mut f = facts();
        f.close_state = "completed".into();
        f.cancel_reason = None;
        f.activities = vec![
            ("agent".into(), "done".into(), Some(5.0), Some(serde_json::json!({"input": 100, "output": 10, "cached": 40})), Some(1)),
            ("agent".into(), "done".into(), Some(6.0), Some(serde_json::json!({"input": null, "output": null, "cached": null, "usage_source": "none"})), Some(2)),
            ("review".into(), "done".into(), Some(2.0), Some(serde_json::json!({"input": 50, "output": 5, "cached": 0, "usage_source": "gateway"})), Some(1)),
        ];
        let md = render(&f);
        assert!(md.contains("| agent | done | 5.00 | 100/10/40 |"), "{md}");
        assert!(md.contains("| agent | done | 6.00 | unknown |"), "a round whose totals are unknown is said to be unknown, never zeros: {md}");
        assert!(md.contains("| review | done | 2.00 | 50/5/0 |"), "{md}");
        assert!(md.contains("tokens input 150, output 15, cached 40."), "the unknown round adds nothing: {md}");
    }

    #[test]
    fn a_land_only_history_says_no_checks_ran_where_it_cannot_be_missed() {
        let mut f = facts();
        f.no_checks = true;
        f.close_state = "completed".into();
        f.cancel_reason = None;
        f.agent_summary = None;
        f.activities = vec![("land".into(), "green".into(), Some(0.1), None, Some(1))];
        f.worktrees[0].3 = Some("abc123".into());
        f.worktrees.push(("lib".into(), "main".into(), "111".into(), None));
        f.skipped.push(("lib".into(), "checkout is on branch \"dev\", not the landing branch \"main\"".into()));
        let md = render(&f);
        let head = md.lines().take(40).collect::<Vec<_>>().join("\n");
        assert!(head.contains(NO_CHECKS_SENTENCE), "the sentence is in the first lines:\n{head}");
        assert!(md.contains("no agent run, no verification, no approval"));
        assert!(md.contains("land-only: no checks by design"));
        assert!(!md.contains("No agent report was produced"));
        assert!(md.contains("`lib` (`main`): skipped: checkout is on branch"), "{md}");
        let checked = render(&facts());
        assert!(checked.contains("Added mul; left div alone") && !checked.contains(NO_CHECKS_SENTENCE) && !checked.contains("land-only: no checks by design"), "a checked task does not get the sentence");
    }

    #[test]
    fn the_land_only_commit_body_has_the_five_columns() {
        let b = land_only_body("Fix div", "Make div return a float.");
        assert_eq!(b, "What: Fix div\nWhy: Make div return a float.\nEvidence: landed from a session without checks\nRulings: none\nLeftovers: none");
    }

    #[test]
    fn canceled_history_says_why_and_shows_cost() {
        let md = render(&facts());
        assert!(md.contains("canceled because: verification red: tests"));
        assert!(md.contains("not landed (base `111`)"));
        assert!(md.contains("| tests | red | 0.10 |"));
        assert!(md.contains("tokens input 13465, output 590, cached 12160"));
        assert!(md.contains("Total: 5.30 s"));
        assert!(md.contains("Do not change the tests."));
        assert!(md.contains("`app/docs/x.md`"));
    }

    #[test]
    fn a_history_says_when_a_red_verification_stopped_the_task_for_a_person() {
        let mut f = facts();
        f.close_state = "completed".into();
        f.cancel_reason = None;
        f.stopped_for_person = Some("verification still red after 1 rounds: control-tests: <timeout after 1 s>".into());
        let md = render(&f);
        assert!(md.contains("- stopped for a person after a red verification: verification still red after 1 rounds: control-tests: <timeout after 1 s>"), "{md}");
    }

    #[test]
    fn completed_history_shows_the_landed_commit() {
        let mut f = facts();
        f.close_state = "completed".into();
        f.cancel_reason = None;
        f.worktrees[0].3 = Some("abc123".into());
        let md = render(&f);
        assert!(md.contains("landed `abc123` (base `111`)"));
        assert!(!md.contains("canceled because"));
    }

    fn rebase(repo: &str, branch: &str, approved: &str, rebased: &str, onto: &str, checks: RebaseChecks) -> HistoryRebase {
        HistoryRebase { repo: repo.into(), branch: branch.into(), approved: approved.into(), rebased: rebased.into(), onto: onto.into(), checks }
    }

    #[test]
    fn a_history_after_a_rebase_names_the_branch_and_commit_that_moved_and_says_the_checks_ran_again_on_the_project_s_branch() {
        let mut f = facts();
        f.close_state = "completed".into();
        f.cancel_reason = None;
        f.rebases = vec![rebase("app", "main", "approved111", "rebased222", "main333", RebaseChecks::RunAgain)];
        let md = render(&f);
        assert!(md.contains("`main` had moved to `main333` while the task waited to land. The change was rebased onto the tip that moved."), "{md}");
        assert!(md.contains("- `app` (`main`): the approved commit `approved111` was rebased onto `main333` as `rebased222`; the checks were run again on the rebased tree."), "{md}");
        assert!(md.contains("Every verification was run again on the rebased tree."), "the project's branch keeps the whole gate: {md}");
        assert!(!md.contains("stand for the landing") && !md.contains("were not run again"), "{md}");
    }

    #[test]
    fn a_history_after_a_rebase_on_a_bot_s_own_branch_names_that_branch_and_the_commit_the_checks_were_earned_on() {
        let mut f = facts();
        f.close_state = "completed".into();
        f.cancel_reason = None;
        f.rebases = vec![
            rebase("sandbar", "bot/Otter", "pgor-commit", "rebased-once", "10da70d", RebaseChecks::Stood { earned_on: "pgor-commit".into() }),
            rebase("sandbar", "bot/Otter", "rebased-once", "rebased-twice", "10da70e", RebaseChecks::Stood { earned_on: "pgor-commit".into() }),
        ];
        let md = render(&f);
        assert!(md.contains("`bot/Otter` had moved to `10da70d` and `bot/Otter` had moved to `10da70e` while the task waited to land."), "{md}");
        assert!(md.contains("- `sandbar` (`bot/Otter`): the approved commit `pgor-commit` was rebased onto `10da70d` as `rebased-once`; the checks were earned on `pgor-commit` and were not run again on the rebased tree."), "{md}");
        assert!(md.contains("- `sandbar` (`bot/Otter`): the approved commit `rebased-once` was rebased onto `10da70e` as `rebased-twice`; the checks were earned on `pgor-commit` and were not run again on the rebased tree."), "a second rebase still names the commit the checks were earned on: {md}");
        assert!(md.contains("On a bot's own branch the checks the task had earned stand for the landing: nothing was run again on the rebased tree, and the merge ticket measures the whole branch before anything reaches the project's branch."), "{md}");
        assert!(!md.contains("Every verification was run again") && !md.contains("main had moved") && !md.contains("checks were run again"), "nothing ran again and no other branch is named: {md}");
    }

    #[test]
    fn a_history_never_says_checks_ran_again_when_no_landing_followed_the_rebase() {
        let mut f = facts();
        f.rebases = vec![rebase("app", "main", "approved111", "rebased222", "main333", RebaseChecks::NotRunAgain)];
        let md = render(&f);
        assert!(md.contains("the approved commit `approved111` was rebased onto `main333` as `rebased222`; the checks were not run again on the rebased tree."), "{md}");
        assert!(!md.contains("Every verification was run again") && !md.contains("stand for the landing"), "{md}");
        f.rebases.push(rebase("lib", "bot/nightwatch", "approved444", "rebased555", "tip999", RebaseChecks::Stood { earned_on: "approved444".into() }));
        let md = render(&f);
        assert!(md.contains("`main` had moved to `main333` and `bot/nightwatch` had moved to `tip999`") && md.contains("the checks were earned on `approved444`") && !md.contains("Every verification was run again") && !md.contains("On a bot's own branch"), "a mixed task states each rebase on its own line: {md}");
    }

    #[test]
    fn a_history_says_when_a_landed_repository_had_no_verification_declared() {
        let mut f = facts();
        f.close_state = "completed".into();
        f.cancel_reason = None;
        f.worktrees[0].3 = Some("abc123".into());
        f.unverified = vec!["sandbar-gateway".into()];
        let md = render(&f);
        assert!(md.contains("`sandbar-gateway`: no verification declared for this repository"), "{md}");
    }

    #[test]
    fn the_cost_table_names_the_time_a_step_waited_on_its_model() {
        let mut f = facts();
        f.close_state = "completed".into();
        f.cancel_reason = None;
        f.activities = vec![
            ("agent".into(), "done".into(), Some(3600.0), Some(serde_json::json!({"input": 1, "output": 2, "cached": 3, "wait_s": 3000.0, "waits": {"throttle_wait": 2}})), Some(1)),
            ("review".into(), "done".into(), Some(660.0), Some(serde_json::json!({"input": 1, "output": 2, "cached": 3, "wait_s": 60.0, "waits": {"retry": 1, "throttle_wait": 1}})), Some(1)),
            ("verify:tests".into(), "green".into(), Some(10.0), None, None),
        ];
        let md = render(&f);
        assert!(md.contains("| agent | done | 3600.00 (3000.00 s waiting: 2 throttle waits) | 1/2/3 |"), "{md}");
        assert!(md.contains("| review | done | 660.00 (60.00 s waiting: 1 retry, 1 throttle wait) | 1/2/3 |"), "{md}");
        assert!(md.contains("| verify:tests | green | 10.00 |  |"), "{md}");
        assert!(md.contains("Total: 4270.00 s of activity, 3060.00 s of it waiting on the model; tokens input 2, output 4, cached 6."), "{md}");
        assert!(md.contains("duration_s: 3610.00"), "the front matter's duration is the agent's and the checks' elapsed, as before: {md}");
        let plain = render(&facts());
        assert!(plain.contains("| agent | done | 5.20 | 13465/590/12160 |"), "{plain}");
        assert!(!plain.contains("waiting"), "{plain}");
        let seconds_only = elapsed_cell(25.0, Some(&serde_json::json!({"wait_s": 6.0})));
        assert_eq!(seconds_only, "25.00 (6.00 s waiting)");
        assert_eq!(elapsed_cell(25.0, Some(&serde_json::json!({"wait_s": 0.0}))), "25.00", "no wait is no note");
    }

    #[test]
    fn the_history_file_has_front_matter_with_every_key() {
        let mut f = facts();
        f.close_state = "completed".into();
        f.cancel_reason = None;
        f.approved_by = Some("nightwatch".into());
        f.worktrees = vec![
            ("app".into(), "main".into(), "111".into(), Some("abc123".into())),
            ("lib".into(), "main".into(), "222".into(), None),
        ];
        let t = chrono::DateTime::parse_from_rfc3339("2026-11-29T10:00:00Z").unwrap().with_timezone(&chrono::Utc);
        let md = render_at(&f, &[], t);
        assert!(md.starts_with("---\ntitle: Make div return the exact quotient\ncategory: history\nstatus: completed\nupdated: 2026-11-29\ntags: []\n"), "{md}");
        assert!(md.contains("task: 251129-aB3d\nproject: demo\nclosed_at: 2026-11-29T10:00:00Z\nmodel: deepseek-v4-flash\n"), "{md}");
        assert!(md.contains("commits: [app:abc123]\n"), "only landed repositories are listed: {md}");
        assert!(md.contains("approved_by: nightwatch\n"), "the bot signed as itself: {md}");
        assert!(md.contains("duration_s: 5.30\n"), "{md}");
        assert!(md.contains("tokens: {input: 13465, output: 590, cached: 12160}\n"), "{md}");
        assert!(md.contains(&format!("---\n\n{}", render_body(&f, &[]))), "the body is unchanged after the front matter");
    }

    #[test]
    fn a_history_records_the_review_rounds_findings_and_dispositions() {
        let mut f = facts();
        f.close_state = "completed".into();
        f.cancel_reason = None;
        let finding = crate::types::ReviewFinding { blocking: true, file: "calc.py".into(), line: 7, title: "div still truncates".into(), detail: "the quotient is rounded down".into(), spec_quote: "return the exact quotient".into(), reproduction: "python3 -m unittest".into() };
        let answered = crate::types::ReviewFindingView {
            round: 1,
            finding: finding.clone(),
            disposition: Some("fixed".into()),
            answer: Some("now returns a float".into()),
            status: crate::types::FindingStatus::Resolved,
            resolved_round: Some(2),
            rounds: vec![1],
        };
        let note = crate::types::ReviewNoteView {
            round: 2,
            note: crate::types::ReviewNote { file: "calc.py".into(), line: 2, title: "name the helper better".into(), detail: "quotient is clearer than q".into(), ..Default::default() },
        };
        f.review_rounds = vec![
            crate::types::ReviewRoundView { round: 1, status: "done".into(), findings: vec![answered], notes: vec![] },
            crate::types::ReviewRoundView { round: 2, status: "done".into(), findings: vec![], notes: vec![note] },
        ];
        let md = render(&f);
        assert!(md.contains("## Review"), "{md}");
        assert!(md.contains("### Round 1 — done (1 blocking, 0 notes)"), "{md}");
        assert!(md.contains("fixed (now returns a float)"), "{md}");
        assert!(md.contains("spec: return the exact quotient"), "{md}");
        assert!(md.contains("### Round 2 — done (0 blocking, 1 note)"), "{md}");
        assert!(md.contains("Notes (non-blocking):"), "{md}");
        assert!(md.contains("- name the helper better — calc.py:2"), "{md}");
        assert!(md.contains("quotient is clearer than q"), "{md}");
    }

    #[test]
    fn a_history_without_a_reviewer_role_says_so_and_a_reviewed_task_does_not() {
        let mut f = facts();
        f.review_note = Some(crate::types::NO_REVIEWER_NOTE.into());
        let md = render(&f);
        assert!(md.contains("## Review\n\n- no reviewer role; not reviewed"), "{md}");
        f.review_note = None;
        f.review_rounds = vec![crate::types::ReviewRoundView { round: 1, status: "done".into(), findings: vec![], notes: vec![] }];
        let md = render(&f);
        assert!(!md.contains("no reviewer role"), "{md}");
        assert!(md.contains("No findings."), "{md}");
    }

    #[test]
    fn relative_path_is_year_month_task() {
        let t = chrono::DateTime::parse_from_rfc3339("2026-11-29T10:00:00Z").unwrap().with_timezone(&chrono::Utc);
        assert_eq!(relative_path("251129-aB3d", t).to_str(), Some("202611/251129-aB3d.md"));
    }

    /// 261204-xLfa: a bot's task signs its history on `bot/<name>`, not on main, so the merge
    /// ticket brings the work and its record together and the project's branch stays put.
    #[test]
    fn a_bot_tasks_history_is_committed_on_its_branch_and_main_does_not_move() {
        let t = chrono::DateTime::parse_from_rfc3339("2026-11-29T10:00:00Z").unwrap().with_timezone(&chrono::Utc);
        let d = crate::test_dir("hist-bot-branch");
        let _ = std::fs::remove_dir_all(&d);
        let repo = d.join("knowledge");
        std::fs::create_dir_all(repo.join("history")).unwrap();
        std::fs::write(repo.join("history/README.md"), "x").unwrap();
        let g = |args: &[&str]| crate::project::git(&repo, args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "init"]);
        let main = g(&["rev-parse", "refs/heads/main"]);
        g(&["branch", "bot/nightwatch"]);
        let branch = g(&["rev-parse", "refs/heads/bot/nightwatch"]);
        let wt = d.join("run/261204-b0tT-knowledge");
        crate::worktrees::create(&repo, &wt, "bot/nightwatch").unwrap();

        let loc = Location::Knowledge {
            repo_dir: repo.clone(),
            sub_dir: repo.join("history"),
            on_branch: Some(HistoryBranch { worktree: wt.clone(), branch: "bot/nightwatch".into() }),
        };
        let mut f = facts();
        f.approved_by = Some("nightwatch".into());
        f.close_state = "completed".into();
        let w = write(&f, &loc, t).unwrap();
        let sha = w.committed.clone().expect("the history was committed on the bot branch");
        assert_eq!(g(&["rev-parse", "refs/heads/main"]), main, "main did not move");
        assert_eq!(g(&["rev-parse", "refs/heads/bot/nightwatch"]), sha, "the bot branch carries the history");
        assert_ne!(sha, branch);
        let shown = g(&["show", "bot/nightwatch:history/202611/251129-aB3d.md"]);
        assert!(shown.contains("approved_by: nightwatch"), "{shown}");
        assert!(!repo.join("history/202611/251129-aB3d.md").exists(), "the main checkout was not written to");
        assert_eq!(w.path, repo.join("history/202611/251129-aB3d.md"), "the path reported is the one the merge will bring");

        // Again: the branch already has this file, so nothing is committed twice.
        let again = write(&f, &loc, t).unwrap();
        assert!(again.committed.is_none());
        assert!(again.skipped.as_deref().unwrap_or("").contains("already committed"), "{:?}", again.skipped);
        let _ = crate::worktrees::remove(&repo, &wt);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A bot branch that does not exist is not created by the close: the history takes the
    /// checked-out branch, exactly as a person's task does.
    #[test]
    fn a_missing_bot_branch_keeps_the_checked_out_branch() {
        let t = chrono::DateTime::parse_from_rfc3339("2026-11-29T10:00:00Z").unwrap().with_timezone(&chrono::Utc);
        let d = crate::test_dir("hist-no-bot-branch");
        let _ = std::fs::remove_dir_all(&d);
        let repo = d.join("knowledge");
        std::fs::create_dir_all(repo.join("history")).unwrap();
        std::fs::write(repo.join("history/README.md"), "x").unwrap();
        let g = |args: &[&str]| crate::project::git(&repo, args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "init"]);
        let main = g(&["rev-parse", "refs/heads/main"]);
        let wt = d.join("run/261204-b0tU-knowledge");
        crate::worktrees::create(&repo, &wt, "main").unwrap();
        let loc = Location::Knowledge {
            repo_dir: repo.clone(),
            sub_dir: repo.join("history"),
            on_branch: Some(HistoryBranch { worktree: wt.clone(), branch: "bot/nightwatch".into() }),
        };
        let w = write(&facts(), &loc, t).unwrap();
        assert!(w.committed.is_some(), "{:?}", w.skipped);
        assert!(w.path.is_file(), "the history is in the main checkout");
        assert_ne!(g(&["rev-parse", "refs/heads/main"]), main, "the checked-out branch moved, as before");
        assert!(!crate::project::git(&repo, &["rev-parse", "--verify", "--quiet", "refs/heads/bot/nightwatch"]).is_ok(), "the close did not create the bot branch");
        let _ = crate::worktrees::remove(&repo, &wt);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A bot branch whose worktree is gone (a retried close) is said, not worked around:
    /// main is never moved in the bot's name.
    #[test]
    fn a_bot_branch_without_its_worktree_does_not_move_main() {
        let t = chrono::DateTime::parse_from_rfc3339("2026-11-29T10:00:00Z").unwrap().with_timezone(&chrono::Utc);
        let d = crate::test_dir("hist-bot-branch-no-wt");
        let _ = std::fs::remove_dir_all(&d);
        let repo = d.join("knowledge");
        std::fs::create_dir_all(repo.join("history")).unwrap();
        std::fs::write(repo.join("history/README.md"), "x").unwrap();
        let g = |args: &[&str]| crate::project::git(&repo, args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "init"]);
        g(&["branch", "bot/nightwatch"]);
        let main = g(&["rev-parse", "refs/heads/main"]);
        let loc = Location::Knowledge {
            repo_dir: repo.clone(),
            sub_dir: repo.join("history"),
            on_branch: Some(HistoryBranch { worktree: d.join("gone/261204-b0tV-knowledge"), branch: "bot/nightwatch".into() }),
        };
        let w = write(&facts(), &loc, t).unwrap();
        assert!(w.committed.is_none());
        assert!(w.skipped.as_deref().unwrap_or("").contains("worktree is gone"), "{:?}", w.skipped);
        assert_eq!(g(&["rev-parse", "refs/heads/main"]), main, "main did not move");
        assert!(!repo.join("history/202611/251129-aB3d.md").exists(), "nothing was written to the main checkout");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A knowledge repository on `main`, with `history/README.md` and `sandbar.project` committed.
    fn knowledge_repo(repo: &Path) {
        std::fs::create_dir_all(repo.join("history")).unwrap();
        std::fs::write(repo.join("history/README.md"), "x").unwrap();
        std::fs::write(repo.join("sandbar.project"), "version = 1\n").unwrap();
        g(repo, &["init", "-q", "-b", "main"]);
        g(repo, &["add", "-A"]);
        g(repo, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "init"]);
    }

    fn g(dir: &Path, args: &[&str]) -> String {
        crate::project::git(dir, args).unwrap()
    }

    /// `git status --porcelain` exactly as git wrote it: `git()` trims its output, which would
    /// take the leading space off the first line (` M x` reads `M x`).
    fn status_of(dir: &Path, pathspec: &[&str]) -> String {
        let mut args = vec!["status", "--porcelain", "--untracked-files=all", "--"];
        args.extend_from_slice(pathspec);
        crate::project::git_raw(dir, &args).unwrap()
    }

    /// The files a commit changed, nothing else.
    fn names(dir: &Path, rev: &str) -> String {
        g(dir, &["show", "--name-only", "--format=", rev])
    }

    fn at() -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::parse_from_rfc3339("2026-11-29T10:00:00Z").unwrap().with_timezone(&chrono::Utc)
    }

    fn knowledge_loc(repo: &Path) -> Location {
        Location::Knowledge { repo_dir: repo.to_path_buf(), sub_dir: repo.join("history"), on_branch: None }
    }

    /// A local history is written and never committed; a clean repository still commits its
    /// record (message and author as ever, that one file alone), and the same history offered
    /// twice is recognised, not committed twice.
    #[test]
    fn a_local_history_is_never_committed_a_clean_repository_still_commits_and_the_same_history_twice_is_recognised() {
        let t = at();
        let d = crate::test_dir("hist-test");
        let _ = std::fs::remove_dir_all(&d);
        let local = Location::Local(d.join("ws/.sandbar/history"));
        let w = write(&facts(), &local, t).unwrap();
        assert!(w.path.ends_with("202611/251129-aB3d.md"));
        assert!(w.committed.is_none());
        assert!(w.skipped.is_none());
        assert!(w.path.is_file());

        let repo = d.join("repo");
        knowledge_repo(&repo);
        let loc = knowledge_loc(&repo);
        let before = g(&repo, &["rev-parse", "HEAD"]);
        let w = write(&facts(), &loc, t).unwrap();
        let sha = w.committed.clone().expect("a clean repository commits its record");
        assert!(w.skipped.is_none());
        assert!(w.path.is_file());
        assert_eq!(w.path, repo.join("history/202611/251129-aB3d.md"));
        assert_eq!(g(&repo, &["rev-parse", "HEAD"]), sha);
        assert_ne!(sha, before);
        assert_eq!(names(&repo, "HEAD"), "history/202611/251129-aB3d.md");
        assert_eq!(g(&repo, &["log", "-1", "--format=%an <%ae>|%s"]), "sandbar <sandbar@localhost>|history: task 251129-aB3d canceled");
        assert_eq!(status_of(&repo, &[]), "", "the tree is clean again");
        // Again: the same content is recognised, not committed twice.
        let w2 = write(&facts(), &loc, t).unwrap();
        assert!(w2.committed.is_none());
        assert!(w2.skipped.as_deref().unwrap_or("").contains("already committed"), "{:?}", w2.skipped);
        assert_eq!(g(&repo, &["rev-parse", "HEAD"]), sha, "nothing was committed twice");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// 261205-ZWox: the commit names this record's file alone, so a tree dirty anywhere else is
    /// no reason to hold the record back. A person's edit, the project declaration, a file they
    /// staged and one they have not: the record is committed, and all of it is left exactly as
    /// it was found, staged or not.
    #[test]
    fn a_repository_dirty_outside_the_history_path_still_commits_only_its_record() {
        let t = at();
        let d = crate::test_dir("hist-dirty-outside");
        let _ = std::fs::remove_dir_all(&d);
        let repo = d.join("knowledge");
        knowledge_repo(&repo);
        let before = g(&repo, &["rev-parse", "HEAD"]);
        std::fs::write(repo.join("history/README.md"), "edited by a person").unwrap();
        std::fs::write(repo.join("sandbar.project"), "version = 2\n").unwrap();
        std::fs::write(repo.join("staged.txt"), "staged by a person").unwrap();
        g(&repo, &["add", "--", "staged.txt"]);
        std::fs::create_dir_all(repo.join("notes")).unwrap();
        std::fs::write(repo.join("notes/untracked.md"), "not ours").unwrap();
        let loc = knowledge_loc(&repo);
        let w = write(&facts(), &loc, t).unwrap();
        let sha = w.committed.expect("the record is committed: the rest of the tree is not its business");
        assert_eq!(g(&repo, &["rev-parse", "HEAD"]), sha);
        assert_ne!(sha, before);
        assert_eq!(names(&repo, "HEAD"), "history/202611/251129-aB3d.md", "only the history file is in the commit");
        assert_eq!(g(&repo, &["log", "-1", "--format=%an <%ae>|%s"]), "sandbar <sandbar@localhost>|history: task 251129-aB3d canceled");
        let status = status_of(&repo, &[]);
        for line in [" M history/README.md", "A  staged.txt", " M sandbar.project", "?? notes/untracked.md"] {
            assert!(status.lines().any(|l| l == line), "{line:?} is left as it was found:\n{status}");
        }
        assert_eq!(status.lines().count(), 4, "nothing else is left uncommitted:\n{status}");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 261205-ZWox, the ratchet: another task's record left uncommitted in the history path —
    /// never committed, or committed and edited since — does not hold this close back, and two
    /// closes in a row each commit their own record. Under the old guard the first record left
    /// uncommitted made every later close skip too.
    #[test]
    fn another_uncommitted_record_in_the_path_does_not_block_and_each_close_commits_its_own() {
        let t = at();
        let d = crate::test_dir("hist-ratchet");
        let _ = std::fs::remove_dir_all(&d);
        let repo = d.join("knowledge");
        knowledge_repo(&repo);
        let dir = repo.join("history/202611");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("251129-oTh1.md"), "another task's record, never committed").unwrap();
        std::fs::write(dir.join("251129-oTh2.md"), "as it was committed").unwrap();
        g(&repo, &["add", "--", "history/202611/251129-oTh2.md"]);
        g(&repo, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "an older record", "--", "history/202611/251129-oTh2.md"]);
        std::fs::write(dir.join("251129-oTh2.md"), "edited by a person after it was committed").unwrap();
        let loc = knowledge_loc(&repo);
        let w1 = write(&facts(), &loc, t).unwrap();
        let sha1 = w1.committed.expect("the first close commits its own record");
        assert_eq!(names(&repo, "HEAD"), "history/202611/251129-aB3d.md");
        // The second close in a row: its record is committed too, and only it.
        let mut f2 = facts();
        f2.task_id = "251129-zZ9z".into();
        let w2 = write(&f2, &loc, t).unwrap();
        let sha2 = w2.committed.expect("the second close commits its own record too");
        assert_ne!(sha1, sha2);
        assert_eq!(g(&repo, &["rev-parse", "HEAD~1"]), sha1);
        assert_eq!(names(&repo, "HEAD"), "history/202611/251129-zZ9z.md");
        assert_eq!(names(&repo, "HEAD~1"), "history/202611/251129-aB3d.md");
        assert_eq!(g(&repo, &["rev-list", "--count", "HEAD"]), "4", "init, the older record, then one commit per close");
        // The other task's records are exactly as they were found.
        let status = status_of(&repo, &[]);
        assert!(status.lines().any(|l| l == "?? history/202611/251129-oTh1.md"), "{status}");
        assert!(status.lines().any(|l| l == " M history/202611/251129-oTh2.md"), "{status}");
        assert_eq!(status.lines().count(), 2, "nothing else is left uncommitted:\n{status}");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 261205-ZWox: a repository mid-rebase still holds the commit back, with its reason; the
    /// file is written as before, and nothing is committed.
    #[test]
    fn a_repository_mid_rebase_still_skips_with_its_reason() {
        let t = at();
        let d = crate::test_dir("hist-mid-rebase");
        let _ = std::fs::remove_dir_all(&d);
        let repo = d.join("knowledge");
        knowledge_repo(&repo);
        std::fs::write(repo.join("f.txt"), "base\n").unwrap();
        g(&repo, &["add", "--", "f.txt"]);
        g(&repo, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "base"]);
        g(&repo, &["checkout", "-q", "-b", "other"]);
        std::fs::write(repo.join("f.txt"), "other\n").unwrap();
        g(&repo, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qam", "other"]);
        g(&repo, &["checkout", "-q", "main"]);
        std::fs::write(repo.join("f.txt"), "main\n").unwrap();
        g(&repo, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qam", "main"]);
        assert!(crate::project::git(&repo, &["rebase", "other"]).is_err(), "the rebase stops on the conflict");
        assert!(repo.join(".git/rebase-merge").exists(), "the repository is mid-rebase");
        let before = g(&repo, &["rev-parse", "HEAD"]);
        let w = write(&facts(), &knowledge_loc(&repo), t).unwrap();
        assert!(w.committed.is_none());
        let why = w.skipped.unwrap_or_default();
        assert!(why.contains("mid-rebase"), "{why}");
        assert!(w.path.is_file(), "written, as before: it is the commit that waits");
        assert_eq!(g(&repo, &["rev-parse", "HEAD"]), before, "nothing is committed");
        let _ = crate::project::git(&repo, &["rebase", "--abort"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 261205-ZWox: a record whose own file was changed before the close is the one case the
    /// commit stands back from: skipped by name, nothing committed, the file as it was found
    /// (not written over), staged or not. Once the person's change is committed, the close's
    /// record goes in on top.
    #[test]
    fn a_record_whose_own_file_was_changed_before_the_close_is_skipped_by_name_and_nothing_is_committed() {
        let t = at();
        let d = crate::test_dir("hist-own-file-dirty");
        let _ = std::fs::remove_dir_all(&d);
        let repo = d.join("knowledge");
        knowledge_repo(&repo);
        let rel = "history/202611/251129-aB3d.md";
        let file = repo.join(rel);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let loc = knowledge_loc(&repo);
        let mut head = g(&repo, &["rev-parse", "HEAD"]);
        // Nothing committed, the reason by name, the record's path reported, HEAD where it was.
        let stood_back = |w: &Written, head: &str| {
            assert!(w.committed.is_none(), "nothing is committed: {:?}", w.committed);
            assert_eq!(w.skipped.as_deref(), Some(OWN_FILE_DIRTY), "skipped by name");
            assert_eq!(w.path, file);
            assert_eq!(g(&repo, &["rev-parse", "HEAD"]), head, "HEAD did not move");
        };

        // Never committed: a person's draft of this very record.
        std::fs::write(&file, "a person's draft of this record").unwrap();
        let w = write(&facts(), &loc, t).unwrap();
        stood_back(&w, &head);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "a person's draft of this record", "the draft is not written over");

        // The same draft, staged by the person.
        g(&repo, &["add", "--", rel]);
        let w = write(&facts(), &loc, t).unwrap();
        stood_back(&w, &head);
        assert_eq!(status_of(&repo, &[rel]), "A  history/202611/251129-aB3d.md\n", "still staged, as it was found");

        // Committed once, then edited by a person: the same.
        g(&repo, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "the record as first committed", "--", rel]);
        head = g(&repo, &["rev-parse", "HEAD"]);
        std::fs::write(&file, "a person's edit of the committed record").unwrap();
        let w = write(&facts(), &loc, t).unwrap();
        stood_back(&w, &head);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "a person's edit of the committed record", "the edit is not written over");
        assert_eq!(status_of(&repo, &[rel]), " M history/202611/251129-aB3d.md\n", "still the person's uncommitted edit");

        // The person's edit committed: the close's record is written and committed on top.
        g(&repo, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qam", "the person's edit"]);
        let w = write(&facts(), &loc, t).unwrap();
        let sha = w.committed.expect("with the record's own path quiet, the close commits");
        assert_ne!(sha, head);
        assert_eq!(names(&repo, "HEAD"), rel);
        assert!(std::fs::read_to_string(&file).unwrap().contains("# Task 251129-aB3d"), "the record is there now");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 261205-ZWox: the bot branch stands back from the same one thing as the main checkout. A
    /// record whose own file in the worktree was changed before the close is skipped by name,
    /// the draft is not written over, and neither `bot/<name>` nor main moves.
    #[test]
    fn a_bot_branch_record_whose_own_file_was_changed_is_skipped_by_name_and_the_branch_does_not_move() {
        let t = at();
        let d = crate::test_dir("hist-bot-own-file-dirty");
        let _ = std::fs::remove_dir_all(&d);
        let repo = d.join("knowledge");
        knowledge_repo(&repo);
        let main = g(&repo, &["rev-parse", "refs/heads/main"]);
        g(&repo, &["branch", "bot/nightwatch"]);
        let branch = g(&repo, &["rev-parse", "refs/heads/bot/nightwatch"]);
        let wt = d.join("run/261205-b0tT-knowledge");
        crate::worktrees::create(&repo, &wt, "bot/nightwatch").unwrap();
        let draft = wt.join("history/202611/251129-aB3d.md");
        std::fs::create_dir_all(draft.parent().unwrap()).unwrap();
        std::fs::write(&draft, "a person's draft of this record").unwrap();
        let loc = Location::Knowledge {
            repo_dir: repo.clone(),
            sub_dir: repo.join("history"),
            on_branch: Some(HistoryBranch { worktree: wt.clone(), branch: "bot/nightwatch".into() }),
        };
        let mut f = facts();
        f.close_state = "completed".into();
        let w = write(&f, &loc, t).unwrap();
        assert!(w.committed.is_none());
        assert_eq!(w.skipped.as_deref(), Some(format!("bot branch bot/nightwatch: {OWN_FILE_DIRTY}").as_str()));
        assert_eq!(std::fs::read_to_string(&draft).unwrap(), "a person's draft of this record", "the draft is not written over");
        assert_eq!(g(&repo, &["rev-parse", "refs/heads/bot/nightwatch"]), branch, "the bot branch did not move");
        assert_eq!(g(&repo, &["rev-parse", "refs/heads/main"]), main, "main did not move");
        assert!(!repo.join("history/202611/251129-aB3d.md").exists(), "the main checkout was not written to");
        let _ = crate::worktrees::remove(&repo, &wt);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 261205-ZWox: the bot branch's commit names the record's file alone too. Dirt elsewhere in
    /// the worktree — a person's edit, a file they staged, another task's uncommitted record in
    /// the path — and a dirty main checkout do not hold the record back; only `bot/<name>`
    /// moves, by exactly that one file, and the dirt stays as it was found.
    #[test]
    fn bot_branch_dirt_elsewhere_does_not_block_the_record_and_the_commit_moves_only_the_bot_branch() {
        let t = at();
        let d = crate::test_dir("hist-bot-dirt");
        let _ = std::fs::remove_dir_all(&d);
        let repo = d.join("knowledge");
        knowledge_repo(&repo);
        let main = g(&repo, &["rev-parse", "refs/heads/main"]);
        g(&repo, &["branch", "bot/nightwatch"]);
        let branch = g(&repo, &["rev-parse", "refs/heads/bot/nightwatch"]);
        let wt = d.join("run/261205-b0tU-knowledge");
        crate::worktrees::create(&repo, &wt, "bot/nightwatch").unwrap();
        std::fs::write(wt.join("history/README.md"), "edited by a person").unwrap();
        std::fs::write(wt.join("staged.txt"), "staged by a person").unwrap();
        g(&wt, &["add", "--", "staged.txt"]);
        std::fs::create_dir_all(wt.join("history/202611")).unwrap();
        std::fs::write(wt.join("history/202611/251129-oTh1.md"), "another task's record, not committed").unwrap();
        // The main checkout is dirty too: neither the branch's nor the record's business.
        std::fs::write(repo.join("sandbar.project"), "version = 2\n").unwrap();
        let loc = Location::Knowledge {
            repo_dir: repo.clone(),
            sub_dir: repo.join("history"),
            on_branch: Some(HistoryBranch { worktree: wt.clone(), branch: "bot/nightwatch".into() }),
        };
        let mut f = facts();
        f.approved_by = Some("nightwatch".into());
        f.close_state = "completed".into();
        let w = write(&f, &loc, t).unwrap();
        let sha = w.committed.expect("the record is committed on the bot branch despite the dirt");
        assert_eq!(g(&repo, &["rev-parse", "refs/heads/bot/nightwatch"]), sha, "the bot branch carries the history");
        assert_ne!(sha, branch);
        assert_eq!(g(&repo, &["rev-parse", "refs/heads/main"]), main, "main did not move");
        assert_eq!(names(&wt, "bot/nightwatch"), "history/202611/251129-aB3d.md", "only the history file is in the commit");
        assert_eq!(g(&wt, &["log", "-1", "--format=%an <%ae>|%s", "bot/nightwatch"]), "sandbar <sandbar@localhost>|history: task 251129-aB3d completed");
        let status = status_of(&wt, &[]);
        for line in [" M history/README.md", "A  staged.txt", "?? history/202611/251129-oTh1.md"] {
            assert!(status.lines().any(|l| l == line), "{line:?} is left as it was found in the worktree:\n{status}");
        }
        assert_eq!(status.lines().count(), 3, "nothing else is left in the worktree:\n{status}");
        assert_eq!(status_of(&repo, &[]), " M sandbar.project\n", "the main checkout is as it was found");
        assert!(!repo.join("history/202611/251129-aB3d.md").exists(), "the main checkout was not written to");
        // A second close in a row: its record is committed to the branch too, and only it.
        let mut f2 = facts();
        f2.task_id = "251129-zZ9z".into();
        f2.close_state = "completed".into();
        let w2 = write(&f2, &loc, t).unwrap();
        let sha2 = w2.committed.expect("the second close commits its record to the branch too");
        assert_ne!(sha2, sha);
        assert_eq!(names(&wt, "bot/nightwatch"), "history/202611/251129-zZ9z.md");
        assert_eq!(g(&wt, &["rev-parse", "bot/nightwatch~1"]), sha);
        assert_eq!(g(&repo, &["rev-parse", "refs/heads/main"]), main, "main still did not move");
        let _ = crate::worktrees::remove(&repo, &wt);
        let _ = std::fs::remove_dir_all(&d);
    }
}
