use super::*;

#[derive(Debug)]
pub(crate) enum RoundEnd {
    Agent { out: AgentOut, round: i64 },
    Closed(RunResult),
    Unreported { why: String },
}

pub(crate) type BudgetResume = RoundEnd;

pub(crate) enum ReworkEnd {
    Closed(RunResult),
    Ran(Option<AgentOut>),
}

pub(crate) enum StoppedRound {
    Reported(AgentOut),
    NoReport { why: String, cause: RoundCause },
}

pub(crate) fn report_tail(r: &Value) -> String {
    let s = r.get("summary").and_then(Value::as_str).unwrap_or("").trim();
    if s.is_empty() { String::new() } else { format!(": {s}") }
}

pub(crate) fn agent_summary(r: &Value) -> String {
    r.get("summary").and_then(Value::as_str).unwrap_or("").trim().to_owned()
}

pub(crate) fn round_needs_a_change(out: Option<&AgentOut>) -> bool {
    !matches!(out, Some(a) if a.status == "done" && a.report.get("no_change").and_then(Value::as_str) == Some("ready"))
}

pub(crate) fn close_reason_for_no_commit(agent: &AgentOut, agent_round: i64) -> Option<String> {
    if agent.commit.as_deref().filter(|c| !c.is_empty()).is_some() {
        return None;
    }
    if agent_round > 1 && !round_needs_a_change(Some(agent)) {
        return None;
    }
    let changed_nothing = agent_round == 1 && agent.status == "done" && agent.report.get("files_changed").and_then(Value::as_array).is_some_and(|a| a.is_empty());
    Some(if changed_nothing { "the agent changed nothing".to_owned() } else { "run_agent ended with status \"done\" but produced no commit".to_owned() })
}

pub(crate) fn agent_activity_failure(e: &ActivityExecutionError, rework: bool, round: i64) -> (String, RoundCause) {
    if let Some(step) = crate::types::heartbeat_lost_step(e) {
        return (crate::types::heartbeat_lost_reason(Some(step)), RoundCause::Infrastructure);
    }
    if activity_timed_out(e) {
        return agent_failure(true, &activity_message(e));
    }
    let message = activity_message(e);
    let (why, cause) = agent_failure(false, &message);
    if rework && cause != RoundCause::Infrastructure {
        return (format!("the rework agent failed (round {round}): {message}"), cause);
    }
    (why, cause)
}

pub(crate) fn older_agent_activity_failure(what: &str, e: &ActivityExecutionError) -> (String, RoundCause) {
    if activity_timed_out(e) {
        return (format!("{what} timed out (the worker died or lost its heartbeat while the agent ran); no automatic retry"), RoundCause::Infrastructure);
    }
    let message = activity_message(e);
    (format!("{what} failed: {message}"), round_cause(&message))
}

pub(crate) fn activity_timed_out(e: &ActivityExecutionError) -> bool {
    let es = format!("{e:?}");
    e.as_timeout().is_some() || es.contains("timed out") || es.contains("TimedOut")
}

pub(crate) fn agent_failure(timeout: bool, message: &str) -> (String, RoundCause) {
    if timeout {
        return ("run_agent timed out (the worker died or lost its heartbeat while the agent ran)".to_owned(), RoundCause::Infrastructure);
    }
    let why = format!("run_agent failed: {message}");
    let cause = round_cause(&why);
    (why, cause)
}

pub(crate) fn activity_failure_cause(e: &ActivityExecutionError) -> RoundCause {
    agent_failure(activity_timed_out(e), &activity_message(e)).1
}

pub(crate) fn continue_spec(spec: &str) -> String {
    format!("{}\n\ncontinue", spec.trim_end())
}

pub(crate) fn agent_report_reason(status: &str, report: &Value) -> String {
    let (reason, cause) = agent_report_end(status, report);
    cause.class.on_reason(&reason)
}

fn agent_report_end(status: &str, report: &Value) -> (String, StopCause) {
    let cause = stop_cause(status, report);
    if let Some(reason) = report.get("wait_reason").and_then(Value::as_str).map(str::trim).filter(|r| !r.is_empty()) {
        return (reason.to_owned(), cause);
    }
    let summary = agent_summary(report);
    let error = report.get("error").and_then(Value::as_str).unwrap_or("").trim();
    let mut reason = if !summary.is_empty() {
        format!("run_agent ended with status \"{status}\": {summary}")
    } else if !error.is_empty() {
        format!("run_agent ended with status \"{status}\": {error}")
    } else {
        format!("run_agent ended with status \"{status}\" without a report")
    };
    reason = cause.noted(status, &reason);
    let open: Vec<&str> = report.get("open_questions").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).filter(|q| !q.trim().is_empty()).collect()).unwrap_or_default();
    if !open.is_empty() {
        reason.push_str("\nOpen questions:");
        for q in open {
            reason.push_str(&format!("\n- {}", q.trim()));
        }
    }
    (reason, cause)
}

pub(crate) fn review_activity_failed(e: &ActivityExecutionError, round: i64) -> ReviewOut {
    let mut report = json!({"error": format!("review activity failed: {}", activity_message(e))});
    if activity_timed_out(e) {
        report["cause"] = json!(RoundCause::Infrastructure);
    }
    ReviewOut { status: "failed".into(), findings: Vec::new(), notes: Vec::new(), report, session: String::new(), token_id: String::new(), activity_id: 0, round }
}

const OLD_BUDGET_TAIL: &str = "approve to continue, reject to stop";
const CONTINUE_TAIL: &str = "continue to resume the round, reject to stop";

pub(crate) fn round_wait_reason(status: &str, report: &Value) -> String {
    agent_report_reason(status, report).replace(OLD_BUDGET_TAIL, CONTINUE_TAIL)
}

pub(crate) fn resuming_words(attempt: i64) -> String {
    format!("interrupted · resuming (attempt {attempt} of {INTERRUPT_LIMIT})")
}

fn times_word(n: i64) -> String {
    match n {
        1 => "once".to_owned(),
        2 => "twice".to_owned(),
        3 => "three times".to_owned(),
        n => format!("{n} times"),
    }
}

pub(crate) fn interrupted_wait_reason(why: &str, count: i64) -> String {
    RoundCause::Infrastructure.on_reason(&format!(
        "interrupted {}: {why}; continue to resume the round from its kept work, reject to stop",
        times_word(count)
    ))
}

pub(crate) fn interrupted_note(interrupted_round: i64, why: &str) -> String {
    format!(
        "\n\nThe round before this one (round {interrupted_round}) was interrupted before it finished — {why} — and nothing of its work was lost: the worktree holds every change it made, uncommitted. Continue the task from there: look at what the worktree already contains (`git status`, `git diff`) before changing anything, then finish the spec above. Run the project's gate again before reporting done."
    )
}

#[allow(async_fn_in_trait)]
pub(crate) trait RoundHost {
    async fn await_slot(&mut self, input: &TaskInput, round: i64, rework: bool) -> Result<(), Cancelled>;
    async fn slot_queue(&mut self, input: &TaskInput) -> Result<Option<String>, Cancelled>;
    async fn slot_release(&mut self, input: &TaskInput) -> Result<(), Cancelled>;
    async fn run_agent(&mut self, input: AgentIn) -> Result<AgentOut, ActivityExecutionError>;
    async fn wait_ruling(&mut self, input: &TaskInput, reason: String, token_ids: Vec<String>, wait: Wait) -> Result<WaitEnd, Cancelled>;
    async fn interrupted(&mut self, input: &TaskInput, kind: &str, round: i64, why: &str, cause: RoundCause) -> Result<i64, Cancelled>;
    async fn preserve_wip(&mut self, input: &TaskInput, why: &str) -> Result<(), Cancelled>;
    async fn preserve_report(&mut self, input: &TaskInput, status: &str, summary: &str, report: &Value, agent_activity: Option<i64>) -> Result<(), Cancelled>;
    async fn close_canceled(&mut self, input: &TaskInput, reason: String, token_ids: Vec<String>) -> Result<RunResult, Cancelled>;
    fn set_state(&mut self, state: &'static str, detail: &str);
    fn set_resuming(&mut self, state: &'static str, detail: &str, resuming: Resuming);
}

pub(crate) struct QuickdevRoundHost<'a> {
    pub(crate) ctx: &'a mut WorkflowContext<Quickdev>,
}

impl RoundHost for QuickdevRoundHost<'_> {
    async fn await_slot(&mut self, input: &TaskInput, round: i64, rework: bool) -> Result<(), Cancelled> {
        let enabled = self.ctx.patched(PATCH_ROUND_SLOTS);
        Quickdev::await_round_slot(self.ctx, &input.task, round, rework, enabled).await
    }

    async fn slot_queue(&mut self, input: &TaskInput) -> Result<Option<String>, Cancelled> {
        match self.ctx.execute_activity(Acts::slot_queue, SlotQueueIn { task: input.task.clone() }, quick_options()).await {
            Ok(q) => Ok(q),
            Err(ActivityExecutionError::Cancelled(e)) => Err(Cancelled { during: "run_agent".into(), reason: format!("reading the round queue was cancelled: {e}") }),
            Err(e) => Err(Cancelled { during: "run_agent".into(), reason: format!("cannot read the round queue: {}", activity_message(&e)) }),
        }
    }

    async fn slot_release(&mut self, input: &TaskInput) -> Result<(), Cancelled> {
        match self.ctx.execute_activity(Acts::slot_release, SlotReleaseIn { task: input.task.clone() }, quick_options()).await {
            Ok(()) => Ok(()),
            Err(ActivityExecutionError::Cancelled(e)) => Err(Cancelled { during: "run_agent".into(), reason: format!("giving up the round queue place was cancelled: {e}") }),
            Err(e) => Err(Cancelled { during: "run_agent".into(), reason: format!("cannot give up the round queue place: {}", activity_message(&e)) }),
        }
    }

    async fn run_agent(&mut self, input: AgentIn) -> Result<AgentOut, ActivityExecutionError> {
        let options = agent_options_for(input.agent_timeout);
        Quickdev::begin_round(self.ctx);
        let result = self.ctx.execute_activity(Acts::run_agent, input, options).await;
        Quickdev::end_round(self.ctx);
        result
    }

    async fn wait_ruling(&mut self, input: &TaskInput, reason: String, token_ids: Vec<String>, wait: Wait) -> Result<WaitEnd, Cancelled> {
        Quickdev::wait_agent_ruling(self.ctx, input, &input.run_dir, reason, token_ids, wait).await
    }

    async fn interrupted(&mut self, input: &TaskInput, kind: &str, round: i64, why: &str, cause: RoundCause) -> Result<i64, Cancelled> {
        Quickdev::round_interrupted(self.ctx, input, kind, round, why, cause).await
    }

    async fn preserve_wip(&mut self, input: &TaskInput, why: &str) -> Result<(), Cancelled> {
        Quickdev::preserve_wip(self.ctx, input, "failed", why, &Value::Null, None).await
    }

    async fn preserve_report(&mut self, input: &TaskInput, status: &str, summary: &str, report: &Value, agent_activity: Option<i64>) -> Result<(), Cancelled> {
        Quickdev::preserve_wip(self.ctx, input, status, summary, report, agent_activity).await
    }

    async fn close_canceled(&mut self, input: &TaskInput, reason: String, token_ids: Vec<String>) -> Result<RunResult, Cancelled> {
        Quickdev::close_canceled(self.ctx, input, &input.run_dir, reason, Vec::new(), token_ids).await
    }

    fn set_state(&mut self, state: &'static str, detail: &str) {
        Quickdev::set(self.ctx, state, detail);
    }

    fn set_resuming(&mut self, state: &'static str, detail: &str, resuming: Resuming) {
        Quickdev::set_resuming(self.ctx, state, detail, resuming);
    }
}

fn continued_agent_in(input: &TaskInput, repo: &RepoTarget, spec: &str, round: i64, rework: bool) -> AgentIn {
    resumed_agent_in(input, repo, continue_spec(spec), round, rework)
}

fn resumed_agent_in(input: &TaskInput, repo: &RepoTarget, spec: String, round: i64, rework: bool) -> AgentIn {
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
        rework,
        resume: true,
        rebase_resolution: false,
        agent_timeout: input.agent_timeout,
        agent_stall_s: input.agent_stall_s,
        agent_token_budget: input.agent_token_budget,
        agent_turn_budget: input.agent_turn_budget,
        build_cache: None,
    }
}

pub(crate) async fn continue_after_budget_with<H: RoundHost>(
    host: &mut H,
    input: &TaskInput,
    repo: &RepoTarget,
    mut out: AgentOut,
    spec: &str,
    mut round: i64,
    rework: bool,
    token_ids: &mut Vec<String>,
) -> Result<RoundEnd, Cancelled> {
    let wait = Wait::older(WaitKind::Approval);
    loop {
        if out.status != "budget" {
            return Ok(RoundEnd::Agent { out, round });
        }
        let (raw, cause) = agent_report_end(&out.status, &out.report);
        let why = if raw.is_empty() { RoundCause::Budget.on_reason("agent budget reached; it was still working; approve to continue, reject to stop") } else { cause.class.on_reason(&raw) };
        if let WaitEnd::Closed(done) = host.wait_ruling(input, why, token_ids.clone(), wait).await? {
            return Ok(RoundEnd::Closed(done));
        }
        round += 1;
        host.set_state("running", &format!("continuing after its budget (round {round})"));
        host.await_slot(input, round, rework).await?;
        out = match host.run_agent(continued_agent_in(input, repo, spec, round, rework)).await {
            Ok(a) => a,
            Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "run_agent".into(), reason: format!("the continued agent round was cancelled: {e}") }),
            Err(e) => {
                let why = format!("the continued agent round failed (round {round}): {}", activity_message(&e));
                let cause = activity_failure_cause(&e);
                return match continue_round_with(host, input, repo, StoppedRound::NoReport { why: why.clone(), cause }, spec, round, rework, token_ids, true, false, false).await? {
                    RoundEnd::Unreported { why } => {
                        let reason = format!("{why}; no agent report to continue from");
                        Ok(RoundEnd::Closed(host.close_canceled(input, reason, token_ids.clone()).await?))
                    }
                    other => Ok(other),
                };
            }
        };
        token_ids.push(out.token_id.clone());
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn continue_round_with<H: RoundHost>(
    host: &mut H,
    input: &TaskInput,
    repo: &RepoTarget,
    mut stopped: StoppedRound,
    spec: &str,
    mut round: i64,
    rework: bool,
    token_ids: &mut Vec<String>,
    older: bool,
    infra_retry: bool,
    round_queue: bool,
) -> Result<RoundEnd, Cancelled> {
    let wait = if older { Wait::older(WaitKind::Approval) } else { Wait::from(WaitKind::Round) };
    let mut base = spec.to_owned();
    let mut note = String::new();
    loop {
        if let StoppedRound::Reported(out) = &stopped {
            if out.status == "done" {
                a_done_round_gives_up_its_queue_place(host, input, &out.status, round_queue).await?;
                return Ok(RoundEnd::Agent { out: out.clone(), round });
            }
        }
        let (why, cause) = stopped_end(&stopped);
        let mut interrupted: Option<String> = None;
        let waiting = if infra_retry && cause.is_infrastructure() {
            let said = stopped_words(&stopped);
            let count = host.interrupted(input, "agent", round, &said, cause).await?;
            if count < INTERRUPT_LIMIT {
                let attempt = count + 1;
                host.set_resuming(if rework { "rework" } else { "running" }, &resuming_words(attempt), Resuming { attempt, limit: INTERRUPT_LIMIT });
                note = interrupted_note(round, &said);
                round += 1;
                None
            } else {
                stopped_kept(host, input, &stopped).await?;
                interrupted = Some(said.clone());
                Some(interrupted_wait_reason(&said, count))
            }
        } else if round_queue && host.slot_queue(input).await?.is_some() {
            stopped_kept(host, input, &stopped).await?;
            round += 1;
            base = continue_spec(spec);
            note.clear();
            host.set_state(if rework { "rework" } else { "running" }, "waiting for its round slot");
            None
        } else {
            stopped_kept(host, input, &stopped).await?;
            Some(why)
        };
        if let Some(why) = waiting {
            let taken = match host.wait_ruling(input, why, token_ids.clone(), wait).await? {
                WaitEnd::Closed(done) => return Ok(RoundEnd::Closed(done)),
                WaitEnd::Taken(d) => d,
            };
            if older && taken.decision == "approve" {
                return Ok(match stopped {
                    StoppedRound::Reported(out) => RoundEnd::Agent { out, round },
                    StoppedRound::NoReport { why, .. } => RoundEnd::Unreported { why },
                });
            }
            match interrupted {
                Some(said) => {
                    note = interrupted_note(round, &said);
                    round += 1;
                    host.set_state(if rework { "rework" } else { "running" }, &format!("resuming round {} after its interruption (continued)", round - 1));
                }
                None => {
                    round += 1;
                    base = continue_spec(spec);
                    note.clear();
                    host.set_state("running", &format!("continuing the stopped round (round {round})"));
                }
            }
        }
        host.await_slot(input, round, rework).await?;
        stopped = match host.run_agent(resumed_agent_in(input, repo, format!("{base}{note}"), round, rework)).await {
            Ok(next) => {
                token_ids.push(next.token_id.clone());
                StoppedRound::Reported(next)
            }
            Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "run_agent".into(), reason: format!("the continued agent round was cancelled: {e}") }),
            Err(e) => {
                let (why, cause) = agent_activity_failure(&e, rework, round);
                StoppedRound::NoReport { why, cause }
            }
        };
    }
}

fn stopped_words(stopped: &StoppedRound) -> String {
    match stopped {
        StoppedRound::Reported(out) => {
            let words = report_words(&out.report);
            if words.is_empty() { reason_without_cause(&round_wait_reason(&out.status, &out.report)) } else { words }
        }
        StoppedRound::NoReport { why, .. } => reason_without_cause(why),
    }
}

fn report_words(report: &Value) -> String {
    for key in ["wait_reason", "error", "summary"] {
        if let Some(w) = report.get(key).and_then(Value::as_str).map(str::trim).filter(|w| !w.is_empty()) {
            return w.to_owned();
        }
    }
    String::new()
}

pub(crate) async fn a_done_round_gives_up_its_queue_place<H: RoundHost>(host: &mut H, input: &TaskInput, status: &str, round_queue: bool) -> Result<(), Cancelled> {
    if round_queue && status == "done" && host.slot_queue(input).await?.is_some() {
        host.slot_release(input).await?;
    }
    Ok(())
}

fn stopped_end(stopped: &StoppedRound) -> (String, RoundCause) {
    match stopped {
        StoppedRound::Reported(out) => (round_wait_reason(&out.status, &out.report), stop_cause(&out.status, &out.report).class),
        StoppedRound::NoReport { why, cause } => (cause.on_reason(why), *cause),
    }
}

async fn stopped_kept<H: RoundHost>(host: &mut H, input: &TaskInput, stopped: &StoppedRound) -> Result<(), Cancelled> {
    match stopped {
        StoppedRound::Reported(out) if out.status != "budget" => {
            host.preserve_report(input, &out.status, &agent_summary(&out.report), &out.report, Some(out.activity_id)).await
        }
        StoppedRound::NoReport { why, .. } => host.preserve_wip(input, why).await,
        StoppedRound::Reported(_) => Ok(()),
    }
}

#[derive(Debug)]
pub(crate) enum ReviewStop {
    Again(Option<Resuming>),
    Closed(RunResult),
}

impl PartialEq for ReviewStop {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Again(a), Self::Again(b)) => a == b,
            (Self::Closed(x), Self::Closed(y)) => x.close_state == y.close_state && x.reason == y.reason,
            _ => false,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn review_stopped_with<H: RoundHost>(
    host: &mut H,
    input: &TaskInput,
    round: i64,
    reason: String,
    cause: RoundCause,
    token_ids: &mut Vec<String>,
    infra_retry: bool,
    round_queue: bool,
) -> Result<ReviewStop, Cancelled> {
    let wait = Wait::from(WaitKind::Round);
    if round_queue && host.slot_queue(input).await?.is_some() {
        host.set_state("running", "waiting for its round slot");
        host.await_slot(input, round, false).await?;
        return Ok(ReviewStop::Again(None));
    }
    if !infra_retry || !cause.is_infrastructure() {
        if let WaitEnd::Closed(done) = host.wait_ruling(input, cause.on_reason(&reason), token_ids.clone(), wait).await? {
            return Ok(ReviewStop::Closed(done));
        }
        host.set_state("running", "continuing the stopped review round");
        return Ok(ReviewStop::Again(None));
    }
    let said = reason_without_cause(&reason);
    let count = host.interrupted(input, "review", round, &said, cause).await?;
    if count >= INTERRUPT_LIMIT {
        if let WaitEnd::Closed(done) = host.wait_ruling(input, interrupted_wait_reason(&said, count), token_ids.clone(), wait).await? {
            return Ok(ReviewStop::Closed(done));
        }
        host.set_state("running", "continuing the interrupted review round");
        return Ok(ReviewStop::Again(None));
    }
    let attempt = count + 1;
    let resuming = Resuming { attempt, limit: INTERRUPT_LIMIT };
    host.set_resuming("running", &resuming_words(attempt), resuming);
    Ok(ReviewStop::Again(Some(resuming)))
}
