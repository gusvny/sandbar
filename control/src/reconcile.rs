#![allow(unreachable_pub)]
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use async_trait::async_trait;
use serde_json::{Value, json};
use temporalio_client::errors::WorkflowInteractionError;
use temporalio_client::{
    Client, UntypedWorkflow, WorkflowDescribeOptions, WorkflowExecutionStatus, WorkflowGetResultOptions, WorkflowIdConflictPolicy, WorkflowIdReusePolicy,
    WorkflowStartOptions,
};
use temporalio_common::data_converters::PayloadConverter;

use crate::activities::Ctx;
use crate::project::LoadedProject;
use crate::store::{ActivityRow, TaskRow};
use crate::types::{AgentOut, CloseIn, QUEUE, RunResult, TaskInput};

pub const BY: &str = "reconciliation";
pub const REATTACHED: &str = "reattach";
pub const REATTACHED_EVENT: &str = "reattached";
pub const REATTACH_LIMIT: usize = 3;
pub const QUICKDEV: &str = "builtin.quickdev";
pub const YOUNG_TASK_S: i64 = 120;

#[derive(Debug, Clone)]
pub enum Ask {
    Running,
    NotEnded(String),
    Ended { status: String, result: Option<RunResult> },
    Gone,
    Unknown(String),
}

impl Ask {
    pub fn word(&self) -> String {
        match self {
            Ask::Running => "running".to_owned(),
            Ask::NotEnded(status) | Ask::Ended { status, .. } => status.clone(),
            Ask::Gone => "gone".to_owned(),
            Ask::Unknown(_) => "unknown".to_owned(),
        }
    }
}

pub fn ended_by_a_person(status: &str) -> bool {
    matches!(status, "Canceled" | "Terminated")
}

pub fn ended_without_closing(workflow_id: &str, ask: &Ask) -> String {
    format!("workflow {workflow_id} ended without closing the task (Temporal status: {}); workflow ended without landing", ask.word())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    Leave,
    Close,
    FindWork,
}

pub fn young(t: &TaskRow, now: chrono::DateTime<chrono::Utc>) -> bool {
    chrono::DateTime::parse_from_rfc3339(&t.created_at).map(|born| now - born.with_timezone(&chrono::Utc) < chrono::Duration::seconds(YOUNG_TASK_S)).unwrap_or(false)
}

pub fn plan(workflow: &str, ask: &Ask, young: bool) -> Plan {
    if young && !matches!(ask, Ask::Running) {
        return Plan::Leave;
    }
    match ask {
        Ask::Running | Ask::NotEnded(_) | Ask::Unknown(_) => Plan::Leave,
        Ask::Ended { result: Some(_), .. } => Plan::Close,
        Ask::Ended { status, result: None } if ended_by_a_person(status) => Plan::Close,
        Ask::Gone | Ask::Ended { .. } if workflow != crate::types::MERGE_WORKFLOW_NAME => Plan::FindWork,
        _ => Plan::Close,
    }
}

pub struct Asks<'a> {
    pub client: &'a Client,
}

#[async_trait]
pub trait Asker: Send + Sync {
    async fn ask(&self, workflow_id: &str) -> Ask;
    async fn start_again(&self, workflow_id: &str, input: &TaskInput) -> Result<String, String>;
}

#[async_trait]
impl Asker for Asks<'_> {
    async fn ask(&self, workflow_id: &str) -> Ask {
        let h = self.client.get_workflow_handle::<UntypedWorkflow>(workflow_id);
        let status = match h.describe(WorkflowDescribeOptions::default()).await {
            Ok(d) => d.status(),
            Err(WorkflowInteractionError::NotFound(_)) => return Ask::Gone,
            Err(e) => return Ask::Unknown(format!("{e}")),
        };
        let ended = matches!(
            status,
            WorkflowExecutionStatus::Completed | WorkflowExecutionStatus::Failed | WorkflowExecutionStatus::Canceled | WorkflowExecutionStatus::Terminated | WorkflowExecutionStatus::TimedOut
        );
        if !ended {
            return Ask::NotEnded(format!("{status:?}"));
        }
        let result = h.get_result(WorkflowGetResultOptions::default()).await.ok().map(|raw| raw.to_value::<RunResult>(&PayloadConverter::default()));
        Ask::Ended { status: format!("{status:?}"), result }
    }

    async fn start_again(&self, workflow_id: &str, input: &TaskInput) -> Result<String, String> {
        let options = WorkflowStartOptions::new(QUEUE.to_owned(), workflow_id.to_owned())
            .id_reuse_policy(WorkflowIdReusePolicy::AllowDuplicate)
            .id_conflict_policy(WorkflowIdConflictPolicy::UseExisting)
            .build();
        let started = self.client.start_workflow(crate::Quickdev::run, input.clone(), options).await.map_err(|e| format!("{e}"))?;
        Ok(started.info().run_id.clone().unwrap_or_default())
    }
}

pub async fn reconcile(c: &Ctx, asker: &dyn Asker) -> anyhow::Result<usize> {
    let mut closed = 0;
    for t in c.store.blocking().open_tasks().await? {
        let Some(w) = t.workflow_id.clone() else { continue };
        let ask = asker.ask(&w).await;
        let id = t.id.clone();
        match one(c, asker, &t, &w, &ask).await {
            Ok(true) => closed += 1,
            Ok(false) => {}
            Err(e) => eprintln!("[reconcile] task {id}: {e:#}"),
        }
    }
    Ok(closed)
}

async fn one(c: &Ctx, asker: &dyn Asker, t: &TaskRow, w: &str, ask: &Ask) -> anyhow::Result<bool> {
    let young = young(t, chrono::Utc::now());
    match plan(&t.workflow, ask, young) {
        Plan::Leave => {
            let why = match ask {
                Ask::Running => return Ok(false),
                Ask::NotEnded(status) => format!("is not ended (Temporal status: {status})"),
                Ask::Unknown(e) => format!("cannot be asked about ({e})"),
                _ if young => format!("is {} and the task is under {YOUNG_TASK_S} s old, so its run may simply not be visible yet", ask.word()),
                _ => String::new(),
            };
            eprintln!("[reconcile] task {}: workflow {w} {why}; left as it is", t.id);
            Ok(false)
        }
        Plan::Close => close(c, t, w, ask, None).await.map(|_| true),
        Plan::FindWork => find_work(c, asker, t, w, ask).await,
    }
}

async fn close(c: &Ctx, t: &TaskRow, w: &str, ask: &Ask, instead: Option<String>) -> anyhow::Result<()> {
    let (close_state, reason, landed) = match (instead, ask) {
        (Some(line), _) => ("canceled".to_owned(), Some(line), Vec::new()),
        (None, Ask::Ended { result: Some(r), .. }) => (r.close_state.clone(), r.reason.clone(), r.landed.clone()),
        (None, _) => ("canceled".to_owned(), Some(ended_without_closing(w, ask)), Vec::new()),
    };
    eprintln!("[reconcile] task {} -> {close_state}: {}", t.id, reason.clone().unwrap_or_default());
    let (history, no_checks) = crate::api::history_for_task(c, t).await?;
    let input = CloseIn {
        task: t.id.clone(),
        project: t.project.clone(),
        workspace: String::new(),
        title: t.title.clone(),
        desc: t.desc.clone(),
        spec_files: t.spec_files.as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default(),
        close_state,
        reason,
        landed,
        history,
        token_ids: Vec::new(),
        rounds: t.rounds,
        no_checks,
        actor: None,
        review_note: None,
    };
    match crate::activities::perform_close(c, input).await {
        Ok(o) => {
            c.events
                .push(&t.id, "task", json!({"state": "closed", "close_state": o.close_state, "reason": o.reason, "by": BY, "history": o.history_path, "history_error": o.history_error}));
            Ok(())
        }
        Err(e) => anyhow::bail!("the close activity failed: {e:#}"),
    }
}

async fn loaded_of(c: &Ctx, t: &TaskRow) -> anyhow::Result<LoadedProject> {
    let p = c.store.blocking().project(&t.project).await?.with_context(|| format!("project {:?} is not registered", t.project))?;
    crate::project::load_workspace(Path::new(&p.workspace)).map_err(|r| anyhow::anyhow!("{r}"))
}

async fn find_work(c: &Ctx, asker: &dyn Asker, t: &TaskRow, w: &str, ask: &Ask) -> anyhow::Result<bool> {
    let loaded = match loaded_of(c, t).await {
        Ok(loaded) if takes_back(&loaded, &t.workflow) => loaded,
        Ok(_) => return close(c, t, w, ask, None).await.map(|_| true),
        Err(e) => {
            eprintln!("[reconcile] task {}: the project cannot be read ({e:#}); the task is closed without its work being looked for", t.id);
            return close(c, t, w, ask, None).await.map(|_| true);
        }
    };
    let found = work_of(t, Path::new(&loaded.workspace));
    if found.is_empty() {
        return close(c, t, w, ask, None).await.map(|_| true);
    }
    let acts = c.store.blocking().activities_of(&t.id).await?;
    if acts.iter().filter(|a| a.kind == REATTACHED).count() >= REATTACH_LIMIT {
        return close(c, t, w, ask, Some(gave_up(w, ask, &found))).await.map(|_| true);
    }
    reattach(c, asker, t, w, ask, &loaded, &found, &acts).await?;
    Ok(false)
}

pub fn takes_back(loaded: &LoadedProject, workflow: &str) -> bool {
    loaded.project.workflows.get(workflow).is_some_and(|d| d.definition == QUICKDEV)
}

async fn reattach(c: &Ctx, asker: &dyn Asker, t: &TaskRow, w: &str, ask: &Ask, loaded: &LoadedProject, found: &[Found], acts: &[ActivityRow]) -> anyhow::Result<()> {
    let ws = PathBuf::from(&loaded.workspace);
    let moving = found.to_vec();
    match tokio::task::spawn_blocking(move || place_all(&moving, &ws)).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(e),
        Err(e) => anyhow::bail!("placing the task's worktrees at their commits ended abruptly: {e}"),
    }
    for f in found {
        c.store.blocking().set_worktree_commit(&t.id, &f.repo, &f.commit).await?;
    }
    let approved = approval_stands(acts);
    let line = line_of(w, ask, found, approved);
    let input = crate::api::reattach_input(c, t, recorded_report(acts, found), approved, line.clone()).await?;
    let run = asker.start_again(w, &input).await.map_err(|e| anyhow::anyhow!("cannot start a run of workflow {w} again: {e}"))?;
    let act = c.store.blocking().start_activity(&t.id, REATTACHED, None).await?;
    c.store.blocking().finish_activity(act, 0.0, "started", None, None).await?;
    c.store.blocking().set_activity_reason(act, Some(&line)).await?;
    let work: Vec<Value> = found.iter().map(|f| json!({"repo": f.repo, "branch": f.branch, "commit": f.commit, "found": f.at.words()})).collect();
    c.store.blocking().set_activity_result(act, &json!({"run_id": run, "workflow_id": w, "status": ask.word(), "approved": approved, "work": work})).await?;
    c.store.blocking().append_note(&t.id, BY, &line).await?;
    c.events.push(&t.id, "task", json!({"state": REATTACHED_EVENT, "workflow_id": w, "run_id": run, "reason": line}));
    eprintln!("[reconcile] task {}: workflow {w} {} while the task was open with its work whole; not canceled, the worktree kept: run {run} of {w} carries the task on. {line}", t.id, went(ask));
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum At {
    Head,
    Recorded,
    Kept,
    Wip,
}

impl At {
    pub fn words(self) -> &'static str {
        match self {
            At::Head => "the worktree's HEAD",
            At::Recorded => "the commit the control plane recorded",
            At::Kept => "the kept branch",
            At::Wip => "the kept uncommitted work",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub repo: String,
    pub branch: String,
    pub base: String,
    pub commit: String,
    pub at: At,
    pub worktree: PathBuf,
}

pub fn work_of(t: &TaskRow, ws: &Path) -> Vec<Found> {
    let runs = ws.join(".sandbar/runs").join(&t.id);
    let mut out = Vec::new();
    for w in t.worktrees.as_array().map(Vec::as_slice).unwrap_or_default() {
        let (Some(repo), Some(branch), Some(base)) = (w.get("repo").and_then(Value::as_str), w.get("branch").and_then(Value::as_str), w.get("base_commit").and_then(Value::as_str)) else { continue };
        let (repo, branch, base) = (repo.to_owned(), branch.to_owned(), base.to_owned());
        let worktree = crate::types::task_worktree_dir(&runs, &t.id, &repo);
        let head = worktree.join(".git").exists().then(|| crate::project::git(&worktree, &["rev-parse", "HEAD"]).ok()).flatten();
        if let Some(commit) = head.filter(|h| *h != base) {
            out.push(Found { repo, branch, base, commit, at: At::Head, worktree });
            continue;
        }
        let checkout = ws.join(&repo);
        for (key, at) in [("commit", At::Recorded), ("kept_commit", At::Kept), ("kept_sha", At::Kept), ("wip_commit", At::Wip)] {
            let Some(commit) = w.get(key).and_then(Value::as_str).map(str::trim).filter(|c| !c.is_empty() && *c != base) else { continue };
            if !has_commit(&checkout, commit) {
                continue;
            }
            out.push(Found { repo: repo.clone(), branch: branch.clone(), base: base.clone(), commit: commit.to_owned(), at, worktree: worktree.clone() });
            break;
        }
    }
    out
}

fn has_commit(checkout: &Path, commit: &str) -> bool {
    crate::project::git(checkout, &["rev-parse", "--verify", "--quiet", &format!("{commit}^{{commit}}")]).is_ok()
}

pub fn place_all(found: &[Found], ws: &Path) -> anyhow::Result<()> {
    for f in found {
        let checkout = ws.join(&f.repo);
        if !f.worktree.join(".git").exists() {
            crate::worktrees::create(&checkout, &f.worktree, &f.commit).with_context(|| format!("cannot give {} its worktree back at {}", f.repo, short(&f.commit)))?;
            continue;
        }
        let head = crate::project::git_clean(&f.worktree, &["rev-parse", "HEAD"])?;
        if head != f.commit {
            crate::project::git_clean(&f.worktree, &["checkout", "-q", "--detach", &f.commit]).with_context(|| format!("cannot put the worktree of {} at {}", f.repo, short(&f.commit)))?;
        }
    }
    Ok(())
}

pub fn approval_stands(acts: &[ActivityRow]) -> bool {
    acts.iter().rev().find(|a| a.kind == "approval").is_some_and(|a| a.status.as_deref() == Some("approved"))
}

pub fn recorded_report(acts: &[ActivityRow], found: &[Found]) -> AgentOut {
    let commit = found.first().map(|f| f.commit.clone());
    let recorded = acts.iter().rev().find(|a| a.kind == "agent").and_then(|a| a.result.clone()).and_then(|r| serde_json::from_value::<AgentOut>(r).ok()).filter(|o| o.report.is_object());
    match recorded {
        Some(mut out) => {
            if out.commit.as_deref().filter(|c| !c.is_empty()).is_none() {
                out.commit = commit;
            }
            out
        }
        None => AgentOut {
            status: "done".to_owned(),
            commit,
            report: json!({"summary": "the work the task's lost workflow left whole in its worktree", "open_questions": []}),
            session: String::new(),
            token_id: String::new(),
            activity_id: 0,
            round: 1,
            rework: false,
        },
    }
}

pub fn line_of(w: &str, ask: &Ask, found: &[Found], approved: bool) -> String {
    let work: Vec<String> = found.iter().map(|f| format!("{} at {} ({})", f.repo, short(&f.commit), f.at.words())).collect();
    let again = if approved { "takes the task back to its landing as approved" } else { "takes the task back through the measuring to its landing wait" };
    format!(
        "The task's workflow {w} {} while the task was open, with its work whole on {}. Nothing was canceled and the worktree is kept: a new run of the workflow measures the tree again (the whole suite and the review) and {again}.",
        went(ask),
        work.join(", ")
    )
}

pub fn went(ask: &Ask) -> String {
    match ask {
        Ask::Gone => "is gone".to_owned(),
        Ask::Ended { status, .. } => format!("ended (Temporal status: {status})"),
        other => format!("cannot be asked about ({})", other.word()),
    }
}

fn gave_up(w: &str, ask: &Ask, found: &[Found]) -> String {
    let work: Vec<String> = found.iter().map(|f| format!("{} at {}", f.repo, short(&f.commit))).collect();
    format!(
        "workflow {w} {} while the task was open with its work whole on {}; the control plane started the workflow again {} times and lost it each time, so the landing has given up and the work is kept on the task's branch",
        ask.word(),
        work.join(", "),
        REATTACH_LIMIT
    )
}

fn short(commit: &str) -> &str {
    commit.get(..12.min(commit.len())).unwrap_or(commit)
}

#[cfg(test)]
mod tests;
