use super::*;

use std::collections::{BTreeSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::task::Poll;

use crate::activities::measured::MeasuredIn;
use crate::review::ReviewTracker;

type ReviewFuture = Pin<Box<dyn Future<Output = Result<ReviewOut, ActivityExecutionError>>>>;
type ItemFuture = Pin<Box<dyn Future<Output = Result<VerifyOut, ActivityExecutionError>>>>;
type ReworkFuture = Pin<Box<dyn Future<Output = Result<ReworkTurn, Cancelled>>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FirstRed {
    Receipt,
    Finding,
}

pub(crate) enum Answer {
    Review(Result<ReviewOut, ActivityExecutionError>),
    Item(VerificationRun, Result<VerifyOut, ActivityExecutionError>),
    Rework(Result<ReworkTurn, Cancelled>),
}

pub(crate) struct ReworkTurn {
    pub(crate) end: ReworkEnd,
    pub(crate) round: i64,
    pub(crate) token_ids: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct RoundRules {
    pub(crate) continue_round: bool,
    pub(crate) infra_retry: bool,
    pub(crate) round_queue: bool,
    pub(crate) item_again: bool,
    pub(crate) unmeasured: bool,
    pub(crate) review_continuity: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Start {
    Measure,
    Rework(String),
}

pub(crate) struct Measure<'a> {
    pub(crate) input: &'a TaskInput,
    pub(crate) input_at: &'a TaskInput,
    pub(crate) changed: &'a BTreeMap<String, String>,
    pub(crate) runs: Vec<VerificationRun>,
    pub(crate) spec: String,
    pub(crate) reviewer: &'a ReviewerRole,
    pub(crate) review_active: bool,
    pub(crate) rework: bool,
    pub(crate) rules: RoundRules,
    pub(crate) start: Start,
    pub(crate) conflict_review: Option<ConflictResolutionReview>,
}

#[derive(Debug, Default)]
pub(crate) struct Measuring {
    pub(crate) reds: Vec<String>,
    pub(crate) red_briefs: Vec<String>,
    pub(crate) green: BTreeMap<String, Value>,
    pub(crate) review: Option<ReviewOut>,
    pub(crate) rework: Option<Option<AgentOut>>,
    pub(crate) stopped: Option<ReviewOut>,
    pub(crate) first_red: Option<FirstRed>,
}

#[derive(Debug)]
pub(crate) enum Measured {
    Green,
    Red,
    Reworked { out: Option<AgentOut> },
    Limit { reason: String },
    Unmeasured { reason: String },
    Closed(RunResult),
}

pub(crate) enum Stopped {
    Again,
    Closed(RunResult),
}

#[allow(async_fn_in_trait)]
pub(crate) trait MeasuringHost: RoundHost {
    async fn review_started(&mut self, input: ReviewIn) -> Result<(), Cancelled>;
    async fn item_started(&mut self, run: VerificationRun, input: VerifyIn) -> Result<(), Cancelled>;
    async fn rework_started(&mut self, brief: String, round: i64, known_tokens: Vec<String>) -> Result<(), Cancelled>;
    async fn answer(&mut self) -> Result<Option<Answer>, Cancelled>;
}

pub(crate) fn review_input(plan: &Measure<'_>, round: i64, prior_findings: &[crate::types::ReviewFinding]) -> ReviewIn {
    let input = plan.input_at;
    let continuation = (plan.rules.review_continuity && round > 1).then(|| crate::types::ReviewContinuation {
        prior_round: round - 1,
        prior_findings: prior_findings.iter().filter(|f| f.blocking).cloned().collect(),
    });
    ReviewIn {
        task: input.task.clone(),
        project: input.project.clone(),
        round,
        timeout_s: input.review_timeout,
        stall_s: input.review_stall_s,
        token_budget: input.review_token_budget,
        turn_budget: input.review_turn_budget,
        repos: input.repos.clone(),
        worktrees: crate::review::changed_worktrees(input, plan.changed),
        spec: plan.spec.clone(),
        verifications: Vec::new(),
        layout: crate::review::repository_layout(input, plan.changed),
        role: plan.reviewer.id.clone(),
        role_prompt: plan.reviewer.prompt.clone(),
        model: plan.reviewer.model.clone(),
        fallback: plan.reviewer.fallback.clone(),
        thinking: plan.reviewer.thinking.clone(),
        permission: plan.reviewer.permission.clone(),
        run_dir: input.run_dir.clone(),
        continuation,
        retry_note: None,
        conflict_resolution: plan.conflict_review.clone(),
    }
}

fn record_receipt(m: &mut Measuring, run: &VerificationRun, receipt: &Value, elapsed_s: f64) {
    let verdict = receipt.get("verdict").and_then(Value::as_str).unwrap_or("red");
    let mut receipt = receipt.clone();
    if receipt.get("elapsed_s").is_none() {
        receipt["elapsed_s"] = json!(elapsed_s);
    }
    if verdict == "green" || verdict == crate::builtin::NOT_RUN {
        m.green.insert(run.key.clone(), receipt);
    } else {
        m.reds.push(verification_red_summary(&run.id, &receipt, run.timeout_s));
        m.red_briefs.push(verification_red_brief(&run.id, &run.repo.id, &receipt, run.timeout_s));
    }
}

fn no_receipt_as_red(m: &mut Measuring, run: &VerificationRun, why: &str) {
    m.reds.push(format!("{}: {why}", run.id));
    m.red_briefs.push(format!("{} (repository {}): verdict red — {why}", run.id, run.repo.id));
    m.first_red.get_or_insert(FirstRed::Receipt);
}

pub(crate) fn findings_of<'a>(m: &'a Measuring, tracker: &'a ReviewTracker) -> &'a [ReviewFinding] {
    if m.review.is_some() { tracker.latest.as_slice() } else { &[] }
}

pub(crate) fn rework_brief(spec: &str, briefs: &[String], findings: &[ReviewFinding]) -> String {
    let mut out = String::from(spec.trim_end());
    if !briefs.is_empty() {
        out.push_str("\n\nVerifications from the measuring in progress (every red item must be fixed):\n");
        for (i, b) in briefs.iter().enumerate() {
            out.push_str(&format!("\n{}. {b}\n", i + 1));
        }
    }
    if !findings.is_empty() {
        out.push_str("\n\nReview findings from the measuring in progress (all of them; the blocking ones must be fixed):\n");
        for (i, f) in findings.iter().enumerate() {
            out.push_str(&format!(
                "{}. [{}] {} — {}:{} — {}\n",
                i + 1,
                if f.blocking { "blocking" } else { "non-blocking" },
                f.title,
                if f.file.is_empty() { "?" } else { f.file.as_str() },
                f.line,
                f.detail,
            ));
            if !f.spec_quote.trim().is_empty() {
                out.push_str(&format!("   spec: {}\n", f.spec_quote.trim()));
            }
            if !f.reproduction.trim().is_empty() {
                out.push_str(&format!("   reproduction: {}\n", f.reproduction.trim()));
            }
        }
        out.push_str(
            "\nAnswer every finding in your final_report's finding_answers: one entry per finding with the finding's title, \
disposition \"fixed\" or \"not a problem\", and the reason.\n",
        );
    }
    out.push_str(
        "\nThis is a rework round: the control plane adds no check of its own after your commit. The measuring's other answer may \
arrive while you work; it is written on the task when it comes, and stands as written. Run the checks you judge relevant to your \
fix (the tests that touch what you changed, or part of a suite) and write on your receipt what you ran and what you did not. The \
tree that lands is measured once more before it lands, the whole suite and the review together. Do not widen the scope beyond the \
spec and these failures.\n",
    );
    out
}

pub(crate) fn next_developer_round(agent_round: &mut i64) -> i64 {
    *agent_round += 1;
    *agent_round
}

pub(crate) fn limit_reason(m: &Measuring, tracker: &ReviewTracker, limit: i64) -> String {
    let mut parts = Vec::new();
    if !m.reds.is_empty() {
        parts.push(crate::review::verification_limit_reason(tracker.rework_rounds, &m.reds));
    }
    if m.review.as_ref().is_some_and(|r| r.findings.iter().any(|f| f.blocking)) {
        let mut reason = crate::review::blocking_reason(limit);
        if !tracker.latest.is_empty() {
            reason.push_str("\nFindings:");
            for f in &tracker.latest {
                reason.push_str(&format!("\n- [{}] {} ({}{})", if f.blocking { "blocking" } else { "non-blocking" }, f.title, if f.file.is_empty() { "" } else { f.file.as_str() }, if f.file.is_empty() { String::new() } else { format!(":{}", f.line) }));
            }
        }
        parts.push(reason);
    }
    parts.join(" and ")
}

async fn review_stopped_again<H: MeasuringHost>(host: &mut H, plan: &Measure<'_>, out: ReviewOut, tokens: &mut Vec<String>) -> Result<Stopped, Cancelled> {
    let cause = stop_cause(&out.status, &out.report);
    let reason = crate::review::review_failure_reason(&out.status, &out.report);
    match review_stopped_with(host, plan.input, out.round, reason, cause.class, tokens, plan.rules.infra_retry, plan.rules.round_queue).await? {
        ReviewStop::Closed(done) => Ok(Stopped::Closed(done)),
        ReviewStop::Again(_) => Ok(Stopped::Again),
    }
}

pub(crate) async fn measure_with<H: MeasuringHost>(
    host: &mut H,
    plan: &Measure<'_>,
    m: &mut Measuring,
    tracker: &mut ReviewTracker,
    tokens: &mut Vec<String>,
    agent_round: &mut i64,
) -> Result<Measured, Cancelled> {
    let limit = plan.input.rework_limit;
    let mut items: VecDeque<VerificationRun> = plan.runs.iter().cloned().collect();
    let mut review_round = tracker.rounds + 1;
    let mut rework_running = false;
    let mut red_answered = false;
    let mut limit_reached = false;
    let mut again: BTreeSet<String> = BTreeSet::new();
    let mut runs: BTreeMap<String, usize> = BTreeMap::new();
    let mut unmeasured: Vec<(String, String)> = Vec::new();
    match &plan.start {
        Start::Measure => {
            if plan.review_active {
                host.review_started(review_input(plan, review_round, &tracker.latest)).await?;
            }
            if let Some(run) = items.pop_front() {
                host.item_started(run.clone(), verify_input(plan.input_at, &run, plan.changed)).await?;
            }
        }
        Start::Rework(brief) => {
            host.rework_started(brief.clone(), next_developer_round(agent_round), tokens.clone()).await?;
            rework_running = true;
        }
    }
    loop {
        let mut stopped_now = None;
        let mut next_item = None;
        match host.answer().await? {
            Some(Answer::Review(result)) => {
                let out = match result {
                    Ok(out) => out,
                    Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "review".into(), reason: format!("review was cancelled: {e}") }),
                    Err(e) => review_activity_failed(&e, review_round),
                };
                if !out.token_id.is_empty() {
                    tokens.push(out.token_id.clone());
                }
                tracker.rounds += 1;
                tracker.latest = out.findings.clone();
                tracker.latest_notes = out.notes.clone();
                if out.status != "done" {
                    stopped_now = Some(out);
                } else {
                    m.review = Some(out);
                    if tracker.blocking() > 0 {
                        m.first_red.get_or_insert(FirstRed::Finding);
                    }
                }
            }
            Some(Answer::Item(run, result)) => {
                let lost = matches!(&result, Err(e) if plan.rules.item_again && !again.contains(&run.key) && verify_runs_again(e));
                if lost {
                    again.insert(run.key.clone());
                    if let Err(e) = &result {
                        eprintln!("[quickdev] task {}: {} ended without a receipt ({}), an infrastructure interruption: the item is started again", plan.input.task, run.key, activity_message(e));
                    }
                }
                let verdict = ItemVerdict::of(&run, result)?;
                let mut once_more = false;
                match verdict {
                    ItemVerdict::Measured(v) => record_receipt(&mut *m, &run, &v.receipt, v.elapsed_s),
                    ItemVerdict::Unmeasured { why, .. } if lost || (plan.rules.unmeasured && runs.get(&run.key).copied().unwrap_or(0) < UNMEASURED_RUNS) => {
                        *runs.entry(run.key.clone()).or_insert(0) += 1;
                        once_more = true;
                        if !lost {
                            eprintln!("[quickdev] task {}: {} gave no verdict ({why}), an infrastructure interruption: the item is started again", plan.input.task, run.key);
                        }
                    }
                    ItemVerdict::Unmeasured { why, .. } if plan.rules.unmeasured => unmeasured.push((run.id.clone(), why)),
                    ItemVerdict::Unmeasured { why: _, receipt: Some(v) } => record_receipt(&mut *m, &run, &v.receipt, v.elapsed_s),
                    ItemVerdict::Unmeasured { why, receipt: None } => no_receipt_as_red(&mut *m, &run, &why),
                }
                if !m.reds.is_empty() {
                    m.first_red.get_or_insert(FirstRed::Receipt);
                }
                next_item = if lost || once_more { Some(run) } else { items.pop_front() };
            }
            Some(Answer::Rework(result)) => {
                rework_running = false;
                let turn = result?;
                *agent_round = turn.round;
                for token in turn.token_ids {
                    if !tokens.contains(&token) {
                        tokens.push(token);
                    }
                }
                match turn.end {
                    ReworkEnd::Closed(done) => return Ok(Measured::Closed(done)),
                    ReworkEnd::Ran(out) => m.rework = Some(out),
                }
            }
            None => {
                if let Some(out) = m.stopped.take().filter(|_| m.first_red.is_none() && m.rework.is_none() && !rework_running) {
                    match review_stopped_again(host, plan, out, tokens).await? {
                        Stopped::Closed(done) => return Ok(Measured::Closed(done)),
                        Stopped::Again => {
                            review_round = tracker.rounds + 1;
                            host.review_started(review_input(plan, review_round, &tracker.latest)).await?;
                            continue;
                        }
                    }
                }
                break;
            }
        }
        if let Some(out) = stopped_now.take() {
            if stop_cause(&out.status, &out.report).is_infrastructure() {
                match review_stopped_again(host, plan, out, tokens).await? {
                    Stopped::Closed(done) => return Ok(Measured::Closed(done)),
                    Stopped::Again => {
                        review_round = tracker.rounds + 1;
                        host.review_started(review_input(plan, review_round, &tracker.latest)).await?;
                        continue;
                    }
                }
            }
            m.stopped = Some(out);
        }
        if m.first_red.is_some() && !red_answered {
            red_answered = true;
            if plan.rework {
                if tracker.rework_rounds >= limit {
                    limit_reached = true;
                } else {
                    tracker.rework_rounds += 1;
                    host.rework_started(rework_brief(&plan.spec, &m.red_briefs, findings_of(m, tracker)), next_developer_round(agent_round), tokens.clone()).await?;
                    rework_running = true;
                }
            }
        }
        if let Some(next) = next_item.take() {
            host.item_started(next.clone(), verify_input(plan.input_at, &next, plan.changed)).await?;
        }
    }
    if limit_reached {
        return Ok(Measured::Limit { reason: limit_reason(m, tracker, limit) });
    }
    if let Some(out) = m.rework.take() {
        return Ok(Measured::Reworked { out });
    }
    if m.first_red.is_some() {
        return Ok(Measured::Red);
    }
    if !unmeasured.is_empty() {
        return Ok(Measured::Unmeasured { reason: unmeasured_reason(&unmeasured) });
    }
    Ok(Measured::Green)
}

pub(crate) struct BesideHost<'a> {
    rounds: QuickdevRoundHost<'a>,
    input: TaskInput,
    rework_repo: RepoTarget,
    rules: RoundRules,
    review_timeout: Option<u64>,
    review: Option<ReviewFuture>,
    item: Option<(VerificationRun, ItemFuture)>,
    rework: Option<ReworkFuture>,
}

impl<'a> BesideHost<'a> {
    fn new(ctx: &'a mut WorkflowContext<Quickdev>, input: &TaskInput, repo: &RepoTarget, changed: &BTreeMap<String, String>, rules: RoundRules) -> Self {
        Self {
            rounds: QuickdevRoundHost { ctx },
            input: input.clone(),
            rework_repo: round_repo(repo, changed),
            rules,
            review_timeout: input.review_timeout,
            review: None,
            item: None,
            rework: None,
        }
    }
}

impl RoundHost for BesideHost<'_> {
    async fn await_slot(&mut self, input: &TaskInput, round: i64, rework: bool) -> Result<(), Cancelled> {
        self.rounds.await_slot(input, round, rework).await
    }

    async fn slot_queue(&mut self, input: &TaskInput) -> Result<Option<String>, Cancelled> {
        self.rounds.slot_queue(input).await
    }

    async fn slot_release(&mut self, input: &TaskInput) -> Result<(), Cancelled> {
        self.rounds.slot_release(input).await
    }

    async fn run_agent(&mut self, input: AgentIn) -> Result<AgentOut, ActivityExecutionError> {
        self.rounds.run_agent(input).await
    }

    async fn wait_ruling(&mut self, input: &TaskInput, reason: String, token_ids: Vec<String>, wait: Wait) -> Result<WaitEnd, Cancelled> {
        self.rounds.wait_ruling(input, reason, token_ids, wait).await
    }

    async fn interrupted(&mut self, input: &TaskInput, kind: &str, round: i64, why: &str, cause: RoundCause) -> Result<i64, Cancelled> {
        self.rounds.interrupted(input, kind, round, why, cause).await
    }

    async fn preserve_wip(&mut self, input: &TaskInput, why: &str) -> Result<(), Cancelled> {
        self.rounds.preserve_wip(input, why).await
    }

    async fn preserve_report(&mut self, input: &TaskInput, status: &str, summary: &str, report: &Value, agent_activity: Option<i64>) -> Result<(), Cancelled> {
        self.rounds.preserve_report(input, status, summary, report, agent_activity).await
    }

    async fn close_canceled(&mut self, input: &TaskInput, reason: String, token_ids: Vec<String>) -> Result<RunResult, Cancelled> {
        self.rounds.close_canceled(input, reason, token_ids).await
    }

    fn set_state(&mut self, state: &'static str, detail: &str) {
        self.rounds.set_state(state, detail);
    }

    fn set_resuming(&mut self, state: &'static str, detail: &str, resuming: Resuming) {
        self.rounds.set_resuming(state, detail, resuming);
    }
}

impl MeasuringHost for BesideHost<'_> {
    async fn review_started(&mut self, input: ReviewIn) -> Result<(), Cancelled> {
        let round = input.round;
        let base = self.rounds.ctx.clone();
        let options = review_options_for(self.review_timeout);
        self.review = Some(Box::pin(async move { base.execute_activity(Acts::review, input, options).await }));
        Quickdev::begin_round(self.rounds.ctx);
        Quickdev::set(self.rounds.ctx, "running", &format!("review round {round}, beside the suite"));
        Ok(())
    }

    async fn item_started(&mut self, run: VerificationRun, input: VerifyIn) -> Result<(), Cancelled> {
        let step = run.key.clone();
        let base = self.rounds.ctx.clone();
        let options = gate_options_for(run.timeout_s);
        self.item = Some((run, Box::pin(async move { base.execute_activity(Acts::verify, input, options).await })));
        if self.rework.is_none() {
            Quickdev::set(self.rounds.ctx, "verifying", &step);
        }
        Ok(())
    }

    async fn rework_started(&mut self, brief: String, round: i64, known_tokens: Vec<String>) -> Result<(), Cancelled> {
        let mut ctx = self.rounds.ctx.clone();
        let (input, repo, rules) = (self.input.clone(), self.rework_repo.clone(), self.rules);
        let future = async move {
            let mut round = round;
            let mut tokens: Vec<String> = known_tokens;
            let end = Quickdev::rework_agent(&mut ctx, &input, &repo, brief, &mut round, &mut tokens, rules.continue_round, rules.infra_retry, rules.round_queue, false).await?;
            Ok(ReworkTurn { end, round, token_ids: tokens })
        };
        self.rework = Some(Box::pin(future));
        Ok(())
    }

    async fn answer(&mut self) -> Result<Option<Answer>, Cancelled> {
        if self.review.is_none() && self.item.is_none() && self.rework.is_none() {
            return Ok(None);
        }
        let (review, item, rework) = (&mut self.review, &mut self.item, &mut self.rework);
        let answer = std::future::poll_fn(move |cx| {
            if let Some(future) = review.as_mut() {
                if let Poll::Ready(out) = future.as_mut().poll(cx) {
                    return Poll::Ready(Answer::Review(out));
                }
            }
            if let Some((run, future)) = item.as_mut() {
                if let Poll::Ready(out) = future.as_mut().poll(cx) {
                    return Poll::Ready(Answer::Item(run.clone(), out));
                }
            }
            if let Some(future) = rework.as_mut() {
                if let Poll::Ready(out) = future.as_mut().poll(cx) {
                    return Poll::Ready(Answer::Rework(out));
                }
            }
            Poll::Pending
        })
        .await;
        match &answer {
            Answer::Review(_) => {
                self.review = None;
                Quickdev::end_round(self.rounds.ctx);
            }
            Answer::Item(..) => self.item = None,
            Answer::Rework(_) => self.rework = None,
        }
        Ok(Some(answer))
    }
}

pub(crate) struct MeasuredState<'a> {
    pub(crate) changed: &'a mut BTreeMap<String, String>,
    pub(crate) trees: &'a mut BTreeMap<String, String>,
    pub(crate) tracker: &'a mut ReviewTracker,
    pub(crate) token_ids: &'a mut Vec<String>,
    pub(crate) agent_round: &'a mut i64,
}

pub(crate) enum BesideEnd {
    Green(Measuring),
    Red(Measuring),
    Again,
    Closed(RunResult),
}

impl Quickdev {
    pub(crate) async fn measured_input(ctx: &mut WorkflowContext<Self>, input: &TaskInput, changed: &BTreeMap<String, String>) -> Result<TaskInput, Cancelled> {
        let commits: BTreeMap<String, String> = input
            .repos
            .iter()
            .map(|r| (r.id.clone(), changed.get(&r.id).cloned().unwrap_or_else(|| r.base_commit.clone())))
            .collect();
        match ctx.execute_activity(Acts::measured, MeasuredIn { task: input.task.clone(), repos: input.repos.clone(), commits }, quick_options()).await {
            Ok(out) => Ok(TaskInput { repos: out.repos, ..input.clone() }),
            Err(ActivityExecutionError::Cancelled(e)) => Err(Cancelled { during: "measured".into(), reason: format!("making the measured tree was cancelled: {e}") }),
            Err(e) => Err(Cancelled { during: "measured".into(), reason: format!("cannot make the measured tree of the commit under test: {}", activity_message(&e)) }),
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn drive(
        ctx: &mut WorkflowContext<Self>,
        input: &TaskInput,
        at: &TaskInput,
        repo: &RepoTarget,
        st: &mut MeasuredState<'_>,
        runs: Vec<VerificationRun>,
        spec: &str,
        reviewer: Option<&ReviewerRole>,
        review_active: bool,
        rework: bool,
        rules: RoundRules,
        start: Start,
        m: &mut Measuring,
        conflict_review: Option<ConflictResolutionReview>,
    ) -> Result<Measured, Cancelled> {
        let plain = ReviewerRole::default();
        let plan = Measure {
            input,
            input_at: at,
            changed: &*st.changed,
            runs,
            spec: spec.to_owned(),
            reviewer: reviewer.unwrap_or(&plain),
            review_active,
            rework,
            rules,
            start,
            conflict_review,
        };
        let mut host = BesideHost::new(ctx, input, repo, st.changed, rules);
        measure_with(&mut host, &plan, m, st.tracker, st.token_ids, st.agent_round).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn measure_beside(
        ctx: &mut WorkflowContext<Self>,
        input: &mut TaskInput,
        task: &str,
        run_dir: &str,
        repo: &RepoTarget,
        reviewer: Option<&ReviewerRole>,
        spec: &str,
        rules: RoundRules,
        st: &mut MeasuredState<'_>,
        review_active: bool,
        rework: bool,
        conflict_review: Option<ConflictResolutionReview>,
    ) -> Result<BesideEnd, Cancelled> {
        let at = Self::measured_input(ctx, input, st.changed).await?;
        let mut m = Measuring::default();
        let fallback = at.repos.iter().find(|r| r.id == repo.id).cloned().unwrap_or_else(|| repo.clone());
        let runs = verification_runs(&at, st.changed, &fallback);
        let end = Self::drive(ctx, input, &at, repo, st, runs, spec, reviewer, review_active, rework, rules, Start::Measure, &mut m, conflict_review).await?;
        let end = match end {
            Measured::Limit { reason } => {
                ctx.state_mut(|s| s.reds = m.reds.clone());
                match Self::wait_again(ctx, input, &m.green, st.changed, run_dir, reason, None, Vec::new(), st.token_ids.clone(), Wait::from(WaitKind::Rework)).await? {
                    WaitEnd::Closed(done) => return Ok(BesideEnd::Closed(done)),
                    WaitEnd::Taken(_) => {
                        Self::set(ctx, "rework", "one more rework round");
                        let brief = rework_brief(spec, &m.red_briefs, findings_of(&m, st.tracker));
                        return match Self::rework_alone(ctx, input, task, run_dir, repo, brief, rules, st).await? {
                            Some(done) => Ok(BesideEnd::Closed(done)),
                            None => Ok(BesideEnd::Again),
                        };
                    }
                }
            }
            Measured::Unmeasured { reason } => {
                match Self::wait_again(ctx, input, &m.green, st.changed, run_dir, format!("{reason}. Continue runs the verifications again; reject closes the ticket"), None, Vec::new(), st.token_ids.clone(), Wait::from(WaitKind::Rework)).await? {
                    WaitEnd::Closed(done) => return Ok(BesideEnd::Closed(done)),
                    WaitEnd::Taken(_) => {
                        Self::set(ctx, "verifying", "measuring again");
                        return Ok(BesideEnd::Again);
                    }
                }
            }
            other => other,
        };
        match end {
            Measured::Green => {
                if m.green.is_empty() && input.verifications.iter().any(|(_, r, _)| st.changed.contains_key(r)) {
                    let reason = "no verification was green".to_owned();
                    return Self::close_canceled(ctx, input, run_dir, reason, Vec::new(), st.token_ids.clone()).await.map(BesideEnd::Closed);
                }
                ctx.state_mut(|s| s.reds.clear());
                Ok(BesideEnd::Green(m))
            }
            Measured::Red => {
                ctx.state_mut(|s| s.reds = m.reds.clone());
                Ok(BesideEnd::Red(m))
            }
            Measured::Reworked { out } => Self::after_rework(ctx, input, task, run_dir, st, out.as_ref()).await.map(|closed| closed.map_or(BesideEnd::Again, BesideEnd::Closed)),
            Measured::Closed(done) => Ok(BesideEnd::Closed(done)),
            Measured::Limit { .. } | Measured::Unmeasured { .. } => Ok(BesideEnd::Again),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn measured_together(
        ctx: &mut WorkflowContext<Self>,
        input: &mut TaskInput,
        task: &str,
        run_dir: &str,
        repo: &RepoTarget,
        reviewer: &ReviewerRole,
        review_active: bool,
        spec: &str,
        rules: RoundRules,
        st: &mut MeasuredState<'_>,
        conflict_review: Option<ConflictResolutionReview>,
    ) -> Result<BesideEnd, Cancelled> {
        Self::measure_beside(ctx, input, task, run_dir, repo, Some(reviewer), spec, rules, st, review_active, true, conflict_review).await
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn remeasured_after_rebase(
        ctx: &mut WorkflowContext<Self>,
        input: &mut TaskInput,
        task: &str,
        run_dir: &str,
        repo: &RepoTarget,
        spec: &str,
        rules: RoundRules,
        st: &mut MeasuredState<'_>,
    ) -> Result<BesideEnd, Cancelled> {
        Self::measure_beside(ctx, input, task, run_dir, repo, None, spec, rules, st, false, false, None).await
    }

    pub(crate) async fn after_rework(ctx: &mut WorkflowContext<Self>, input: &mut TaskInput, task: &str, run_dir: &str, st: &mut MeasuredState<'_>, last: Option<&AgentOut>) -> Result<Option<RunResult>, Cancelled> {
        match ctx.execute_activity(Acts::changed, ChangedIn { task: task.to_owned(), repos: input.repos.clone() }, quick_options()).await {
            Ok(c) => {
                input.repos = c.repos;
                *st.changed = c.changed;
                *st.trees = c.trees;
            }
            Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "land".into(), reason: format!("land was cancelled: {e}") }),
            Err(e) => {
                let reason = format!("cannot tell which worktrees changed after rework: {}", activity_message(&e));
                return Self::close_canceled(ctx, input, run_dir, reason, Vec::new(), st.token_ids.clone()).await.map(Some);
            }
        }
        if st.changed.is_empty() && round_needs_a_change(last) {
            let reason = "the rework changed nothing".to_owned();
            return Self::close_canceled(ctx, input, run_dir, reason, Vec::new(), st.token_ids.clone()).await.map(Some);
        }
        Ok(None)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn rework_alone(ctx: &mut WorkflowContext<Self>, input: &mut TaskInput, task: &str, run_dir: &str, repo: &RepoTarget, brief: String, rules: RoundRules, st: &mut MeasuredState<'_>) -> Result<Option<RunResult>, Cancelled> {
        let mut m = Measuring::default();
        match Self::drive(ctx, input, input, repo, st, Vec::new(), &brief, None, false, true, rules, Start::Rework(brief.clone()), &mut m, None).await? {
            Measured::Reworked { out } => Self::after_rework(ctx, input, task, run_dir, st, out.as_ref()).await,
            Measured::Closed(done) => Ok(Some(done)),
            _ => Ok(None),
        }
    }
}
