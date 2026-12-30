use super::*;

use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MergeSync {
    GoOn,
    Conflict { reasons: Vec<String>, files: Vec<String>, tips: Vec<String> },
    Stopped { reason: String },
}

pub(crate) fn merge_stopped_reason(reasons: &[String]) -> String {
    format!("{}; the ticket cannot bring the branch up to date by itself; continue tries again, reject closes the ticket (cause: {CAUSE_REBASE})", reasons.join("; "))
}

pub(crate) fn merge_sync_next(outcomes: &[RebaseOut]) -> MergeSync {
    let mut reasons: Vec<String> = Vec::new();
    let mut files: Vec<String> = Vec::new();
    let mut tips: Vec<String> = Vec::new();
    let mut stopped: Vec<String> = Vec::new();
    for o in outcomes {
        let said = o.reason.clone().filter(|r| !r.trim().is_empty());
        match o.outcome.as_str() {
            "conflict" => {
                reasons.push(said.unwrap_or_else(|| format!("rebase conflict (repository {})", o.repo)));
                files.extend(o.conflicts.iter().cloned());
                tips.push(o.onto.clone());
            }
            "rebased" | "up-to-date" => {}
            other => stopped.push(said.map(|r| format!("bringing {} up to date ended as {other}: {r}", o.repo)).unwrap_or_else(|| format!("bringing {} up to date ended as {other}", o.repo))),
        }
    }
    if !stopped.is_empty() {
        return MergeSync::Stopped { reason: merge_stopped_reason(&stopped) };
    }
    if !reasons.is_empty() {
        return MergeSync::Conflict { reasons, files: unique(&files), tips: unique(&tips) };
    }
    MergeSync::GoOn
}

pub(crate) fn merge_resolution_spec(ticket: &str, branch: &str, tips: &[String], files: &[String]) -> String {
    let tips = if tips.is_empty() { "the project branch's tip".to_owned() } else { tips.join(", ") };
    let files = if files.is_empty() { "the paths the conflict named".to_owned() } else { files.join(", ") };
    format!(
        "The merge ticket {ticket} for {branch} brings the branch up to date onto the project's branch, and its rebase stopped on a conflict in this worktree.\nmain moved to {tips}; the rebase is stopped at the commit that conflicted, these paths left unmerged: {files}.\nResolve the conflicts in: {files}. Keep both sides' intent: do not drop either side's change to make the conflict go away.\nYour last step is to stage each resolved path: `git add <path>` for every one of {files}. This staging is the round's one git write, and it is part of the resolution: the rebase is continued from what is staged, so a path left unstaged is not resolved as far as git is concerned. Nothing is committed here and the rebase is not continued: never `git commit`, `git rebase --continue`, `git push` or any other git command that changes history or remotes. When this round ends with no conflict markers and no unmerged paths, it is done; the control plane continues the rebase itself, and a conflict it stops at after that is another round's.\nDo not run the project's verifications here: they run on the rebased tree once the rebase is finished, which this half-applied worktree is not.\n"
    )
}

pub(crate) fn merge_rebase_wait_reason(reasons: &[String], attempts: i64, tips: &[String], files: &[String], bot: &str) -> String {
    let base = reasons.join("; ");
    let files = if files.is_empty() { "the files the rebase named".to_owned() } else { files.join(", ") };
    let tips = if tips.is_empty() { "the current main tip".to_owned() } else { tips.join(", ") };
    let prefix = if base.trim().is_empty() { format!("rebase conflict on main (onto {tips}): {files}") } else { base };
    format!(
        "{prefix}; {attempts} resolution round(s) were tried for bot {bot}; the bot has no resolution to give by itself (the round limit). bot {bot}: resolve the conflicting files in the ticket's worktree, stage them yourself with `git add`, and finish the rebase with bot_action resolve_rebase on this ticket; a person: continue runs one more resolution round, reject closes the ticket (cause: {CAUSE_REBASE})"
    )
}

pub(crate) fn merge_round_after_reason(reason: &str, words: &str, bot: &str) -> String {
    let reason = if reason.trim().is_empty() { "rebase conflict on main" } else { reason };
    format!(
        "{reason}; the resolution {words}; bot {bot}: resolve the conflicting files in the ticket's worktree, stage them yourself with `git add`, and finish the rebase with bot_action resolve_rebase on this ticket; a person: continue runs one more resolution round, reject closes the ticket (cause: {CAUSE_REBASE})"
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MergeConflictStep {
    Round { round: i64 },
    Wait { reason: String },
}

pub(crate) fn merge_conflict_step(said: &str, used: i64, limit: i64, last_round: Option<bool>, last_words: Option<&str>, reasons: &[String], tips: &[String], files: &[String], bot: &str) -> MergeConflictStep {
    match last_round {
        Some(false) => MergeConflictStep::Wait { reason: merge_round_after_reason(said, last_words.unwrap_or_default(), bot) },
        _ if used < limit => MergeConflictStep::Round { round: used + 1 },
        _ => MergeConflictStep::Wait { reason: merge_rebase_wait_reason(reasons, used, tips, files, bot) },
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MergeFixStep {
    Open,
    Limit { reason: String },
}

pub(crate) fn merge_fix_limit_reason(opened: usize, reds: &[String]) -> String {
    format!(
        "verification red on the merge candidate: {}; {opened} fix task(s) were opened for the bot's branch and the candidate is still red, so the bot has no fix to give (the round limit); continue runs the verifications again and opens one more fix task while the candidate is red, reject closes the ticket (nothing merges on a red candidate)",
        reds.join("; ")
    )
}

pub(crate) fn merge_fix_step(opened: usize, limit: i64, reds: &[String]) -> MergeFixStep {
    if (opened as i64) < limit.max(0) {
        MergeFixStep::Open
    } else {
        MergeFixStep::Limit { reason: merge_fix_limit_reason(opened, reds) }
    }
}

pub(crate) fn merge_fix_title(branch: &str, ticket: &str, reds: &[String]) -> String {
    let items: Vec<String> = unique(&reds.iter().map(|r| crate::activities::red_item_name(r).to_owned()).collect::<Vec<_>>());
    format!("fix {branch} for merge {ticket}: {}", items.join(", "))
}

pub(crate) fn merge_fix_spec(ticket: &str, branch: &str, briefs: &[String]) -> String {
    let head = format!(
        "The merge ticket {ticket} for {branch} ran the project's verifications on the candidate and found the rows below red. Fix every one of them on this branch: the task lands on {branch}, the ticket then brings the branch up to date and runs its verifications again, and a person approves the merge. Never approve the merge ticket yourself: a merge is a person's decision."
    );
    verification_rework_spec(&head, briefs)
}

pub(crate) fn fix_task_standpoint(t: &crate::store::TaskRow, acts: &[crate::store::ActivityRow]) -> MergeFixStateOut {
    let reason = crate::api::task_reason(acts);
    match t.close_state.as_deref() {
        Some("completed") => MergeFixStateOut { state: "landed".into(), owner: t.owner.clone(), reason, close_state: t.close_state.clone() },
        Some(_) => MergeFixStateOut { state: "canceled".into(), owner: t.owner.clone(), reason, close_state: t.close_state.clone() },
        None if t.owner.is_none() => MergeFixStateOut { state: "handed_back".into(), owner: None, reason: crate::api::handed_back_line(acts).or(reason), close_state: None },
        None => MergeFixStateOut { state: "running".into(), owner: t.owner.clone(), reason, close_state: None },
    }
}

pub(crate) fn merge_fix_wait_reason(fix: &str, state: &MergeFixStateOut) -> String {
    let why = state.reason.as_deref().map(str::trim).filter(|w| !w.is_empty()).map(|w| format!(" ({w})")).unwrap_or_default();
    let what = match state.state.as_str() {
        "canceled" => format!("the fix task {fix} was canceled{why}: the bot has no fix to give"),
        _ => format!("the fix task {fix} was handed back to a person{why}: the bot has no fix to give"),
    };
    format!("{what}; continue runs the verifications again and opens one more fix task while the candidate is red, reject closes the ticket (nothing merges on a red candidate)")
}

pub(crate) fn merge_verify_repo(repo: &RepoTarget, onto: &BTreeMap<String, String>) -> RepoTarget {
    let mut r = repo.clone();
    if let Some(tip) = onto.get(&r.id) {
        r.base_commit = tip.clone();
    }
    r
}

pub(crate) fn merge_repos_now(input: &TaskInput, onto: &BTreeMap<String, String>) -> Vec<RepoTarget> {
    input.repos.iter().map(|r| merge_verify_repo(r, onto)).collect()
}

pub(crate) fn merge_candidate_note(out: &RebaseOut, changed: &mut BTreeMap<String, String>, onto: &mut BTreeMap<String, String>) {
    if matches!(out.outcome.as_str(), "rebased" | "up-to-date") {
        onto.insert(out.repo.clone(), out.onto.clone());
        changed.insert(out.repo.clone(), out.new_commit.clone().unwrap_or_else(|| out.old_commit.clone()));
    }
}

pub(crate) fn merge_wait_verifications(input: &TaskInput, changed: &BTreeMap<String, String>, green: Option<&BTreeMap<String, Value>>) -> Vec<(String, String, String)> {
    let (Some(f), Some(green)) = (input.repos.first(), green) else { return Vec::new() };
    verification_runs(input, changed, f).into_iter().map(|r| (r.id.clone(), r.repo.id.clone(), receipt_status(green, &r.key).to_owned())).collect()
}

pub(crate) const PATCH_MERGE_AUTO_APPROVE: &str = "merge-v7-auto-approve";

pub(crate) fn merge_auto_approves(answer: &MergeAutoApproveOut, reds: &[String], verifications: Option<&[(String, String, String)]>) -> bool {
    answer.on && answer.fix_in_flight.is_empty() && reds.is_empty() && verifications.is_some_and(|runs| runs.iter().all(|(_, _, status)| status == "green"))
}

pub(crate) fn auto_approve_decision() -> Decision {
    Decision { decision: "approve".to_owned(), reason: None, actor: Some(crate::settings::AUTO_APPROVE_MERGES.to_owned()) }
}

pub const PATCH_MERGE_UP_TO_DATE_RULE: &str = "A merge ticket that exists before this release keeps its old shape for the life of its run, and a person closes it; a bot opens a new one.";

pub fn merge_run_brings_its_branch_up_to_date(ctx: &WorkflowContext<Merge>) -> bool {
    ctx.patched(PATCH_MERGE_UP_TO_DATE)
}

pub(crate) const PATCH_MERGE_LANDS_BROUGHT: &str = "merge-v4-lands-brought";

pub(crate) const MERGE_LANDING_TRIES: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MergeLanding {
    pub approved: BTreeMap<String, String>,
    pub tries: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct MergeBrought {
    pub outcomes: Vec<RebaseOut>,
    pub first_pass: bool,
}

#[derive(Debug)]
pub(crate) enum BroughtUp {
    Closed(RunResult),
    UpToDate(MergeBrought),
}

pub(crate) fn merge_project_branch_moved(refusal: &str) -> bool {
    refusal.contains(" is not a fast-forward of ")
}

pub(crate) fn merge_landing_kept(landing: Option<&MergeLanding>, refusal: &str) -> Option<MergeLanding> {
    let landing = landing?;
    if landing.tries >= MERGE_LANDING_TRIES || !merge_project_branch_moved(refusal) {
        return None;
    }
    Some(MergeLanding { approved: landing.approved.clone(), tries: landing.tries + 1 })
}

pub(crate) fn merge_brought_the_approved(brought: &MergeBrought, landing: &MergeLanding) -> bool {
    brought.first_pass
        && !landing.approved.is_empty()
        && brought.outcomes.len() == landing.approved.len()
        && brought.outcomes.iter().all(|o| landing.approved.get(&o.repo) == Some(&o.old_commit) && matches!(o.outcome.as_str(), "rebased" | "up-to-date"))
}

pub(crate) fn merge_brought_words(branch: &str, brought: &MergeBrought) -> String {
    let lines: Vec<String> = brought
        .outcomes
        .iter()
        .map(|o| match (o.outcome.as_str(), o.new_commit.as_deref()) {
            ("rebased", Some(new)) => format!("{}: rebased {} onto {} as {}", o.repo, o.old_commit, o.onto, new),
            ("up-to-date", _) => format!("{}: stands at {}, on the project branch's line already", o.repo, o.old_commit),
            _ => format!("{}: {}", o.repo, o.outcome),
        })
        .collect();
    if lines.is_empty() {
        return format!("the ticket then brought {branch} up to date itself");
    }
    let how = if brought.first_pass { " itself" } else { " itself, after an earlier pass stopped for a conflict or a person" };
    format!("the ticket then brought {branch} up to date{how} ({})", lines.join("; "))
}

pub(crate) fn merge_refusal_reason(refusal: &str, branch: &str, brought: &MergeBrought) -> String {
    format!("{refusal}; {}; the project's verifications ran again on the candidate it pinned", merge_brought_words(branch, brought))
}

#[workflow]
#[derive(Default, Clone)]
pub struct Merge {
    pub state: &'static str,
    pub detail: String,
    pub reds: Vec<String>,
    pub fix_tasks: Vec<String>,
    pub decision: Option<Decision>,
    pub resolved: Option<RebaseResolved>,
    pub wait_kind: Option<WaitKind>,
    pub approval_activity: i64,
    pub round_active: bool,
    pub cause: Option<String>,
    pub last_round: Option<bool>,
    pub last_words: Option<String>,
}

#[derive(Default)]
struct MergeVerdicts {
    reds: Vec<String>,
    red_briefs: Vec<String>,
    green: BTreeMap<String, Value>,
    unmeasured: Vec<(String, String)>,
}

#[workflow_methods]
impl Merge {
    #[query]
    pub fn state(&self, _ctx: &WorkflowContextView) -> Value {
        json!({
            "state": self.state, "detail": self.detail, "reds": self.reds, "fix_tasks": self.fix_tasks,
            "waiting_approval": self.state == "awaiting_ruling", "round_active": self.round_active,
            "waiting_for": self.wait_kind.map(WaitKind::as_str), "cause": self.cause,
        })
    }

    #[signal]
    pub fn decide(&mut self, _ctx: &mut temporalio_workflow::SyncWorkflowContext<Self>, d: Decision) {
        if self.decision.is_none() {
            self.decision = Some(d);
        }
    }

    #[signal]
    pub fn rebase_resolved(&mut self, _ctx: &mut temporalio_workflow::SyncWorkflowContext<Self>, r: RebaseResolved) {
        if self.resolved.is_none() {
            self.resolved = Some(r);
        }
    }

    pub(crate) fn set(ctx: &mut WorkflowContext<Self>, state: &'static str, detail: &str) {
        ctx.state_mut(|s| {
            s.state = state;
            s.detail = detail.to_owned();
            s.wait_kind = None;
            s.cause = None;
        });
    }

    pub(crate) fn begin_round(ctx: &mut WorkflowContext<Self>) {
        ctx.state_mut(|s| s.round_active = true);
    }

    pub(crate) fn end_round(ctx: &mut WorkflowContext<Self>) {
        ctx.state_mut(|s| s.round_active = false);
    }

    fn close_input(input: &TaskInput, close_state: &str, reason: Option<String>, landed: Vec<(String, String)>, actor: Option<String>) -> CloseIn {
        CloseIn {
            task: input.task.clone(), project: input.project.clone(), workspace: input.workspace.clone(),
            title: input.title.clone(), desc: input.desc.clone(), spec_files: input.spec_files.clone(),
            close_state: close_state.into(), reason, landed, history: input.history.clone(),
            token_ids: Vec::new(), rounds: 1, no_checks: false, actor, review_note: None,
        }
    }

    async fn close(ctx: &mut WorkflowContext<Self>, input: &TaskInput, close_state: &str, reason: Option<String>, landed: Vec<(String, String)>, actor: Option<String>) -> RunResult {
        Self::set(ctx, "closed", "closing");
        match ctx.execute_activity(Acts::close, Self::close_input(input, close_state, reason.clone(), landed.clone(), actor), quick_options()).await {
            Ok(c) => RunResult { close_state: c.close_state, reason: c.reason, landed, history_error: c.history_error },
            Err(e) => RunResult { close_state: "canceled".into(), reason: Some(format!("close did not run: {}", activity_message(&e))), landed, history_error: None },
        }
    }

    fn rejected(decision: &Decision) -> String {
        let why = decision.reason.clone().unwrap_or_default();
        if why.trim().is_empty() { "rejected by a person (no reason given)".to_owned() } else { why }
    }

    fn bot_of(input: &TaskInput) -> String {
        input.merge_sources.values().next().and_then(|s| bot_name_of_branch(s).map(str::to_owned)).unwrap_or_default()
    }

    fn branch_of(input: &TaskInput) -> String {
        input.merge_sources.values().next().cloned().unwrap_or_default()
    }

    async fn auto_approved(ctx: &mut WorkflowContext<Self>, input: &TaskInput, changed: &BTreeMap<String, String>, green: Option<&BTreeMap<String, Value>>) -> Result<bool, Cancelled> {
        let answer = ctx.execute_activity(Acts::merge_auto_approve, MergeAutoApproveIn { ticket: input.task.clone() }, quick_options()).await;
        let answer = match answer {
            Ok(a) => a,
            Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "approval".into(), reason: format!("cancelled while asking whether the ticket approves itself: {e}") }),
            Err(e) => {
                eprintln!("[merge] task {}: cannot read the auto_approve_merges setting: {}; the ticket asks a person", input.task, activity_message(&e));
                return Ok(false);
            }
        };
        let reds = ctx.state(|s| s.reds.clone());
        let verifications = green.map(|g| merge_wait_verifications(input, changed, Some(g)));
        Ok(merge_auto_approves(&answer, &reds, verifications.as_deref()))
    }

    async fn wait_for_person(
        ctx: &mut WorkflowContext<Self>,
        input: &TaskInput,
        changed: &BTreeMap<String, String>,
        green: Option<&BTreeMap<String, Value>>,
        onto: &BTreeMap<String, String>,
        reason: Option<String>,
        kind: WaitKind,
    ) -> Result<Decision, Cancelled> {
        let verifications = merge_wait_verifications(input, changed, green);
        let required = ctx.execute_activity(Acts::approval_required, ApprovalRequiredIn { task: input.task.clone(), repos: merge_repos_now(input, onto), verifications, reason: reason.clone(), rebased_onto: None }, quick_options()).await;
        let approval_activity = match required {
            Ok(r) => r.activity_id,
            Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "approval".into(), reason: format!("cancelled while recording the merge approval: {e}") }),
            Err(e) => return Err(Cancelled { during: "approval".into(), reason: format!("cannot open the merge approval: {}", activity_message(&e)) }),
        };
        ctx.state_mut(|s| {
            s.approval_activity = approval_activity;
            s.decision = None;
            s.resolved = None;
        });
        Self::set(ctx, "awaiting_ruling", reason.as_deref().unwrap_or("waiting for approval"));
        ctx.state_mut(|s| s.wait_kind = Some(kind));
        if kind == WaitKind::Approval && ctx.patched(PATCH_MERGE_AUTO_APPROVE) && Self::auto_approved(ctx, input, changed, green).await? {
            ctx.state_mut(|s| s.decision = Some(auto_approve_decision()));
        }
        let mut latch = MergeLatch { ctx };
        let decision = await_decision_on(&mut latch, Wait::from(kind), "a merge ticket waited for a person").await?;
        Self::record_decision(latch.ctx, input, approval_activity, decision.clone()).await;
        Ok(decision)
    }

    async fn verify(ctx: &mut WorkflowContext<Self>, input: &TaskInput, changed: &BTreeMap<String, String>, onto: &BTreeMap<String, String>) -> Result<MergeVerdicts, Cancelled> {
        let item_again = ctx.patched(PATCH_MERGE_VERIFY_AGAIN);
        let unmeasured_items = ctx.patched(PATCH_MERGE_UNMEASURED_ITEMS);
        let mut again: BTreeSet<String> = BTreeSet::new();
        let mut out = MergeVerdicts::default();
        let Some(fallback) = input.repos.first().cloned() else { return Ok(out) };
        for r in verification_runs(input, changed, &fallback) {
            let item = r.id.clone();
            let vrepo = merge_verify_repo(&r.repo, onto);
            let repo_id = vrepo.id.clone();
            let timeout_s = r.timeout_s;
            let step = r.key.clone();
            let vcommit = merge_verify_commit(&vrepo, changed);
            let mut runs = 0;
            let verdict = loop {
                Self::set(ctx, "verifying", &step);
                let outcome = ctx.execute_activity(Acts::verify, VerifyIn {
                    task: input.task.clone(), item: item.clone(), repo: vrepo.clone(), commit: vcommit.clone(),
                    command: r.command.clone().unwrap_or_default(), tool: r.tool.clone(),
                    workspace: input.workspace.clone(), timeout_s, runtime: r.runtime.clone(), run_dir: input.run_dir.clone(),
                }, gate_options_for(timeout_s)).await;
                let lost = matches!(&outcome, Err(e) if item_again && !again.contains(&step) && verify_runs_again(&e));
                if lost {
                    again.insert(step.clone());
                    if let Err(e) = &outcome {
                        eprintln!("[merge] task {}: {step} ended without a receipt ({}), an infrastructure interruption: the item is started again", input.task, activity_message(e));
                    }
                }
                match ItemVerdict::of(&r, outcome)? {
                    ItemVerdict::Unmeasured { .. } if lost || (unmeasured_items && runs < UNMEASURED_RUNS) => {
                        runs += 1;
                        continue;
                    }
                    verdict => break verdict,
                }
            };
            match verdict {
                ItemVerdict::Measured(v) => Self::record_merge_receipt(&mut out, &step, &item, &repo_id, timeout_s, v),
                ItemVerdict::Unmeasured { why: _, receipt: Some(v) } if !unmeasured_items => Self::record_merge_receipt(&mut out, &step, &item, &repo_id, timeout_s, v),
                ItemVerdict::Unmeasured { why, receipt: None } if !unmeasured_items => {
                    out.reds.push(format!("{item}: {why}"));
                    out.red_briefs.push(format!("{item} (repository {repo_id}): verdict red — {why}"));
                }
                ItemVerdict::Unmeasured { why, .. } => out.unmeasured.push((item, why)),
            }
        }
        Ok(out)
    }

    fn record_merge_receipt(out: &mut MergeVerdicts, step: &str, item: &str, repo_id: &str, timeout_s: u64, v: VerifyOut) {
        let verdict = v.receipt.get("verdict").and_then(Value::as_str).unwrap_or("red");
        let mut receipt = v.receipt.clone();
        if receipt.get("elapsed_s").is_none() {
            receipt["elapsed_s"] = json!(v.elapsed_s);
        }
        if verdict == crate::builtin::NOT_RUN {
            out.green.insert(step.to_owned(), receipt);
        } else if verdict != "green" {
            out.reds.push(verification_red_summary(item, &v.receipt, timeout_s));
            out.red_briefs.push(verification_red_brief(item, repo_id, &v.receipt, timeout_s));
        } else {
            out.green.insert(step.to_owned(), receipt);
        }
    }

    #[run]
    pub async fn run(ctx: &mut WorkflowContext<Self>, input: TaskInput) -> WorkflowResult<RunResult> {
        Self::set(ctx, "pending", "workflow started (merge ticket)");
        let r = Self::steps(ctx, input.clone()).await;
        match r {
            Ok(r) => run_end(r),
            Err(Cancelled { during, reason }) => {
                Self::set(ctx, "closed", "closing after cancellation");
                let _ = during;
                Ok(Self::close(ctx, &input, "canceled", Some(reason), Vec::new(), None).await)
            }
        }
    }

    async fn steps(ctx: &mut WorkflowContext<Self>, input: TaskInput) -> Result<RunResult, Cancelled> {
        let up_to_date = merge_run_brings_its_branch_up_to_date(ctx);
        let lands_brought = ctx.patched(PATCH_MERGE_LANDS_BROUGHT);
        let branch = Self::branch_of(&input);
        let bot = Self::bot_of(&input);
        let mut changed = input.merge_commits.clone();
        let mut onto: BTreeMap<String, String> = BTreeMap::new();
        let mut reason: Option<String> = None;
        let mut refused: Option<String> = None;
        let mut landing: Option<MergeLanding> = None;
        let mut fix_tasks: Vec<String> = Vec::new();
        let mut extra_fix: i64 = 0;
        'candidate: loop {
            let mut brought: Option<MergeBrought> = None;
            if up_to_date {
                match Self::bring_up_to_date(ctx, &input, &mut changed, &mut onto).await? {
                    BroughtUp::Closed(done) => return Ok(done),
                    BroughtUp::UpToDate(b) => {
                        if landing.as_ref().is_some_and(|l| !merge_brought_the_approved(&b, l)) {
                            landing = None;
                        } else if let Some(l) = landing.as_mut() {
                            l.approved = changed.clone();
                        }
                        brought = Some(b);
                    }
                }
            }
            Self::set(ctx, "verifying", "verifying the merge candidate");
            let MergeVerdicts { reds, red_briefs, green, unmeasured } = Self::verify(ctx, &input, &changed, &onto).await?;
            ctx.state_mut(|s| s.reds = reds.clone());
            if up_to_date && !reds.is_empty() {
                landing = None;
                match Self::fix_red_candidate(ctx, &input, &reds, &red_briefs, &mut fix_tasks, &mut extra_fix, &changed, &green, &onto, &branch, &bot).await? {
                    RedEnd::Closed(done) => return Ok(done),
                    RedEnd::Again(why) => {
                        reason = why;
                        refused = None;
                        continue 'candidate;
                    }
                }
            }
            if !unmeasured.is_empty() {
                landing = None;
            }
            if landing.is_none() {
                let wait_reason = if !unmeasured.is_empty() {
                    Some(format!("{}; approve runs the verifications again, reject closes the ticket", unmeasured_reason(&unmeasured)))
                } else if !reds.is_empty() {
                    Some(format!("verification red on the merge candidate: {}", reds.join("; ")))
                } else {
                    match (refused.as_deref(), brought.as_ref()) {
                        (Some(said), Some(b)) => Some(merge_refusal_reason(said, &branch, b)),
                        _ => reason.clone(),
                    }
                };
                let decision = Self::wait_for_person(ctx, &input, &changed, Some(&green), &onto, wait_reason, WaitKind::Approval).await?;
                if decision.decision == "reject" {
                    return Ok(Self::close(ctx, &input, "canceled", Some(Self::rejected(&decision)), Vec::new(), None).await);
                }
                if !reds.is_empty() {
                    reason = Some(format!("verification red on the merge candidate: {}", reds.join("; ")));
                    continue;
                }
                if !unmeasured.is_empty() {
                    reason = Some(unmeasured_reason(&unmeasured));
                    continue;
                }
                if lands_brought {
                    landing = Some(MergeLanding { approved: changed.clone(), tries: 0 });
                }
            }
            if ctx.patched("merge-pr-batch-delivery") {
                if let Some(done) = Self::batch_pr_delivery(ctx, &input, &branch, &changed, &onto).await? {
                    return Ok(done);
                }
            }
            let again = landing.as_ref().is_some_and(|l| l.tries > 0);
            Self::set(ctx, "landed", if again { "approved; the project branch moved and the candidate was brought up to date: landing it" } else { "approved; checking the fast-forward" });
            let repos = input
                .repos
                .iter()
                .filter_map(|r| {
                    let source = input.merge_sources.get(&r.id)?.clone();
                    let commit = changed.get(&r.id).or_else(|| input.merge_commits.get(&r.id))?.clone();
                    Some(MergeRepo { id: r.id.clone(), mode: r.mode.clone(), target: r.branch.clone(), source, commit, worktree: r.worktree.clone() })
                })
                .collect::<Vec<_>>();
            match ctx.execute_activity(Acts::merge, MergeIn { task: input.task.clone(), repos, run_dir: input.run_dir.clone() }, land_options()).await {
                Ok(out) if out.outcome == "merged" => {
                    return Ok(Self::close(ctx, &input, "completed", None, out.moved, None).await);
                }
                Ok(out) => {
                    let said = out.reason.unwrap_or_else(|| "the merge was refused".into());
                    landing = merge_landing_kept(landing.as_ref(), &said);
                    reason = Some(said.clone());
                    refused = lands_brought.then_some(said);
                }
                Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "merge".into(), reason: format!("merge was cancelled: {e}") }),
                Err(e) => {
                    landing = None;
                    refused = None;
                    reason = Some(format!("merge refused or failed: {}", activity_message(&e)));
                }
            }
        }
    }

    fn batch_pr_options() -> ActivityOptions {
        ActivityOptions::with_start_to_close_timeout(Duration::from_secs(900))
            .retry_policy(RetryPolicy::builder().maximum_attempts(1).build())
            .build()
    }

    async fn wait_batch_pr_signal(ctx: &mut WorkflowContext<Self>, secs: u64) -> Result<Option<Decision>, Cancelled> {
        let timer = Box::pin(ctx.timer(Duration::from_secs(secs)));
        let cond = Box::pin(ctx.wait_condition(|s: &Merge| s.decision.is_some()));
        let outcome = futures::future::select(timer, cond).await;
        let which: u8 = match outcome {
            futures::future::Either::Left((TimerResult::Fired, _)) => 0,
            futures::future::Either::Left(_) => 1,
            futures::future::Either::Right((Ok(()), _)) => 2,
            futures::future::Either::Right((Err(_), _)) => 1,
        };
        if which == 1 {
            return Err(Cancelled { during: "pr_track".into(), reason: "cancelled while waiting on GitHub batch PR delivery".into() });
        }
        if which == 0 {
            return Ok(None);
        }
        Ok(ctx.state_mut(|s| s.decision.take()))
    }

    async fn batch_pr_delivery(ctx: &mut WorkflowContext<Self>, input: &TaskInput, _branch: &str, changed: &BTreeMap<String, String>, onto: &BTreeMap<String, String>) -> Result<Option<RunResult>, Cancelled> {
        let publish_in = crate::pr_batch::MergeBatchPublishIn {
            task: input.task.clone(),
            commits: changed.clone(),
            base_branches: input.base_branches.clone(),
        };
        loop {
            match ctx.execute_activity(Acts::pr_batch_publish, publish_in.clone(), Self::batch_pr_options()).await {
                Ok(out) if !out.enabled => return Ok(None),
                Ok(out) if out.status == "ok" && !out.prs.is_empty() => break,
                Ok(out) => {
                    let d = Self::wait_for_person(ctx, input, changed, None, onto, Some(out.detail), WaitKind::Rework).await?;
                    if d.decision == "reject" {
                        return Ok(Some(Self::close(ctx, input, "canceled", Some(d.reason.unwrap_or_else(|| "person rejected batch PR delivery".into())), Vec::new(), None).await));
                    }
                }
                Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "pr_batch_publish".into(), reason: format!("batch PR publish was cancelled: {e}") }),
                Err(e) => {
                    let reason = format!("GitHub 批次 PR 发布失败（绝不退回本地合并 main）: {}", activity_message(&e));
                    let d = Self::wait_for_person(ctx, input, changed, None, onto, Some(reason), WaitKind::Rework).await?;
                    if d.decision == "reject" {
                        return Ok(Some(Self::close(ctx, input, "canceled", Some(d.reason.unwrap_or_else(|| "person rejected batch PR delivery".into())), Vec::new(), None).await));
                    }
                }
            }
        }
        ctx.execute_activity(Acts::slot_release, SlotReleaseIn { task: input.task.clone() }, quick_options()).await.ok();
        Ok(Some(Self::track_batch_prs(ctx, input).await?))
    }

    async fn run_batch_agent_round(ctx: &mut WorkflowContext<Self>, input: &TaskInput, prompt: String, round_no: i64, repos_override: Option<Vec<RepoTarget>>) -> Result<(), Cancelled> {
        let batch_repos = if let Some(r) = repos_override {
            r
        } else {
            let prepared = ctx.execute_activity(Acts::pr_batch_worktrees, crate::pr_batch::BatchWorktreesIn { task: input.task.clone(), repos: input.repos.clone() }, Self::batch_pr_options()).await;
            match prepared {
                Ok(map) => input.repos.iter().filter_map(|r| {
                    let mut next = r.clone();
                    next.worktree = map.get(&r.id)?.clone();
                    Some(next)
                }).collect::<Vec<_>>(),
                Err(e) => {
                    eprintln!("[merge] task {}: cannot prepare batch PR worktrees: {}", input.task, activity_message(&e));
                    Vec::new()
                }
            }
        };
        let Some(repo) = batch_repos.first().cloned() else {
            Self::set(ctx, "awaiting_ruling", "无法准备批次分支工作树；等待下一次轮询重试，绝不退回候选或 main 工作树");
            let _ = Self::wait_batch_pr_signal(ctx, crate::pr_tracking::PR_POLL_INTERVAL_S).await?;
            return Ok(());
        };
        if ctx.patched(PATCH_MERGE_ROUND_SLOTS) {
            await_slot_on(&mut MergeSlotLatch { ctx }, &input.task, round_no).await?;
        }
        Self::set(ctx, "rework", &format!("GitHub 批次 PR 返工轮 {round_no}（推送到批次 PR 分支，不碰 bot 分支与 main）"));
        Self::begin_round(ctx);
        let agent_result = ctx.execute_activity(Acts::run_agent, AgentIn { github_auth: None,
            task: input.task.clone(),
            project: input.project.clone(),
            repo,
            repos: batch_repos,
            declared_repos: input.base_branches.keys().cloned().collect(),
            spec: prompt,
            run_dir: input.run_dir.clone(),
            role: input.role.clone(),
            model: Some(input.model.clone()),
            fallback: input.fallback.clone(),
            declared_model: input.model.clone(),
            thinking: input.thinking.clone(),
            role_prompt: input.role_prompt.clone(),
            permission: input.permission.clone(),
            verifications: input.verifications.clone(),
            verification_tools: input.verification_tools.clone(),
            checks_summary: None,
            round: round_no,
            rework: true,
            resume: false,
            rebase_resolution: false,
            agent_timeout: input.agent_timeout,
            agent_stall_s: input.agent_stall_s,
            agent_token_budget: input.agent_token_budget,
            agent_turn_budget: input.agent_turn_budget,
            build_cache: None,
        }, agent_options_for(input.agent_timeout)).await;
        Self::end_round(ctx);
        ctx.execute_activity(Acts::slot_release, SlotReleaseIn { task: input.task.clone() }, quick_options()).await.ok();
        match agent_result {
            Ok(_) => {}
            Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "run_agent".into(), reason: format!("batch PR rework agent was cancelled: {e}") }),
            Err(e) => eprintln!("[merge] task {}: batch PR agent round failed: {}", input.task, activity_message(&e)),
        }
        Ok(())
    }

    async fn track_batch_prs(ctx: &mut WorkflowContext<Self>, input: &TaskInput) -> Result<RunResult, Cancelled> {
        let mut round_no: i64 = 1;
        'track: loop {
            let step = ctx.execute_activity(Acts::pr_track_step, crate::pr_events::PrTrackStepIn { task: input.task.clone(), round: round_no, owner_kind: crate::pr_batch::OWNER_MERGE.to_owned() }, Self::batch_pr_options()).await;
            let step = match step {
                Ok(s) => s,
                Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "pr_poll".into(), reason: format!("batch PR poll was cancelled: {e}") }),
                Err(e) => {
                    Self::set(ctx, "awaiting_ruling", "GitHub 批次 PR 轮询失败；等待重试");
                    ctx.state_mut(|s| s.wait_kind = Some(WaitKind::Round));
                    eprintln!("[merge] task {}: batch PR poll failed: {}", input.task, activity_message(&e));
                    if let Some(d) = Self::wait_batch_pr_signal(ctx, crate::pr_tracking::PR_POLL_INTERVAL_S).await? {
                        if d.decision == "reject" {
                            return Ok(Self::close(ctx, input, "canceled", Some(d.reason.unwrap_or_else(|| "person rejected during batch PR tracking".into())), Vec::new(), None).await);
                        }
                    }
                    continue 'track;
                }
            };
            Self::set(ctx, "awaiting_ruling", &step.detail);
            ctx.state_mut(|s| s.wait_kind = Some(WaitKind::Round));
            let pending_decision = ctx.state_mut(|s| s.decision.take());
            if step.all_merged {
                let clean = ctx.execute_activity(Acts::pr_cleanup_remote, crate::pr_batch::RemoteCleanupIn { task: input.task.clone(), owner_kind: crate::pr_batch::OWNER_MERGE.to_owned() }, Self::batch_pr_options()).await;
                if let Ok(out) = clean {
                    for w in out.warnings {
                        eprintln!("[merge] task {}: {w}", input.task);
                    }
                }
                let repos: Vec<String> = input.repos.iter().map(|r| r.id.clone()).collect();
                let align = ctx.execute_activity(Acts::bot_branch_align, crate::pr_batch::BotAlignIn { task: input.task.clone(), branch: Self::branch_of(input), repos }, Self::batch_pr_options()).await;
                if let Ok(out) = align {
                    for w in out.warnings {
                        eprintln!("[merge] task {}: {w}", input.task);
                    }
                }
                return Ok(Self::close(ctx, input, "completed", Some("all GitHub batch pull requests merged (GitHub 批次 PR 交付)".into()), step.landed_pairs.clone(), None).await);
            }
            if step.paused_closed {
                let d = match pending_decision {
                    Some(d) => Some(d),
                    None => Self::wait_batch_pr_signal(ctx, crate::pr_tracking::PR_POLL_INTERVAL_S).await?,
                };
                if let Some(d) = d {
                    if d.decision == "reject" {
                        return Ok(Self::close(ctx, input, "canceled", Some(d.reason.unwrap_or_else(|| "person closed tracking of unmerged batch PRs".into())), Vec::new(), None).await);
                    }
                    let resume = ctx.execute_activity(Acts::pr_resume, crate::pr_events::PrResumeIn { task: input.task.clone(), round: round_no, instruction: d.reason.clone(), owner_kind: crate::pr_batch::OWNER_MERGE.to_owned() }, Self::batch_pr_options()).await;
                    let prompt = match resume {
                        Ok(out) if !out.prompt.trim().is_empty() => format!("{}\n\n人工说明：{}", out.prompt, d.reason.unwrap_or_default()),
                        _ => format!("人工 continue 处理部分关闭或剩余批次 PR：{}\n{}", d.reason.unwrap_or_default(), step.detail),
                    };
                    Self::run_batch_agent_round(ctx, input, prompt, round_no, None).await?;
                    Self::run_batch_after_round(ctx, input, round_no).await?;
                    round_no += 1;
                }
                continue 'track;
            }
            if step.action == "rework" {
                if let Some(d) = pending_decision.as_ref().filter(|d| d.decision == "reject") {
                    return Ok(Self::close(ctx, input, "canceled", Some(d.reason.clone().unwrap_or_else(|| "person rejected during batch PR rework".into())), Vec::new(), None).await);
                }
                let prompt = match pending_decision.and_then(|d| d.reason) {
                    Some(note) if !note.trim().is_empty() => format!("{note}\n\n{}", step.prompt),
                    _ => step.prompt.clone(),
                };
                Self::run_batch_agent_round(ctx, input, prompt, round_no, None).await?;
                Self::run_batch_after_round(ctx, input, round_no).await?;
                round_no += 1;
                continue 'track;
            }
            let waited = match pending_decision {
                Some(d) => Some(d),
                None => Self::wait_batch_pr_signal(ctx, crate::pr_tracking::PR_POLL_INTERVAL_S).await?,
            };
            if let Some(d) = waited {
                if d.decision == "reject" {
                    return Ok(Self::close(ctx, input, "canceled", Some(d.reason.unwrap_or_else(|| "person rejected while tracking batch PRs".into())), Vec::new(), None).await);
                }
                if d.decision == "continue" {
                    let resume = ctx.execute_activity(Acts::pr_resume, crate::pr_events::PrResumeIn { task: input.task.clone(), round: round_no, instruction: d.reason.clone(), owner_kind: crate::pr_batch::OWNER_MERGE.to_owned() }, Self::batch_pr_options()).await;
                    let extra = match resume {
                        Ok(out) => out.prompt,
                        Err(_) => String::new(),
                    };
                    let prompt = if extra.trim().is_empty() { format!("{}", d.reason.unwrap_or_else(|| "继续处理批次 PR 的评审、CI 或冲突反馈".into())) } else { extra };
                    Self::run_batch_agent_round(ctx, input, prompt, round_no, None).await?;
                    Self::run_batch_after_round(ctx, input, round_no).await?;
                    round_no += 1;
                }
            }
        }
    }

    async fn run_batch_after_round(ctx: &mut WorkflowContext<Self>, input: &TaskInput, round_no: i64) -> Result<(), Cancelled> {
        let mut sync = match ctx.execute_activity(Acts::pr_after_round, crate::pr_events::PrAfterRoundIn { task: input.task.clone(), owner_kind: crate::pr_batch::OWNER_MERGE.to_owned() }, Self::batch_pr_options()).await {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[merge] task {}: syncing batch PR branches after round failed: {}", input.task, activity_message(&e));
                return Ok(());
            }
        };
        if !sync.non_fast_forward.is_empty() && !sync.nff_prompt.is_empty() {
            Self::run_batch_agent_round(ctx, input, sync.nff_prompt.clone(), round_no, None).await?;
            sync = match ctx.execute_activity(Acts::pr_after_round, crate::pr_events::PrAfterRoundIn { task: input.task.clone(), owner_kind: crate::pr_batch::OWNER_MERGE.to_owned() }, Self::batch_pr_options()).await {
                Ok(s) => s,
                Err(_) => return Ok(()),
            };
        }
        if !sync.non_fast_forward.is_empty() {
            eprintln!("[merge] task {}: batch PR branch still non-fast-forward after alignment round; never force pushing", input.task);
        }
        Ok(())
    }

    async fn bring_up_to_date(
        ctx: &mut WorkflowContext<Self>,
        input: &TaskInput,
        changed: &mut BTreeMap<String, String>,
        onto: &mut BTreeMap<String, String>,
    ) -> Result<BroughtUp, Cancelled> {
        let branch = Self::branch_of(input);
        let bot = Self::bot_of(input);
        let mut attempt: i64 = 0;
        loop {
            attempt += 1;
            let mut outcomes: Vec<RebaseOut> = Vec::new();
            let mut failed: Option<String> = None;
            for r in input.repos.clone() {
                Self::set(ctx, "verifying", &format!("bringing {branch} up to date ({})", r.id));
                let commit = changed.get(&r.id).cloned().unwrap_or_else(|| r.base_commit.clone());
                match ctx
                    .execute_activity(
                        Acts::rebase,
                        RebaseIn { task: input.task.clone(), repo: r.clone(), commit, base_branch: input.base_branches.get(&r.id).cloned(), round: attempt },
                        quick_options(),
                    )
                    .await
                {
                    Ok(out) => {
                        merge_candidate_note(&out, changed, onto);
                        outcomes.push(out);
                    }
                    Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "rebase".into(), reason: format!("rebase was cancelled: {e}") }),
                    Err(e) => {
                        failed = Some(format!("cannot bring {branch} up to date (repository {}): {}", r.id, activity_message(&e)));
                        break;
                    }
                }
            }
            let next = match failed {
                Some(reason) => MergeSync::Stopped { reason: merge_stopped_reason(&[reason]) },
                None => merge_sync_next(&outcomes),
            };
            match next {
                MergeSync::GoOn => {
                    ctx.state_mut(|s| {
                        s.last_round = None;
                        s.last_words = None;
                    });
                    return Ok(BroughtUp::UpToDate(MergeBrought { outcomes, first_pass: attempt == 1 }));
                }
                MergeSync::Stopped { reason } => {
                    let d = Self::wait_for_person(ctx, input, changed, None, onto, Some(reason), WaitKind::Rebase).await?;
                    if d.decision == "reject" {
                        return Ok(BroughtUp::Closed(Self::close(ctx, input, "canceled", Some(Self::rejected(&d)), Vec::new(), None).await));
                    }
                    continue;
                }
                MergeSync::Conflict { reasons, files, tips } => {
                    let said = reasons.join("; ");
                    let budget = Self::rebase_conflict(ctx, input, attempt, &rebase_conflict_reason(&reasons)).await?;
                    let (last_round, last_words) = ctx.state(|s| (s.last_round, s.last_words.clone()));
                    let round = match merge_conflict_step(&said, budget.used, budget.limit, last_round, last_words.as_deref(), &reasons, &tips, &files, &bot) {
                        MergeConflictStep::Round { round } => round,
                        MergeConflictStep::Wait { reason } => match Self::wait_for_resolution(ctx, input, reason).await? {
                            ResolutionEnd::Closed(done) => return Ok(BroughtUp::Closed(done)),
                            ResolutionEnd::Resolved => {
                                ctx.state_mut(|s| s.last_round = Some(true));
                                continue;
                            }
                            ResolutionEnd::Taken => budget.used + 1,
                        },
                    };
                    if let Some(done) = Self::resolve_conflict(ctx, input, &outcomes, round, merge_resolution_spec(&input.task, &branch, &tips, &files)).await? {
                        return Ok(BroughtUp::Closed(done));
                    }
                    continue;
                }
            }
        }
    }

    async fn rebase_conflict(ctx: &mut WorkflowContext<Self>, input: &TaskInput, round: i64, reason: &str) -> Result<RebaseConflictOut, Cancelled> {
        let out = ctx
            .execute_activity(
                Acts::rebase_conflict,
                InterruptedIn { task: input.task.clone(), kind: "rebase".to_owned(), round, reason: reason.to_owned(), cause: CAUSE_REBASE.to_owned() },
                quick_options(),
            )
            .await;
        match out {
            Ok(o) => Ok(o),
            Err(ActivityExecutionError::Cancelled(e)) => Err(Cancelled { during: "rebase".into(), reason: format!("recording the rebase conflict was cancelled: {e}") }),
            Err(e) => {
                eprintln!("[merge] task {}: cannot record the rebase conflict: {}; the ticket asks a person", input.task, activity_message(&e));
                Ok(RebaseConflictOut { used: INTERRUPT_LIMIT, limit: INTERRUPT_LIMIT, activity_id: None })
            }
        }
    }

    async fn resolve_conflict(ctx: &mut WorkflowContext<Self>, input: &TaskInput, outcomes: &[RebaseOut], round: i64, spec: String) -> Result<Option<RunResult>, Cancelled> {
        let conflicted = outcomes.iter().find(|o| o.outcome == "conflict");
        let repo = input
            .repos
            .iter()
            .find(|r| conflicted.is_some_and(|o| o.repo == r.id))
            .or_else(|| input.repos.first())
            .cloned()
            .expect("a merge ticket names at least one repository");
        Self::set(ctx, "rework", &format!("resolving the rebase conflict (round {round})"));
        ctx.state_mut(|s| s.cause = Some(CAUSE_REBASE.to_owned()));
        if ctx.patched(PATCH_MERGE_ROUND_SLOTS) {
            await_slot_on(&mut MergeSlotLatch { ctx }, &input.task, round).await?;
        }
        Self::begin_round(ctx);
        let agent = ctx
            .execute_activity(
                Acts::run_agent,
                AgentIn { github_auth: None,
                    task: input.task.clone(),
                    project: input.project.clone(),
                    repo: repo.clone(),
                    repos: input.repos.clone(),
                    declared_repos: input.base_branches.keys().cloned().collect(),
                    spec,
                    run_dir: input.run_dir.clone(),
                    role: input.role.clone(),
                    model: Some(input.model.clone()),
                    fallback: input.fallback.clone(),
                    declared_model: input.model.clone(),
                    thinking: input.thinking.clone(),
                    role_prompt: input.role_prompt.clone(),
                    permission: input.permission.clone(),
                    verifications: input.verifications.clone(),
                    verification_tools: input.verification_tools.clone(),
                    checks_summary: None,
                    round,
                    rework: true,
                    resume: true,
                    rebase_resolution: true,
                    agent_timeout: input.agent_timeout,
                    agent_stall_s: input.agent_stall_s,
                    agent_token_budget: input.agent_token_budget,
                    agent_turn_budget: input.agent_turn_budget,
                    build_cache: None,
                },
                agent_options_for(input.agent_timeout),
            )
            .await;
        Self::end_round(ctx);
        if let Err(ActivityExecutionError::Cancelled(e)) = &agent {
            return Err(Cancelled { during: "run_agent".into(), reason: format!("the resolution round was cancelled: {e}") });
        }
        let (done, words) = match &agent {
            Ok(a) if a.status == "done" => (true, format!("round {round} ended done{}", report_tail(&a.report))),
            Ok(a) => (false, format!("round {round} did not finish ({}){}", a.status, report_tail(&a.report))),
            Err(e) => (false, format!("round {round} could not run: {}", activity_message(e))),
        };
        ctx.state_mut(|s| {
            s.last_round = Some(done);
            s.last_words = Some(words);
        });
        Ok(None)
    }

    async fn wait_for_resolution(ctx: &mut WorkflowContext<Self>, input: &TaskInput, reason: String) -> Result<ResolutionEnd, Cancelled> {
        let bot = Self::bot_of(input);
        let required = ctx
            .execute_activity(
                Acts::approval_required,
                ApprovalRequiredIn { task: input.task.clone(), repos: input.repos.clone(), verifications: Vec::new(), reason: Some(reason.clone()), rebased_onto: None },
                quick_options(),
            )
            .await;
        let approval_activity = match required {
            Ok(r) => r.activity_id,
            Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "approval".into(), reason: format!("cancelled while recording the rebase wait: {e}") }),
            Err(e) => return Err(Cancelled { during: "approval".into(), reason: format!("cannot open the rebase wait: {}", activity_message(&e)) }),
        };
        ctx.state_mut(|s| {
            s.approval_activity = approval_activity;
            s.decision = None;
            s.resolved = None;
        });
        Self::set(ctx, "awaiting_ruling", &reason);
        ctx.state_mut(|s| {
            s.wait_kind = Some(WaitKind::Rebase);
            s.cause = Some(CAUSE_REBASE.to_owned());
        });
        let latch = MergeLatch { ctx };
        latch
            .ctx
            .wait_condition(|s| s.decision.is_some() || s.resolved.is_some())
            .await
            .map_err(|e| Cancelled { during: "rebase".into(), reason: format!("cancelled while the ticket waited for the rebase to be finished: {e}") })?;
        let (decision, resolved) = latch.ctx.state(|s| (s.decision.clone(), s.resolved.clone()));
        if let Some(d) = decision.clone().filter(|d| d.decision == "reject") {
            Self::record_decision(latch.ctx, input, approval_activity, d.clone()).await;
            return Ok(ResolutionEnd::Closed(Self::close(latch.ctx, input, "canceled", Some(Self::rejected(&d)), Vec::new(), None).await));
        }
        if let Some(r) = resolved {
            let d = Decision {
                decision: "resolve_rebase".into(),
                reason: Some(if r.outcome == "rebased" { "the rebase ran to its end".to_owned() } else { format!("the rebase stopped again ({})", r.outcome) }),
                actor: Some(bot),
            };
            Self::record_decision(latch.ctx, input, approval_activity, d).await;
            latch.ctx.state_mut(|s| {
                s.resolved = None;
                s.decision = None;
            });
            let detail = if r.outcome == "rebased" { "the bot finished the rebase; bringing the branch up to date again" } else { "the rebase stopped again at a conflict; bringing the branch up to date again" };
            Self::set(latch.ctx, "rework", detail);
            return Ok(ResolutionEnd::Resolved);
        }
        let decision = decision.unwrap_or_default();
        Self::record_decision(latch.ctx, input, approval_activity, decision.clone()).await;
        latch.ctx.state_mut(|s| s.decision = None);
        Self::set(latch.ctx, "rework", "one more resolution round");
        Ok(ResolutionEnd::Taken)
    }

    async fn record_decision(ctx: &mut WorkflowContext<Self>, input: &TaskInput, approval_activity: i64, d: Decision) {
        let _ = ctx.execute_activity(Acts::approval_decided, ApprovalDecidedIn { task: input.task.clone(), decision: d, activity_id: approval_activity }, quick_options()).await;
    }

    async fn fix_red_candidate(
        ctx: &mut WorkflowContext<Self>,
        input: &TaskInput,
        reds: &[String],
        briefs: &[String],
        fix_tasks: &mut Vec<String>,
        extra_fix: &mut i64,
        changed: &BTreeMap<String, String>,
        green: &BTreeMap<String, Value>,
        onto: &BTreeMap<String, String>,
        branch: &str,
        bot: &str,
    ) -> Result<RedEnd, Cancelled> {
        loop {
            if let MergeFixStep::Limit { reason } = merge_fix_step(fix_tasks.len(), input.rework_limit + *extra_fix, reds) {
                let d = Self::wait_for_person(ctx, input, changed, Some(green), onto, Some(reason), WaitKind::Rework).await?;
                if d.decision == "reject" {
                    return Ok(RedEnd::Closed(Self::close(ctx, input, "canceled", Some(Self::rejected(&d)), Vec::new(), None).await));
                }
                *extra_fix = 1;
                return Ok(RedEnd::Again(None));
            }
            *extra_fix = 0;
            match Self::fix_candidate(ctx, input, reds, briefs, fix_tasks, branch, bot).await? {
                FixEnd::Landed { task } => return Ok(RedEnd::Again(Some(format!("the fix task {task} landed on {branch}; the candidate is brought up to date and verified again")))),
                FixEnd::NoFix { reason, retry } => {
                    let d = Self::wait_for_person(ctx, input, changed, Some(green), onto, Some(reason), WaitKind::Rework).await?;
                    if d.decision == "reject" {
                        return Ok(RedEnd::Closed(Self::close(ctx, input, "canceled", Some(Self::rejected(&d)), Vec::new(), None).await));
                    }
                    if !retry {
                        *extra_fix = 1;
                        return Ok(RedEnd::Again(None));
                    }
                }
            }
        }
    }

    async fn fix_candidate(
        ctx: &mut WorkflowContext<Self>,
        input: &TaskInput,
        reds: &[String],
        briefs: &[String],
        fix_tasks: &mut Vec<String>,
        branch: &str,
        bot: &str,
    ) -> Result<FixEnd, Cancelled> {
        let fix = match ctx
            .execute_activity(
                Acts::merge_fix,
                MergeFixIn { ticket: input.task.clone(), fix_no: fix_tasks.len() as i64 + 1, project: input.project.clone(), owner: bot.to_owned(), branch: branch.to_owned(), reds: reds.to_vec(), red_briefs: briefs.to_vec() },
                quick_options(),
            )
            .await
        {
            Ok(f) => f,
            Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "fix".into(), reason: format!("opening the fix task was cancelled: {e}") }),
            Err(e) => {
                return Ok(FixEnd::NoFix { reason: format!("the fix task for the red candidate could not be opened: {}; continue tries again, reject closes the ticket", activity_message(&e)), retry: true });
            }
        };
        fix_tasks.push(fix.task.clone());
        ctx.state_mut(|s| s.fix_tasks = fix_tasks.clone());
        let options = || {
            ChildWorkflowOptions::builder()
                .workflow_id(fix.workflow_id.clone())
                .parent_close_policy(ParentClosePolicy::Abandon)
                .cancellation_token(WorkflowCancellationToken::new())
                .build()
        };
        while let Err(e) = ctx.start_child_workflow(Quickdev::default(), fix.input.clone(), options()).await {
            let d = Self::wait_for_person(
                ctx,
                input,
                &BTreeMap::new(),
                None,
                &BTreeMap::new(),
                Some(format!("the fix task {} was opened for {bot} but its run could not be started ({e}); continue tries again, reject closes the ticket", fix.task)),
                WaitKind::Round,
            )
            .await?;
            if d.decision == "reject" {
                return Ok(FixEnd::NoFix { reason: Self::rejected(&d), retry: false });
            }
        }
        loop {
            let read = ctx.execute_activity(Acts::merge_fix_state, MergeFixStateIn { fix: fix.task.clone() }, quick_options()).await;
            match read {
                Ok(s) if s.state == "landed" => return Ok(FixEnd::Landed { task: fix.task }),
                Ok(s) if s.state == "running" => {
                    Self::set(ctx, "rework", &format!("the fix task {} runs on {branch} for this ticket", fix.task));
                    match ctx.timer(Duration::from_secs(MERGE_FIX_POLL_S)).await {
                        TimerResult::Fired => {}
                        TimerResult::Cancelled => return Err(Cancelled { during: "fix".into(), reason: "cancelled while the ticket waited for its fix task".to_owned() }),
                    }
                }
                Ok(s) => return Ok(FixEnd::NoFix { reason: merge_fix_wait_reason(&fix.task, &s), retry: false }),
                Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "fix".into(), reason: format!("waiting for the fix task was cancelled: {e}") }),
                Err(e) => {
                    let d = Self::wait_for_person(
                        ctx,
                        input,
                        &BTreeMap::new(),
                        None,
                        &BTreeMap::new(),
                        Some(format!("the fix task {} could not be read: {}; continue tries again, reject closes the ticket", fix.task, activity_message(&e))),
                        WaitKind::Round,
                    )
                    .await?;
                    if d.decision == "reject" {
                        return Ok(FixEnd::NoFix { reason: Self::rejected(&d), retry: false });
                    }
                }
            }
        }
    }
}

enum RedEnd {
    Closed(RunResult),
    Again(Option<String>),
}

enum ResolutionEnd {
    Closed(RunResult),
    Resolved,
    Taken,
}

enum FixEnd {
    Landed { task: String },
    NoFix { reason: String, retry: bool },
}

struct MergeLatch<'a> {
    ctx: &'a mut WorkflowContext<Merge>,
}

impl DecisionLatch for MergeLatch<'_> {
    async fn wait_latched(&mut self, what: &str) -> Result<(), Cancelled> {
        self.ctx.wait_condition(|s| s.decision.is_some()).await.map_err(|e| Cancelled { during: "approval".into(), reason: format!("cancelled while {what}: {e}") })
    }
    fn latched(&self) -> Option<Decision> { self.ctx.state(|s| s.decision.clone()) }
    fn unlatch(&mut self) { self.ctx.state_mut(|s| s.decision = None); }
}

#[cfg(test)]
#[path = "merge_up_to_date_tests.rs"]
mod up_to_date_tests;

#[cfg(test)]
#[path = "merge_resolution_tests.rs"]
mod resolution_tests;
