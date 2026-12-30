#![allow(unreachable_pub)]
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use temporalio_macros::activities;
use temporalio_sdk::activities::{ActivityContext, ActivityError};
use temporalio_sdk::ApplicationFailure;
use tokio_util::sync::CancellationToken;

use sandbar_agent::waits::WaitFigures;

use crate::events::EventLog;
use crate::gateway::Gateway;
use crate::store::Store;
use crate::types::*;
use crate::history::NO_VERIFICATION_NOTE;

mod activity_impls;
mod close;
pub use close::{close_decision, perform_close};
pub(crate) mod measured;
pub(crate) mod resolution_review;
pub(crate) mod slot_wait;
pub(crate) mod usage;
pub(crate) use usage::RoundUsageIn;

/// Token lifetime as the MVP asks: two hours.
const TOKEN_TTL_S: u64 = 7200;

/// What every activity needs, set once at worker start.
#[derive(Clone)]
pub struct Ctx {
    pub store: Store,
    pub events: EventLog,
    pub gateway: Gateway,
    pub gateway_proxy: String,
    /// The control plane's data directory: task transcripts live under `sessions/tasks/...`.
    pub data_dir: PathBuf,
}

struct ActivitySlotSink {
    store: Store,
    data_dir: PathBuf,
}

#[async_trait::async_trait]
impl crate::subscriptions::RoundSink for ActivitySlotSink {
    async fn is_busy(&self, _session_id: &str) -> bool {
        false
    }
    async fn deliver(&self, _session: &crate::store::SessionRow, _text: String) -> Result<(), String> {
        Err("a round slot is not a wake".into())
    }
    async fn write_line(&self, session: &crate::store::SessionRow, text: String) -> Result<(), String> {
        let info = crate::agent_runtime::SessionInfo::from(session);
        crate::sessions::append_notice(&self.store, &self.data_dir, &info, &text).await.map_err(|e| format!("{e:#}"))
    }
}

/// At serve start: every agent or review round that was running when the previous serve process
/// went away was interrupted by infrastructure. A harness never outlives its process, so a
/// round row that never ended and started before this process (`before`: the serve's own start)
/// is one. Each is ended on its row as interrupted, with the reason a person reads on the step
/// and the class of the stop; its gateway token is revoked (nothing else would revoke it before
/// its TTL); an event says so. The workflow then resumes the round by itself when Temporal
/// reports the dead activity, and THAT is where the task's counter is stepped (never here, so a
/// round is counted once). Returns the rows that were ended, with the token each carried.
pub async fn reconcile_interrupted_rounds(c: &Ctx, before: &str) -> anyhow::Result<Vec<(i64, String, Option<String>)>> {
    let rows = c.store.blocking().open_rounds_before(before).await?;
    let mut ended = Vec::new();
    for row in rows {
        let round = row.round.unwrap_or(1);
        let reason = format!("interrupted: the control plane restarted while the round ran (the serve process changed) ({})", RoundCause::Infrastructure.field());
        c.store.blocking().mark_round_interrupted(&row.task_id, &row.kind, round, &reason, RoundCause::Infrastructure.as_str(), INTERRUPT_LIMIT, false, "serve start").await?;
        let token = row.tokens.as_ref().and_then(|t| t.get("token_id")).and_then(Value::as_str).filter(|t| !t.is_empty()).map(str::to_owned);
        let ids = row.tokens.as_ref().map(crate::gateway::Gateway::recorded_token_ids).unwrap_or_default();
        for id in &ids {
            if let Err(e) = c.gateway.revoke(id).await {
                eprintln!("[serve] token {id} of the interrupted {} round of task {} could not be revoked: {e}", row.kind, row.task_id);
            }
        }
        c.events.push(&row.task_id, "activity", json!({
            "kind": row.kind, "status": "error", "round": row.round, "activity_id": row.id,
            "interrupted": true, "cause": RoundCause::Infrastructure.as_str(), "reason": reason, "by": "serve start",
        }));
        eprintln!("[serve] task {}: {} round {} was running when the previous serve process went away; marked interrupted (cause: infrastructure); the workflow resumes it", row.task_id, row.kind, round);
        ended.push((row.id, row.task_id.clone(), token));
    }
    Ok(ended)
}

fn child_directories(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|entries| entries.flatten().map(|entry| entry.path()).filter(|path| path.is_dir()).collect())
        .unwrap_or_default();
    out.sort();
    out
}

fn declares_user_documents(dir: &Path) -> bool {
    sandbar_agent::guide::declared_user_dir(dir).is_some()
}

fn directories_declaring_user_documents(dir: Option<&Path>) -> Vec<PathBuf> {
    dir.map(child_directories).unwrap_or_default().into_iter().filter(|d| declares_user_documents(d)).collect()
}

fn user_documents_dirs(worktree: &Path, workspace: &str) -> Vec<PathBuf> {
    if declares_user_documents(worktree) {
        return Vec::new();
    }
    let beside = directories_declaring_user_documents(worktree.parent()).into_iter().filter(|dir| dir != worktree).collect::<Vec<_>>();
    if beside.is_empty() { directories_declaring_user_documents(Some(Path::new(workspace))) } else { beside }
}

fn presentable_user_documents(worktree: &Path, dir: &Path) -> Option<String> {
    let name = dir.file_name()?.to_str()?;
    (name != "repo" && name != "run" && !name.contains(':') && !dir.starts_with(worktree) && !worktree.starts_with(dir)).then(|| name.to_owned())
}

struct UserDocumentsBeside {
    links: Vec<PathBuf>,
}

impl UserDocumentsBeside {
    fn present(worktree: &Path, workspace: &str) -> Self {
        let mut links = Vec::new();
        let Some(parent) = worktree.parent() else { return Self { links } };
        for dir in user_documents_dirs(worktree, workspace) {
            if dir.parent() == Some(parent) {
                continue;
            }
            let Some(name) = presentable_user_documents(worktree, &dir) else { continue };
            for attempt in 1..=9 {
                let link = parent.join(if attempt == 1 { name.clone() } else { format!("{name}-{attempt}") });
                match std::fs::symlink_metadata(&link) {
                    Ok(meta) if !meta.file_type().is_symlink() => continue,
                    Ok(_) => {
                        let _ = std::fs::remove_file(&link);
                    }
                    Err(_) => {}
                }
                match std::os::unix::fs::symlink(&dir, &link) {
                    Ok(()) => links.push(link),
                    Err(e) => eprintln!("[verify] the directory that declares the user documents ({}) could not be presented beside {}: {e}", dir.display(), worktree.display()),
                }
                break;
            }
        }
        Self { links }
    }
}

impl Drop for UserDocumentsBeside {
    fn drop(&mut self) {
        for link in &self.links {
            let _ = std::fs::remove_file(link);
        }
    }
}

fn slug(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(40).collect()
}

/// The failure type a landing precondition writes. The retry policy lists it as
/// non-retryable, and the application failure is marked non-retryable as well, so a refusal
/// is never rescheduled (one approval, one land row).
pub const LAND_REFUSED: &str = "land-refused";

/// How one land attempt failed. A refusal is a decision about the precondition; an
/// infrastructure failure is an ordinary failure that Temporal retries under `land_options`;
/// a stale base is neither: the branch tip moved between the rebase step and this landing, so
/// the workflow loops back to its rebase, verify and wait path and lands the rebased commit.
/// It travels as an application failure (no activity result exists for a failed step) with the
/// non-retryable refusal type, and its reason keeps the words the workflow's stale-base check
/// already recognises: `commit ... is not a descendant of ... tip ...: landing would not be
/// a fast-forward`. Nothing is touched and no person is asked.
#[derive(Debug)]
pub(crate) enum LandProblem {
    Refused(String),
    StaleBase(String),
    Infrastructure(anyhow::Error),
}

impl From<anyhow::Error> for LandProblem {
    fn from(e: anyhow::Error) -> Self {
        Self::Infrastructure(e)
    }
}

impl LandProblem {
    fn reason(&self) -> String {
        match self {
            Self::Refused(reason) | Self::StaleBase(reason) => reason.clone(),
            Self::Infrastructure(e) => e.to_string(),
        }
    }

    pub(crate) fn into_activity_error(self) -> ActivityError {
        match self {
            Self::Refused(reason) | Self::StaleBase(reason) => ActivityError::application(
                ApplicationFailure::builder(anyhow::anyhow!(reason))
                    .type_name(LAND_REFUSED.to_owned())
                    .non_retryable(true)
                    .build(),
            ),
            Self::Infrastructure(e) => ActivityError::from(e),
        }
    }
}

async fn finish(c: &Ctx, id: i64, t0: Instant, status: &str, tokens: Option<&Value>, turns: Option<i64>, task: &str, kind: &str, mut change: Value) -> anyhow::Result<f64> {
    let elapsed = t0.elapsed().as_secs_f64();
    c.store.blocking().finish_activity(id, elapsed, status, tokens, turns).await?;
    if let Some(o) = change.as_object_mut() {
        o.insert("activity_id".into(), json!(id));
        o.insert("elapsed_s".into(), json!((elapsed * 100.0).round() / 100.0));
    }
    c.events.push(task, kind, change);
    Ok(elapsed)
}

fn name_waits(tokens: &mut Value, waits: &WaitFigures) {
    if let Some(fields) = waits.fields() {
        for (key, value) in fields.as_object().into_iter().flatten() {
            tokens[key] = value.clone();
        }
    }
}

/// The bookkeeping of one land attempt: the row this attempt opened and the instant it
/// opened it. The clock is created WITH the row and travels only with it, so two attempts
/// (a retry, or a fresh approval after a refusal) can never share a start instant. The
/// elapsed written on a land row is always this clock's own measurement.
#[derive(Clone)]
struct LandAttemptClock {
    id: i64,
    attempt: i64,
    started: Instant,
    now: fn() -> Instant,
}

impl LandAttemptClock {
    fn start(store: &Store, task: &str, round: Option<i64>) -> anyhow::Result<Self> {
        Self::start_on(store, task, round, Instant::now)
    }

    fn start_on(store: &Store, task: &str, round: Option<i64>, now: fn() -> Instant) -> anyhow::Result<Self> {
        let (id, attempt) = store.start_land_activity(task, round)?;
        Ok(Self { id, attempt, started: now(), now })
    }

    fn elapsed_s(&self) -> f64 {
        (self.now)().duration_since(self.started).as_secs_f64()
    }
}

/// Finish one attempt of the land step, on that attempt's own row: elapsed, status and,
/// on error, the refusal reason. The rows are append-only: an earlier attempt's row stays
/// as it was, and `task show` groups them into one line (attempts, total time).
fn finish_land(c: &Ctx, clock: &LandAttemptClock, status: &str, reason: Option<&str>, task: &str, mut change: Value) -> anyhow::Result<f64> {
    let elapsed = clock.elapsed_s();
    c.store.finish_land_activity(clock.id, elapsed, status, reason)?;
    if let Some(o) = change.as_object_mut() {
        o.insert("activity_id".into(), json!(clock.id));
        o.insert("attempt".into(), json!(clock.attempt));
        o.insert("elapsed_s".into(), json!((elapsed * 100.0).round() / 100.0));
        if let Some(r) = reason {
            o.insert("reason".into(), json!(r));
        }
    }
    // The facts of this attempt on its own row (repo, commit, branch; or the refusal), for
    // API clients that read `result`. Append-only: this row was opened by this attempt.
    let mut result = change.clone();
    if let Some(o) = result.as_object_mut() {
        o.remove("activity_id");
        o.remove("elapsed_s");
    }
    c.store.set_activity_result(clock.id, &result)?;
    c.events.push(task, "activity", change);
    Ok(elapsed)
}

async fn finish_land_off(c: &Ctx, clock: &LandAttemptClock, status: &str, reason: Option<&str>, task: &str, change: Value) -> anyhow::Result<f64> {
    let (c2, clock2, status, reason, task) = (c.clone(), clock.clone(), status.to_owned(), reason.map(str::to_owned), task.to_owned());
    c.store.blocking().run(move |_| finish_land(&c2, &clock2, &status, reason.as_deref(), &task, change)).await?
}

async fn land_only_step<Fut>(c: &Ctx, clock: &LandAttemptClock, input: &LandOnlyIn, running: &crate::sessions::RunningTurns, pacing: land_only::WaitPacing, cancelled: impl Future<Output = ()>, mut progress: impl FnMut(&land_only::TurnWait) -> Fut) -> Result<LandOnlyOut, ActivityError>
where
    Fut: Future<Output = ()>,
{
    let act = clock.id;
    let base_commit = || input.repo.base_commit.clone();
    let waited = match land_only::wait_for_quiet(running, &input.project, pacing, cancelled, |w| {
        say_waiting(c, act, clock.attempt, &input.task, &input.repo.id, w);
        progress(w)
    }).await {
        land_only::WaitEnd::Quiet(waited) => waited,
        land_only::WaitEnd::StillBusy(w) => {
            let reason = w.gave_up();
            finish_land_off(c, clock, "skipped", Some(&reason), &input.task, json!({"kind": "land", "status": "skipped", "repo": input.repo.id, "branch": input.repo.branch, "base_commit": base_commit(), "commit": null, "reason": reason, "waited_for_turn_s": w.waited.as_secs_f64(), "workflow": "land-only"})).await?;
            return Ok(LandOnlyOut { outcome: "skipped".into(), base_commit: base_commit(), commit: None, reason: Some(reason), activity_id: act });
        }
        land_only::WaitEnd::Cancelled(w) => {
            let reason = format!("cancelled while {}; nothing was committed", w.words());
            finish_land_off(c, clock, "error", Some(&reason), &input.task, json!({"kind": "land", "status": "error", "repo": input.repo.id, "branch": input.repo.branch, "base_commit": base_commit(), "commit": null, "reason": reason, "waited_for_turn_s": w.waited.as_secs_f64(), "workflow": "land-only"})).await?;
            return Err(ActivityError::cancelled_with_details(reason));
        }
    };
    let dir = Path::new(&input.repo.worktree);
    let onto = if land_only::current_branch(dir) != input.repo.branch {
        Some((input.repo.branch.clone(), land_only::declared_branch(&c.store, &input.project, &input.repo.id).await))
    } else {
        None
    };
    let checkout_branch = match &onto {
        Some((_, Ok(start))) => start.clone(),
        Some((_, Err(reason))) => {
            let reason = reason.clone();
            finish_land_off(c, clock, "skipped", Some(&reason), &input.task, json!({"kind": "land", "status": "skipped", "repo": input.repo.id, "branch": input.repo.branch, "base_commit": base_commit(), "commit": null, "reason": reason, "workflow": "land-only"})).await?;
            return Ok(LandOnlyOut { outcome: "skipped".into(), base_commit: base_commit(), commit: None, reason: Some(reason), activity_id: act });
        }
        None => input.repo.branch.clone(),
    };
    let out = match land_only::examine(dir, &checkout_branch)? {
        land_only::Examination::Skip { reason } => LandOnlyOut { outcome: "skipped".into(), base_commit: base_commit(), commit: None, reason: Some(reason), activity_id: act },
        land_only::Examination::Dirty { head } => {
            let body = crate::history::land_only_body(&input.title, &input.desc);
            let made = match &onto {
                Some((branch, Ok(start))) => land_only::commit_onto_branch(dir, branch, start, &body, Path::new(&input.run_dir)).map(|made| match made {
                    land_only::OntoBranch::Landed { commit, onto, note } => LandOnlyOut { outcome: "landed".into(), base_commit: onto, commit: Some(commit), reason: note, activity_id: act },
                    land_only::OntoBranch::Skip { reason } => LandOnlyOut { outcome: "skipped".into(), base_commit: head.clone(), commit: None, reason: Some(reason), activity_id: act },
                }),
                _ => land_only::commit_all(dir, &body).map(|sha| LandOnlyOut { outcome: "landed".into(), base_commit: head.clone(), commit: Some(sha), reason: None, activity_id: act }),
            };
            let made = made.unwrap_or_else(|e| LandOnlyOut { outcome: "error".into(), base_commit: head.clone(), commit: None, reason: Some(format!("commit failed: {e}")), activity_id: act });
            if made.outcome == "landed" {
                let sha = made.commit.clone().unwrap_or_default();
                c.store.blocking().set_worktree_commit(&input.task, &input.repo.id, &sha).await?;
                if onto.is_some() {
                    c.store.blocking().set_worktree_base(&input.task, &input.repo.id, &made.base_commit).await?;
                }
            }
            made
        }
    };
    let (status, reason) = match out.outcome.as_str() {
        "landed" => ("green", out.reason.clone()),
        "skipped" => ("skipped", out.reason.clone()),
        _ => ("error", out.reason.clone()),
    };
    let mut change = json!({"kind": "land", "status": status, "repo": input.repo.id, "branch": input.repo.branch, "base_commit": out.base_commit, "commit": out.commit, "reason": reason, "workflow": "land-only"});
    if !waited.is_zero() {
        change["waited_for_turn_s"] = json!(waited.as_secs_f64());
    }
    finish_land_off(c, clock, status, reason.as_deref(), &input.task, change).await?;
    Ok(out)
}

fn say_waiting(c: &Ctx, act: i64, attempt: i64, task: &str, repo: &str, w: &land_only::TurnWait) {
    let words = w.words();
    let (store, words_for_write) = (c.store.clone(), words.clone());
    if let Err(e) = futures::executor::block_on(store.blocking().set_activity_reason(act, Some(&words_for_write))) {
        eprintln!("[land-only] task {task}: what the land step waits for could not be written on row {act}: {e}");
    }
    c.events.push(task, "activity", json!({"kind": "land", "status": "waiting", "activity_id": act, "attempt": attempt, "repo": repo, "reason": words, "waited_s": w.waited.as_secs_f64(), "busy": w.busy, "workflow": "land-only"}));
}

async fn waiting_heartbeat(ctx: &ActivityContext, task: &str, words: String) {
    if let Err(e) = ctx.record_heartbeat(words).await {
        eprintln!("[land-only] task {task}: the wait's progress could not be recorded as the activity's heartbeat ({e})");
    }
}

/// What a person's decision records on the approval row. `actor` is absent for a decision
/// made before actors were recorded or by a workflow test helper.
pub(crate) fn approval_record(d: &Decision) -> Value {
    let mut record = json!({"decision": d.decision, "reason": d.reason});
    if let Some(actor) = &d.actor {
        record["actor"] = json!(actor);
    }
    record
}

/// Who signed the landing: the actor on the latest approving row, which is the bot's own
/// name or `host` (261204-xLfa). `None` when the workflow asked for no approval.
pub fn approved_by(acts: &[crate::store::ActivityRow]) -> Option<String> {
    acts.iter().rev().find_map(|a| {
        if a.kind != "approval" {
            return None;
        }
        let r = a.result.as_ref()?;
        (r.get("decision").and_then(Value::as_str) == Some("approve"))
            .then(|| r.get("actor").and_then(Value::as_str).map(str::to_owned))
            .flatten()
    })
}

pub fn stopped_for_person(acts: &[crate::store::ActivityRow]) -> Option<String> {
    acts.iter().enumerate().find_map(|(i, a)| {
        if a.kind != "approval" {
            return None;
        }
        let start = acts[..i].iter().rposition(|x| x.kind == "agent").map(|p| p + 1).unwrap_or(0);
        let mut judged: Vec<&str> = Vec::new();
        acts[start..i].iter().rev().find(|x| {
            if !x.kind.starts_with("verify:") || judged.contains(&x.kind.as_str()) {
                return false;
            }
            judged.push(&x.kind);
            verify_row_is_red(x)
        }).map(|x| x.reason.clone().unwrap_or_else(|| format!("{}: {}", x.kind, x.status.clone().unwrap_or_default())))
    })
}

pub(crate) fn verify_row_is_red(row: &crate::store::ActivityRow) -> bool {
    if !row.kind.starts_with("verify:") {
        return false;
    }
    match row.status.as_deref() {
        Some("green") => false,
        Some(crate::builtin::NOT_RUN) => row.result.as_ref().and_then(|r| r.get("stopped")).is_some_and(Value::is_object),
        _ => true,
    }
}

pub fn landing_branches(t: &crate::store::TaskRow) -> Vec<(String, String)> {
    t.worktrees.as_array().map(|a| {
        a.iter().filter_map(|w| Some((w.get("repo").and_then(Value::as_str)?.to_owned(), w.get("branch").and_then(Value::as_str)?.trim().to_owned()))).filter(|(_, b)| !b.is_empty()).collect()
    }).unwrap_or_default()
}

pub fn landing_branch(t: &crate::store::TaskRow, repo: &str) -> Option<String> {
    landing_branches(t).into_iter().find(|(r, _)| r == repo).map(|(_, b)| b)
}

pub fn lands_on_a_bot_branch(t: &crate::store::TaskRow) -> bool {
    let branches = landing_branches(t);
    !branches.is_empty() && branches.iter().all(|(_, b)| crate::types::is_bot_branch(b))
}

pub fn signing_owner(t: &crate::store::TaskRow) -> Option<&str> {
    let bot = (t.close_state.is_none() && t.workflow != crate::types::MERGE_WORKFLOW_NAME)
        .then(|| t.owner.as_deref())
        .flatten()
        .map(str::trim)
        .filter(|o| !o.is_empty())?;
    (!landing_branches(t).is_empty()).then_some(bot)
}

pub fn sign_as_owner(c: &Ctx, input: &SigningIn) -> anyhow::Result<SigningOut> {
    let t = c.store.task(&input.task)?.with_context(|| format!("task {} not found", input.task))?;
    let on_bot_branch = lands_on_a_bot_branch(&t);
    let Some(bot) = signing_owner(&t) else {
        return Ok(SigningOut { signed_by: None, activity_id: None, lands_on_bot_branch: on_bot_branch });
    };
    let mine = |a: &crate::store::ActivityRow| {
        a.kind == "approval" && a.status.as_deref() == Some("approved") && a.result.as_ref().and_then(|r| r.get("actor")).and_then(Value::as_str) == Some(bot)
    };
    let acts = c.store.activities_of(&input.task)?;
    if let Some(earlier) = acts.last().filter(|a| mine(a)) {
        return Ok(SigningOut { signed_by: Some(bot.to_owned()), activity_id: Some(earlier.id), lands_on_bot_branch: on_bot_branch });
    }
    let record = approval_record(&Decision { decision: "approve".into(), reason: None, actor: Some(bot.to_owned()) });
    let act = c.store.record_decided_approval(&input.task, Some(1), "approved", &record)?;
    let mut event = record;
    event["activity_id"] = json!(act);
    event["verifications"] = json!(input.verifications.iter().map(|(id, repo, status)| json!({"id": id, "repo": repo, "status": status})).collect::<Vec<_>>());
    c.events.push(&input.task, "approved", event);
    Ok(SigningOut { signed_by: Some(bot.to_owned()), activity_id: Some(act), lands_on_bot_branch: on_bot_branch })
}

/// The reason a red verification row carries: a timeout is not a failing test, so it says
/// how long the command was allowed to take; otherwise the failing names are listed.
fn verification_reason(item: &str, reds: &[String], timeout_s: u64) -> String {
    if reds.iter().any(|r| r == "<timeout>") {
        format!("verification {item}: <timeout after {timeout_s} s>")
    } else if reds.is_empty() {
        format!("verification {item}: red")
    } else {
        format!("verification {item}: red ({})", reds.join(", "))
    }
}

fn rebase_failed(c: &Ctx, act: i64, t0: Instant, task: &str, repo: &str, error: anyhow::Error) -> anyhow::Error {
    let reason = error.to_string();
    let _ = c.store.finish_activity(act, t0.elapsed().as_secs_f64(), "error", None, None);
    let _ = c.store.set_activity_reason(act, Some(&reason));
    let _ = c.store.set_activity_result(act, &json!({"repo": repo, "outcome": "error", "reason": reason, "activity_id": act}));
    c.events.push(task, "activity", json!({"kind": "rebase", "status": "error", "repo": repo, "reason": reason, "activity_id": act}));
    error
}

fn rebase_records_base(r: &rebase::SyncResult) -> bool {
    r.outcome == "rebased" || (r.outcome == "up-to-date" && !r.reason.as_deref().is_some_and(|s| s.starts_with("already landed")))
}

fn settle_rebase(worktree: &Path, target_exists: bool, base_branch: &str, branch: &str, landing_commit: &str, taken: Option<&rebase::Taken>, r: rebase::SyncResult) -> anyhow::Result<(rebase::SyncResult, bool)> {
    let mut r = r;
    if !target_exists && r.outcome != "unresolved" {
        let tip = rebase::branch_tip(worktree, base_branch)?;
        rebase::create_branch(worktree, branch, &tip)?;
        let tree = match r.tree {
            Some(t) => Some(t),
            None => Some(crate::project::git(worktree, &["rev-parse", &format!("{landing_commit}^{{tree}}")])?),
        };
        r.outcome = "rebased".into();
        r.onto = tip;
        if r.new_commit.is_none() {
            r.new_commit = Some(landing_commit.to_owned());
        }
        r.tree = tree;
        r.reason = Some(format!("landing branch {branch} did not exist: created it from {base_branch}"));
    }
    if let Some(t) = taken.filter(|t| t.moved()) {
        if matches!(r.outcome.as_str(), "up-to-date" | "rebased") {
            r.old_commit = t.round_commit.clone();
            if r.new_commit.is_none() {
                r.new_commit = Some(crate::project::git(worktree, &["rev-parse", "HEAD"])?);
            }
            let words = t.words();
            r.reason = Some(match r.reason.take() {
                Some(prev) if !prev.trim().is_empty() => format!("{words}; {prev}"),
                _ => words,
            });
        }
    }
    let on_the_tip = match (r.outcome.as_str(), r.new_commit.as_deref()) {
        ("rebased", Some(new)) => rebase::is_descendant(worktree, &r.onto, new).unwrap_or(false),
        _ => false,
    };
    let checked_tree = crate::project::git(worktree, &["rev-parse", &format!("{}^{{tree}}", r.old_commit)])?;
    let same_tree = r.tree.as_deref() == Some(checked_tree.as_str());
    let stand = on_the_tip && same_tree && rebase::earned_checks_stand(branch, taken);
    if r.outcome == "rebased" {
        let gate = rebase::gate_after_rebase(stand, &r.old_commit);
        r.reason = Some(match r.reason.take() {
            Some(prev) if !prev.trim().is_empty() => format!("{prev}; {gate}"),
            _ => gate,
        });
    }
    Ok((r, stand))
}

fn changed_of(repos: &[RepoTarget]) -> anyhow::Result<(BTreeMap<String, String>, BTreeMap<String, String>)> {
    let mut changed = BTreeMap::new();
    let mut trees = BTreeMap::new();
    for r in repos {
        let wt = Path::new(&r.worktree);
        let head = crate::project::git(wt, &["rev-parse", "HEAD"])?;
        if head != r.base_commit {
            trees.insert(r.id.clone(), crate::project::git(wt, &["rev-parse", "HEAD^{tree}"])?);
            changed.insert(r.id.clone(), head);
        }
    }
    Ok((changed, trees))
}

pub(crate) fn task_repo_targets(store: &Store, task: &str) -> anyhow::Result<Vec<RepoTarget>> {
    let Some(t) = store.task(task)? else { return Ok(Vec::new()) };
    let Some(p) = store.project(&t.project)? else { return Ok(Vec::new()) };
    let ws = PathBuf::from(&p.workspace);
    let task_dir = ws.join(".sandbar").join("runs").join(&t.id);
    let mut out = Vec::new();
    for w in t.worktrees.as_array().cloned().unwrap_or_default() {
        let (Some(repo), Some(branch), Some(base)) = (w.get("repo").and_then(Value::as_str), w.get("branch").and_then(Value::as_str), w.get("base_commit").and_then(Value::as_str)) else { continue };
        out.push(RepoTarget {
            id: repo.to_owned(),
            branch: branch.to_owned(),
            mode: String::new(),
            base_commit: base.to_owned(),
            worktree: crate::types::task_worktree_dir(&task_dir, &t.id, repo).to_string_lossy().into_owned(),
        });
    }
    Ok(out)
}

pub struct Acts {
    pub c: Ctx,
}


impl Acts {
fn repo_diff_for_task(store: &crate::store::Store, task: &str, repo: &RepoTarget, commit: &str) -> anyhow::Result<crate::builtin::RepoDiff> {
    let recorded = store.task(task).ok().flatten().and_then(|t| {
        let w = t.worktrees.as_array()?.iter().find(|w| w.get("repo").and_then(Value::as_str) == Some(repo.id.as_str()))?;
        w.get("base_commit").and_then(Value::as_str).filter(|b| !b.trim().is_empty()).map(str::to_owned)
    });
    let diff = crate::builtin::RepoDiff::new(repo.id.clone(), PathBuf::from(&repo.worktree), recorded.unwrap_or_else(|| repo.base_commit.clone()), commit);
    Ok(crate::builtin::own_diff(diff, &store.activities_of(task)?))
}
async fn wait_for_builtin<Fut>(tool: &str, mut running: tokio::task::JoinHandle<crate::builtin::Report>, stop: CancellationToken, every: Duration, mut beat: impl FnMut() -> Fut, cancelled: impl Future<Output = ()>) -> anyhow::Result<crate::builtin::Report>
where
    Fut: Future<Output = ()>,
{
    tokio::pin!(cancelled);
    let mut ticks = tokio::time::interval(every);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let ended = loop {
        tokio::select! {
            biased;
            ended = &mut running => break Some(ended),
            _ = &mut cancelled => break None,
            _ = ticks.tick() => beat().await,
        }
    };
    let ended = match ended {
        Some(ended) => ended,
        None => {
            stop.cancel();
            let _ = running.await;
            bail!("cancelled or timed out while the built-in tool {tool} ran: it was told to stop, and nothing it reported after that is used");
        }
    };
    Ok(match ended {
        Ok(report) => report,
        Err(e) => crate::builtin::Report::cannot_run(format!("{tool}: the built-in tool could not run: {e}")),
    })
}
async fn record_not_run(c: &Ctx, act: i64, t0: Instant, input: &VerifyIn, tool: &str, workflow_id: Option<String>, run_id: Option<String>) -> anyhow::Result<VerifyOut> {
    let kind = format!("verify:{}", input.item);
    let tree = crate::project::git(std::path::Path::new(&input.repo.worktree), &["rev-parse", &format!("{}^{{tree}}", input.commit)]).ok();
    let receipt = json!({
        "ticket": input.task,
        "activity": "run_gate",
        "verdict": crate::builtin::NOT_RUN,
        "tree": tree,
        "reds": [],
        "tool": tool,
        "env": {
            "runner": "control-plane",
            "toolchain": tool,
            "fingerprint": format!("builtin:{tool}:v1"),
        },
        "permission": "workspace-write",
        "detail": format!("{tool}: {}", crate::builtin::NOT_KNOWN),
        "findings": [],
        "error": null,
        "note": crate::builtin::NOT_KNOWN,
    });
    finish(c, act, t0, crate::builtin::NOT_RUN, None, None, &input.task, "activity", json!({"kind": kind, "status": crate::builtin::NOT_RUN, "findings": [], "note": crate::builtin::NOT_KNOWN})).await?;
    c.store.blocking().set_activity_reason(act, Some(crate::builtin::NOT_KNOWN)).await?;
    c.store.blocking().set_activity_result(act, &json!({
        "verdict": crate::builtin::NOT_RUN,
        "item": input.item,
        "repo": input.repo.id,
        "tree": tree,
        "workflow_id": workflow_id,
        "run_id": run_id,
        "reds": [],
        "findings": [],
        "note": crate::builtin::NOT_KNOWN,
        "builtin": true,
        "unknown": true,
    })).await?;
    Ok(VerifyOut { receipt, activity_id: act, elapsed_s: t0.elapsed().as_secs_f64() })
}
}

fn worktree_repo_ids(t: &crate::store::TaskRow) -> Vec<String> {
    t.worktrees.as_array().map(|a| a.iter().filter_map(|w| w.get("repo").and_then(Value::as_str).map(str::to_owned)).collect()).unwrap_or_default()
}

pub fn main_checkout_of(worktree: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(worktree.join(".git")).ok()?;
    let gd = PathBuf::from(text.trim().strip_prefix("gitdir:")?.trim());
    let git_dir = gd.ancestors().nth(2)?;
    let repo = git_dir.parent()?;
    repo.is_dir().then(|| repo.to_path_buf())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckoutShape {
    AtTip,
    Stale { behind: Option<usize> },
    Uncommitted(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StaleTip {
    pub tree_holds_it: bool,
    pub landings_behind: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CheckoutFacts {
    pub stale: Option<StaleTip>,
    pub staged: bool,
    pub unstaged: bool,
}

pub fn checkout_shape(f: &CheckoutFacts) -> CheckoutShape {
    if let Some(tip) = f.stale.filter(|tip| tip.tree_holds_it) {
        return CheckoutShape::Stale { behind: tip.landings_behind };
    }
    if !f.staged && !f.unstaged {
        return CheckoutShape::AtTip;
    }
    CheckoutShape::Uncommitted(match (f.staged, f.unstaged) {
        (true, true) => "staged and unstaged changes",
        (true, false) => "staged changes",
        (false, _) => "unstaged changes",
    })
}

fn first_parent(dir: &Path, commit: &str) -> Option<String> {
    let out = crate::project::git(dir, &["rev-list", "--parents", "-n", "1", commit]).ok()?;
    out.split_whitespace().nth(1).map(str::to_owned)
}

fn previous_tip_from_reflog(dir: &Path, branch: &str) -> Option<String> {
    let out = crate::project::git(dir, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}@{{1}}")]).ok()?;
    let tip = out.trim();
    (!tip.is_empty()).then(|| tip.to_owned())
}

const BRANCH_HISTORY_DEPTH: usize = 200;

fn branch_history(dir: &Path, branch: &str, tip: &str) -> Option<Vec<String>> {
    let out = crate::project::git(dir, &["reflog", "show", "--format=%H", &format!("refs/heads/{branch}")]).ok()?;
    let mut seen = std::collections::BTreeSet::new();
    let all: Vec<String> = out.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned).filter(|sha| seen.insert(sha.clone())).collect();
    let at = all.iter().position(|sha| sha == tip)?;
    Some(all[at + 1..].iter().take(BRANCH_HISTORY_DEPTH).cloned().collect())
}

fn checkout_candidates(dir: &Path, branch: &str, sha: &str, supplied: Option<&str>, base: &str) -> Vec<(String, Option<usize>)> {
    let history = branch_history(dir, branch, sha).unwrap_or_default();
    let mut commits: Vec<(String, Option<usize>)> = history.into_iter().enumerate().map(|(i, sha)| (sha, Some(i + 1))).collect();
    let parent = first_parent(dir, sha);
    let fallbacks = [supplied.map(str::trim).filter(|t| !t.is_empty()), parent.as_deref(), Some(base).filter(|b| !b.is_empty())];
    for extra in fallbacks.into_iter().flatten() {
        if extra != sha && !commits.iter().any(|(c, _)| c == extra) {
            commits.push((extra.to_owned(), None));
        }
    }
    commits
}

fn index_is_the_tree_of(dir: &Path, commit: &str) -> bool {
    crate::project::git(dir, &["diff-index", "--cached", "--quiet", "--no-ext-diff", "--no-renames", commit, "--"]).is_ok()
}

fn working_tree_is(dir: &Path, commit: &str) -> bool {
    crate::project::git(dir, &["--no-optional-locks", "diff", "--quiet", commit, "--"]).is_ok()
}

struct CheckoutReading {
    shape: CheckoutShape,
    behind: Option<usize>,
    index_is_old_tip: bool,
}

type RawChange = (String, String, String, String, String, String);

fn raw_changes(dir: &Path, args: &[&str]) -> Option<Vec<RawChange>> {
    let out = crate::project::git_raw(dir, args).ok()?;
    let mut fields = out.split('\0');
    let mut records = Vec::new();
    while let Some(head) = fields.next().filter(|head| !head.is_empty()) {
        let mut parts = head.strip_prefix(':')?.split(' ');
        let src_mode = parts.next()?.to_owned();
        let dst_mode = parts.next()?.to_owned();
        let src_blob = parts.next()?.to_owned();
        let dst_blob = parts.next()?.to_owned();
        let status = parts.next()?.to_owned();
        records.push((fields.next()?.to_owned(), src_mode, src_blob, dst_mode, dst_blob, status));
    }
    Some(records)
}

fn index_landings_behind(dir: &Path, branch: &str, sha: &str) -> Option<usize> {
    let history = branch_history(dir, branch, sha)?;
    let chain: Vec<&str> = std::iter::once(sha).chain(history.iter().map(String::as_str)).collect();
    let mut held_before_move: std::collections::HashMap<(String, String, String), usize> = std::collections::HashMap::new();
    for (i, tips) in chain.windows(2).enumerate() {
        let (newer, older) = (tips[0], tips[1]);
        for (path, mode, blob, _, _, _) in raw_changes(dir, &["diff-tree", "-r", "-z", "--no-renames", "--no-ext-diff", older, newer])? {
            let last = held_before_move.entry((path, mode, blob)).or_insert(i);
            *last = (*last).max(i);
        }
    }
    for (k, commit) in chain.iter().enumerate() {
        let changes = raw_changes(dir, &["diff-index", "--cached", "--raw", "-z", "--no-ext-diff", "--no-renames", commit, "--"])?;
        if changes.iter().any(|(_, _, _, _, _, status)| status == "U") {
            return None;
        }
        let holds_an_older_entry = |(path, _, _, mode, blob, _): &RawChange| held_before_move.get(&(path.clone(), mode.clone(), blob.clone())).is_some_and(|&i| i >= k);
        if !changes.iter().any(holds_an_older_entry) {
            return (k > 0).then_some(k);
        }
    }
    None
}

fn read_checkout(dir: &Path, branch: &str, sha: &str, supplied: Option<&str>, base: &str) -> CheckoutReading {
    let staged = !index_is_the_tree_of(dir, sha);
    let unstaged = crate::project::git(dir, &["--no-optional-locks", "diff", "--quiet"]).is_err();
    let stale = if staged {
        checkout_candidates(dir, branch, sha, supplied, base).into_iter().find_map(|(commit, landings_behind)| {
            index_is_the_tree_of(dir, &commit).then(|| StaleTip { tree_holds_it: working_tree_is(dir, &commit), landings_behind })
        })
    } else {
        None
    };
    let facts = CheckoutFacts { stale, staged, unstaged };
    let behind = match facts.stale {
        Some(tip) => tip.landings_behind,
        None if staged => index_landings_behind(dir, branch, sha),
        None => None,
    };
    CheckoutReading { shape: checkout_shape(&facts), behind, index_is_old_tip: facts.stale.is_some() }
}

/// Read the checkout's index and working tree back from HEAD: the repair for the stale shape.
fn refresh_checkout_to_head(dir: &Path) -> anyhow::Result<()> {
    crate::project::git(dir, &["read-tree", "-u", "--reset", "HEAD"]).map(|_| ())
}

fn what_the_refresh_would_overwrite(dir: &Path, tip: &str) -> anyhow::Result<Option<String>> {
    let untracked = crate::project::git_raw(dir, &["ls-files", "-o", "-z"])?;
    let tracked = crate::project::git_raw(dir, &["ls-tree", "-r", "-z", "--name-only", tip])?;
    let tracked: std::collections::HashSet<&str> = tracked.split('\0').filter(|t| !t.is_empty()).collect();
    let mut dirs: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for t in &tracked {
        for (at, _) in t.match_indices('/') {
            dirs.insert(&t[..at]);
        }
    }
    let mut hits: Vec<&str> = untracked
        .split('\0')
        .filter(|u| !u.is_empty())
        .filter(|u| tracked.contains(u) || dirs.contains(u) || u.match_indices('/').any(|(at, _)| tracked.contains(&u[..at])))
        .collect();
    hits.truncate(5);
    Ok((!hits.is_empty()).then(|| format!("untracked file(s) in the checkout sit where the branch now tracks a path: {}", hits.join(", "))))
}

fn unreadable_untracked_reason(e: &anyhow::Error) -> String {
    format!("the checkout's untracked files could not be read: {e}")
}

fn not_attempted_remedy() -> String {
    "the refresh was not attempted; the next landing tries again".to_owned()
}

fn checkout_not_refreshed_with(why: &str, behind: Option<usize>, remedy: &str) -> String {
    let behind = behind.map(|n| format!("; the checkout is {n} landing(s) behind")).unwrap_or_default();
    format!("main checkout NOT refreshed: {why}{behind}; {remedy}")
}

fn reset_remedy(dir: &Path, branch: &str) -> String {
    format!("run `git -C {} reset --hard {}` after checking `git status`", dir.display(), branch)
}

fn checkout_not_refreshed(dir: &Path, branch: &str, why: &str, behind: Option<usize>) -> String {
    checkout_not_refreshed_with(why, behind, &reset_remedy(dir, branch))
}

fn in_the_way_remedy(branch: &str) -> String {
    format!("move or commit the paths named, and the next landing refreshes the checkout to {branch}")
}

fn behind_with_work_remedy(branch: &str) -> String {
    format!("bring the checkout up to {branch} with the uncommitted work kept, then land it again")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckoutOutcome {
    AtTip,
    Refused(String),
    NotOnBranch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckoutRefresh {
    pub note: String,
    pub behind: Option<usize>,
    pub outcome: CheckoutOutcome,
}

fn left_alone_with(note: String, why: &str, behind: Option<usize>, remedy: &str) -> CheckoutRefresh {
    let warning = checkout_not_refreshed_with(why, behind, remedy);
    CheckoutRefresh { note: format!("{note}; {warning}"), behind, outcome: CheckoutOutcome::Refused(warning) }
}

fn left_alone(dir: &Path, branch: &str, note: String, why: &str, behind: Option<usize>) -> CheckoutRefresh {
    left_alone_with(note, why, behind, &reset_remedy(dir, branch))
}

pub fn refresh_main_checkout(repo: &RepoTarget, sha: &str, branch: &str) -> String {
    refresh_main_checkout_from(repo, sha, branch, None).note
}

pub fn refresh_main_checkout_from(repo: &RepoTarget, sha: &str, branch: &str, previous_tip: Option<&str>) -> CheckoutRefresh {
    let Some(dir) = main_checkout_of(Path::new(&repo.worktree)) else {
        let note = checkout_not_refreshed(Path::new(&repo.worktree), branch, "the main checkout was not found from the worktree", None);
        return CheckoutRefresh { outcome: CheckoutOutcome::Refused(note.clone()), note, behind: None };
    };
    let g = |a: &[&str]| crate::project::git(&dir, a);
    let Ok(head) = g(&["rev-parse", "HEAD"]) else {
        let note = checkout_not_refreshed(&dir, branch, "the main checkout is not a git checkout", None);
        return CheckoutRefresh { outcome: CheckoutOutcome::Refused(note.clone()), note, behind: None };
    };
    let held = g(&["symbolic-ref", "-q", "--short", "HEAD"]).ok();
    if held.as_deref() != Some(branch) {
        let where_it_is = held.map(|b| format!("on branch {b}")).unwrap_or_else(|| "detached".to_owned());
        let note = format!("{} left alone: not on branch {branch} (it is {where_it_is}); {branch} moved and this checkout does not hold it, so nothing was refreshed", dir.display());
        return CheckoutRefresh { note, behind: None, outcome: CheckoutOutcome::NotOnBranch };
    }
    if head != sha {
        let why = format!("HEAD {} is not the landed {} (the branch moved elsewhere)", short(&head), short(sha));
        let behind = landings_behind(&dir, branch, sha);
        return left_alone(&dir, branch, format!("{} left alone: {why}", dir.display()), &why, behind);
    }
    let reading = read_checkout(&dir, branch, sha, previous_tip, &repo.base_commit);
    match reading.shape {
        CheckoutShape::AtTip => CheckoutRefresh { note: format!("{} already at {}", dir.display(), short(sha)), behind: None, outcome: CheckoutOutcome::AtTip },
        CheckoutShape::Uncommitted(what) => {
            let why = format!("the checkout has uncommitted work ({what})");
            let lines = g(&["status", "--porcelain", "--untracked-files=no"]).unwrap_or_default().lines().count();
            left_alone(&dir, branch, format!("{} left alone: {why}; {lines} line(s) in git status", dir.display()), &why, reading.behind)
        }
        CheckoutShape::Stale { .. } => match what_the_refresh_would_overwrite(&dir, sha) {
            Ok(None) => match refresh_checkout_to_head(&dir) {
                Ok(()) => CheckoutRefresh { note: format!("{} refreshed to {}", dir.display(), short(sha)), behind: None, outcome: CheckoutOutcome::AtTip },
                Err(e) => left_alone(&dir, branch, format!("{} NOT refreshed: {e}", dir.display()), &format!("read-tree failed: {e}"), reading.behind),
            },
            Ok(Some(why)) => left_alone_with(format!("{} left alone: {why}", dir.display()), &why, reading.behind, &in_the_way_remedy(branch)),
            Err(e) => {
                let why = unreadable_untracked_reason(&e);
                left_alone_with(format!("{} left alone: {why}", dir.display()), &why, reading.behind, &not_attempted_remedy())
            }
        },
    }
}

pub fn landings_behind(dir: &Path, branch: &str, tip: &str) -> Option<usize> {
    read_checkout(dir, branch, tip, None, "").behind
}

pub fn checkout_differs_from_tip(head: &str, tip: &str, tracked_status: &str) -> bool {
    head != tip || !tracked_status.trim().is_empty()
}

pub fn checkout_warning(project: &str, repo: &str, dir: &Path, branch: &str, head: &str, tip: &str, tracked_status: &str, behind: Option<usize>) -> Option<String> {
    if !checkout_differs_from_tip(head, tip, tracked_status) {
        return None;
    }
    let mut why = if head != tip {
        format!("HEAD {} is not the branch tip {}", short(head), short(tip))
    } else {
        format!("{} line(s) in git status", tracked_status.lines().count())
    };
    if let Some(n) = behind {
        why.push_str(&format!("; the checkout is {n} landing(s) behind"));
    }
    Some(format!("warning: main checkout for {project}/{repo} at {} differs from {branch} tip {} ({why}); run `git -C {} reset --hard {}` after checking `git status`", dir.display(), short(tip), dir.display(), branch))
}

fn short(s: &str) -> String {
    s.get(..12.min(s.len())).unwrap_or(s).to_owned()
}

#[cfg(test)]
mod checkout_tests;

/// The landing's staleness check, run under the repository lock before any evidence is read:
/// `Some(tip)` when the task's commit is no longer a descendant of the branch tip (and the
/// branch does not already carry this task's commit), else `None`. The land step turns
/// `Some(tip)` into its typed `StaleBase` outcome (the workflow's rebase, verify path), so a
/// tip that moved between the rebase step and this landing never waits for a person.
pub(crate) fn landing_target(store: &Store, task: &str, repo: &str, fallback: &str) -> String {
    store.task(task).ok().flatten().and_then(|t| landing_branch(&t, repo)).unwrap_or_else(|| fallback.to_owned())
}

fn open_merge_fix(c: &Ctx, input: &MergeFixIn, act: i64) -> anyhow::Result<MergeFixOut> {
    let Some(p) = c.store.project(&input.project)? else { bail!("project {:?} is not registered", input.project) };
    let loaded = crate::project::load_workspace(Path::new(&p.workspace)).map_err(|r| anyhow::anyhow!("{r}"))?;
    let workflow = crate::api::quickdev_key(&loaded).map_err(|e| anyhow::anyhow!("{}", e.message))?;
    let title = crate::workflow::merge_fix_title(&input.branch, &input.ticket, &input.reds);
    let desc = crate::workflow::merge_fix_spec(&input.ticket, &input.branch, &input.red_briefs);
    let repos: Vec<String> = c.store.task(&input.ticket).ok().flatten().and_then(|t| t.worktrees.as_array().cloned()).unwrap_or_default().iter().filter_map(|w| w.get("repo").and_then(Value::as_str).map(str::to_owned)).collect();
    let prepared = crate::api::prepare_task(&c.store, crate::api::NewTask { jira: None,
        project: input.project.clone(), title: title.clone(), desc, spec_files: Vec::new(),
        tags: vec!["merge-fix".into(), input.ticket.clone()], model_overrides: Value::Null,
        workflow: Some(workflow), repos, created_by: input.owner.clone(), owner: Some(input.owner.clone()),
    })
    .map_err(|e| anyhow::anyhow!("{}", e.message))?;
    let workflow_id = format!("task-{}", prepared.row.id);
    c.store.set_workflow_id(&prepared.row.id, &workflow_id)?;
    Ok(MergeFixOut { task: prepared.row.id, title, input: prepared.input, workflow_id, activity_id: act })
}

pub(crate) fn fix_opened(result: &Option<Value>) -> Option<MergeFixOut> {
    let result = result.as_ref()?;
    let task = result.get("task")?.as_str()?.to_owned();
    let workflow_id = result.get("workflow_id")?.as_str()?.to_owned();
    let title = result.get("title")?.as_str()?.to_owned();
    let input = serde_json::from_value(result.get("input")?.clone()).ok()?;
    let activity_id = result.get("activity_id")?.as_i64()?;
    Some(MergeFixOut { task, title, input, workflow_id, activity_id })
}

pub(crate) fn merge_source(t: &crate::store::TaskRow, repo: &str) -> Option<String> {
    t.worktrees
        .as_array()?
        .iter()
        .find(|w| w.get("repo").and_then(Value::as_str) == Some(repo))?
        .get("merge_source")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn worktree_note<'a>(t: &'a crate::store::TaskRow, repo: &str, key: &str) -> Option<&'a str> {
    t.worktrees.as_array()?.iter().find(|w| w.get("repo").and_then(Value::as_str) == Some(repo))?.get(key).and_then(Value::as_str)
}

pub(crate) fn rebase_from(t: &crate::store::TaskRow, repo: &str) -> Option<String> {
    worktree_note(t, repo, "rebase_from").map(str::to_owned)
}

pub(crate) fn rebase_stopped_at(t: &crate::store::TaskRow, repo: &str) -> Option<String> {
    worktree_note(t, repo, "rebase_stopped_at").map(str::to_owned)
}

fn note_merge_candidate(c: &Ctx, t: &crate::store::TaskRow, repo: &str, worktree: &Path, r: &rebase::SyncResult) -> anyhow::Result<()> {
    let mut wts = t.worktrees.as_array().cloned().unwrap_or_default();
    let Some(w) = wts.iter_mut().find(|w| w.get("repo").and_then(Value::as_str) == Some(repo)) else { return Ok(()) };
    let was = w.get("merge_source_commit").cloned();
    match r.outcome.as_str() {
        "conflict" => {
            w["rebase_from"] = json!(r.old_commit);
            w["rebase_stopped_at"] = json!(crate::project::git(worktree, &["rev-parse", "HEAD"]).unwrap_or_default());
        }
        "rebased" | "up-to-date" => {
            if let Some(o) = w.as_object_mut() {
                o.remove("rebase_from");
                o.remove("rebase_stopped_at");
            }
            w["merge_source_commit"] = json!(r.new_commit.as_deref().unwrap_or(&r.old_commit));
            w["base_commit"] = json!(r.onto);
        }
        _ => {}
    }
    let moved = w.get("merge_source_commit") != was.as_ref();
    c.store.set_worktrees(&t.id, &wts)?;
    if moved {
        c.store.set_desc(&t.id, &crate::api::merge_description_of(&c.store, &t.project, &json!(wts)))?;
    }
    Ok(())
}

fn resolution_against(store: &Store, task: &str, repo: &str) -> anyhow::Result<Option<String>> {
    let acts = store.activities_of(task)?;
    let conflicted = acts.iter().rposition(|a| {
        a.kind == "rebase"
            && a.status.as_deref() == Some("conflict")
            && a.result.as_ref().and_then(|r| r.get("repo")).and_then(Value::as_str) == Some(repo)
    });
    let Some(at) = conflicted else { return Ok(None) };
    let onto = acts[at].result.as_ref().and_then(|r| r.get("onto")).and_then(Value::as_str).map(str::trim).filter(|o| !o.is_empty()).map(str::to_owned);
    let round_ran = acts[at + 1..].iter().any(|a| a.kind == "agent");
    Ok(onto.filter(|_| round_ran))
}

pub(crate) fn red_item_name(red: &str) -> &str {
    red.split_once(": ").map(|(item, _)| item).unwrap_or(red).trim()
}

fn landing_red_items(store: &Store, task: &str, repo: &str, items_of_repo: &[String], tree: &str, run_id: &str, reds: &[String]) -> anyhow::Result<Vec<Value>> {
    let mut items: Vec<Value> = Vec::new();
    for row in store.verification_rows(task, tree, run_id)? {
        let Some(result) = row.result.as_ref() else { continue };
        let Some(item) = result.get("item").and_then(Value::as_str) else { continue };
        let mine = result.get("repo").and_then(Value::as_str).map(|r| r == repo).unwrap_or_else(|| items_of_repo.iter().any(|i| i == item));
        if !mine || matches!(row.status.as_deref(), Some("green" | crate::builtin::NOT_RUN)) || items.iter().any(|i| i.get("item").and_then(Value::as_str) == Some(item)) {
            continue;
        }
        items.push(json!({
            "item": item, "verdict": row.status.clone().unwrap_or_default(), "reds": result.get("reds").cloned().unwrap_or_else(|| json!([])),
            "findings": result.get("findings").cloned().unwrap_or_else(|| json!([])), "error": result.get("error").cloned().unwrap_or(Value::Null), "reason": row.reason,
        }));
    }
    for red in reds {
        let name = red_item_name(red);
        if items_of_repo.iter().any(|i| i == name) && !items.iter().any(|i| i.get("item").and_then(Value::as_str) == Some(name)) {
            items.push(json!({"item": name, "verdict": "no receipt", "reds": [red], "findings": [], "error": Value::Null, "reason": Value::Null}));
        }
    }
    Ok(items)
}

pub(crate) fn stale_base(worktree: &Path, branch: &str, commit: &str, task: &str) -> anyhow::Result<Option<String>> {
    if check::already_landed(worktree, branch, commit, Some(task))?.is_some() {
        return Ok(None);
    }
    let tip = rebase::branch_tip(worktree, branch)?;
    Ok((!rebase::is_descendant(worktree, &tip, commit)?).then_some(tip))
}

/// What differs between each worktree's HEAD and its recorded `base_commit` (`git diff
/// --numstat`), for the reviewer. An unchanged worktree is not listed.
pub fn changes_of(repos: &[RepoTarget]) -> anyhow::Result<Vec<ChangeSummary>> {
    let mut out = Vec::new();
    for r in repos {
        let wt = Path::new(&r.worktree);
        if !wt.join(".git").exists() {
            continue;
        }
        let head = crate::git_reads::refs_text(wt, &["rev-parse", "HEAD"], || crate::project::git(wt, &["rev-parse", "HEAD"]))?;
        if head == r.base_commit {
            continue;
        }
        let (files, additions, deletions) = numstat(wt, &r.base_commit, &head, None)?;
        out.push(ChangeSummary { repo: r.id.clone(), branch: r.branch.clone(), base_commit: r.base_commit.clone(), commit: head, files, additions, deletions });
    }
    Ok(out)
}

/// `git diff --numstat <a> <b> [-- path]`: per file (path, additions, deletions; a binary
/// file is "-/-", counted as 0) and the totals.
pub fn numstat(dir: &Path, a: &str, b: &str, path: Option<&str>) -> anyhow::Result<(Vec<FileChange>, u64, u64)> {
    let mut args = vec!["diff", "--numstat", a, b];
    if let Some(p) = path {
        args.push("--");
        args.push(p);
    }
    let text = crate::git_reads::refs_text(dir, &args, || crate::project::git(dir, &args))?;
    let mut files = Vec::new();
    for line in text.lines() {
        let mut it = line.splitn(3, '\t');
        let (Some(x), Some(y), Some(p)) = (it.next(), it.next(), it.next()) else { continue };
        let n = |s: &str| s.parse::<u64>().unwrap_or(0);
        files.push(FileChange { path: p.trim_start_matches('"').to_owned(), additions: n(x), deletions: n(y) });
    }
    let additions = files.iter().map(|f| f.additions).sum();
    let deletions = files.iter().map(|f| f.deletions).sum();
    Ok((files, additions, deletions))
}


#[cfg(test)]
mod builtin_wait_tests;

#[cfg(test)]
mod worktree_set_tests;

#[cfg(test)]
mod close_tests;

#[cfg(test)]
mod mount_tests;

#[cfg(test)]
mod land_failure_tests;

#[cfg(test)]
mod land_timing_tests;

#[cfg(test)]
mod land_only_wait_tests;

#[cfg(test)]
mod slot_wait_tests;

/// Fault scenario C1, at the landing: two tasks start at one base commit; the first lands while
/// the second's rebase step already said "up-to-date"; the second's landing must re-check the
/// tip under the repository lock, come back as the typed `StaleBase` outcome, and leave the
/// workflow's rebase and verify path to finish it, never a person. A compare-and-swap that
/// fails anyway (another writer moved the tip between the check and `update-ref`) is retried
/// once; only the second failure waits, with its named reason. A rebase conflict still waits.
#[cfg(test)]
mod landing_tip_move_tests;

#[cfg(test)]
mod bot_landing_tests;

#[cfg(test)]
mod checkout_landing_tests;

#[cfg(test)]
mod bot_signing_tests;

#[cfg(test)]
mod wait_tests;

#[cfg(test)]
mod usage_tests;

pub mod rebase;
pub mod land_only;
pub mod merge;
pub mod unverified;
pub mod check;
