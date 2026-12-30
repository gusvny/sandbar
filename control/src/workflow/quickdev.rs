use super::*;

#[workflow]
#[derive(Default, Clone)]
pub struct Quickdev {
    pub state: &'static str,
    pub detail: String,
    pub reds: Vec<String>,
    pub decision: Option<Decision>,
    pub approval_activity: i64,
    pub review_note: Option<String>,
    pub round_active: bool,
    pub rounds_running: u32,
    pub wait_kind: Option<WaitKind>,
    pub resuming: Option<Resuming>,
    pub cause: Option<String>,
    pub slot: Option<String>,
}

#[workflow_methods]
impl Quickdev {
    #[query]
    pub fn state(&self, _ctx: &WorkflowContextView) -> Value {
        json!({
            "state": self.state, "detail": self.detail, "reds": self.reds,
            "waiting_approval": self.state == "awaiting_ruling", "round_active": self.round_active,
            "waiting_for": self.wait_kind.map(WaitKind::as_str),
            "resuming": self.resuming, "cause": self.cause, "slot": self.slot,
        })
    }

    #[signal]
    pub fn decide(&mut self, _ctx: &mut temporalio_workflow::SyncWorkflowContext<Self>, d: Decision) {
        if self.decision.is_none() {
            self.decision = Some(d);
        }
    }

    pub(crate) fn set(ctx: &mut WorkflowContext<Self>, state: &'static str, detail: &str) {
        ctx.state_mut(|s| {
            s.state = state;
            s.detail = detail.to_owned();
            s.wait_kind = None;
            s.resuming = None;
            s.cause = None;
            s.slot = None;
        });
    }

    pub(crate) fn set_resuming(ctx: &mut WorkflowContext<Self>, state: &'static str, detail: &str, resuming: Resuming) {
        Self::set(ctx, state, detail);
        ctx.state_mut(|s| {
            s.resuming = Some(resuming);
            s.cause = Some(RoundCause::Infrastructure.as_str().to_owned());
        });
    }

    pub(crate) fn set_slot(ctx: &mut WorkflowContext<Self>, state: &'static str, reason: &str) {
        Self::set(ctx, state, reason);
        ctx.state_mut(|s| s.slot = Some(reason.to_owned()));
    }

    pub(crate) async fn await_round_slot(ctx: &mut WorkflowContext<Self>, task: &str, round: i64, _rework: bool, enabled: bool) -> Result<(), Cancelled> {
        if !enabled {
            return Ok(());
        }
        await_slot_on(&mut QuickdevSlotLatch { ctx }, task, round).await
    }

    pub(crate) fn begin_round(ctx: &mut WorkflowContext<Self>) {
        ctx.state_mut(|s| {
            s.rounds_running = s.rounds_running.saturating_add(1);
            s.round_active = true;
        });
    }

    pub(crate) fn end_round(ctx: &mut WorkflowContext<Self>) {
        ctx.state_mut(|s| {
            s.rounds_running = s.rounds_running.saturating_sub(1);
            s.round_active = s.rounds_running > 0;
        });
    }

    #[run]
    pub async fn run(ctx: &mut WorkflowContext<Self>, input: TaskInput) -> WorkflowResult<RunResult> {
        Self::set(ctx, "pending", "workflow started");
        let r = Self::steps(ctx, input.clone()).await;
        match r {
            Ok(r) => run_end(r),
            Err(Cancelled { during, reason }) => {
                Self::set(ctx, "closed", "closing after cancellation");
                let _ = during;
                let close = ctx
                    .execute_activity(
                        Acts::close,
                        CloseIn {
                            task: input.task.clone(),
                            project: input.project.clone(),
                            workspace: input.workspace.clone(),
                            title: input.title.clone(),
                            desc: input.desc.clone(),
                            spec_files: input.spec_files.clone(),
                            close_state: "canceled".into(),
                            reason: Some(reason.clone()),
                            landed: Vec::new(),
                            history: input.history.clone(),
                            token_ids: Vec::new(),
                            rounds: 1,
                            no_checks: false,
                            actor: None,
                            review_note: ctx.state(|s| s.review_note.clone()),
                        },
                        close_options(),
                    )
                    .await;
                let history_error = match close {
                    Ok(c) => c.history_error,
                    Err(_) => {
                        eprintln!("[quickdev] task {}: close after cancellation did not run; the control plane closes it", input.task);
                        None
                    }
                };
                run_end(RunResult { close_state: "canceled".into(), reason: Some(reason), landed: Vec::new(), history_error })
            }
        }
    }

    async fn steps(ctx: &mut WorkflowContext<Self>, mut input: TaskInput) -> Result<RunResult, Cancelled> {
        let task = input.task.clone();
        let run_dir = input.run_dir.clone();
        let measured_together = ctx.patched(PATCH_COMMAND_SEQUENCE);
        let agent_ruling = ctx.patched(PATCH_AGENT_RULING);
        let continue_round = ctx.patched(PATCH_CONTINUE_ROUND);
        let infra_retry = ctx.patched(PATCH_INFRASTRUCTURE_RETRY);
        let rebase_resolution = ctx.patched(PATCH_REBASE_CONFLICT);
        let bot_signing = ctx.patched(PATCH_BOT_SIGNING);
        let round_slots = ctx.patched(PATCH_ROUND_SLOTS);
        let round_queue = ctx.patched(PATCH_ROUND_QUEUE);
        let earned_checks_stand = ctx.patched(PATCH_EARNED_CHECKS_STAND);
        let landing_waits = ctx.patched(PATCH_LANDING_WAITS_FOR_MERGE_TICKET);
        let item_again = ctx.patched(PATCH_VERIFY_AGAIN);
        let unmeasured = ctx.patched(PATCH_UNMEASURED_ITEMS);
        let review_continuity = ctx.patched(PATCH_REVIEW_CONTINUITY);
        let conflict_review_patch = ctx.patched(PATCH_CONFLICT_REVIEW_CONTEXT);
        let rules = RoundRules { continue_round, infra_retry, round_queue, item_again, unmeasured, review_continuity };
        let mut agent_ruling_approved = false;
        let repo = input
            .verifications
            .first()
            .and_then(|(_, r, _)| input.repos.iter().find(|x| x.id == *r))
            .or(input.repos.first())
            .cloned()
            .ok_or_else(|| Cancelled { during: "run_agent".into(), reason: "no repository declared".into() })?;
        let spec = if input.spec_files.is_empty() {
            input.desc.clone()
        } else {
            format!("{}\n\nSpec files (under the workspace, relative paths): {}", input.desc, input.spec_files.join(", "))
        };

        let reattached = input.reattach.clone();
        if reattached.is_none() {
            Self::await_round_slot(ctx, &task, 1, false, round_slots).await?;
        }
        Self::set(ctx, "running", if reattached.is_some() { "taking the task back from its lost workflow" } else { "run_agent" });
        Self::begin_round(ctx);
        let agent_result = match reattached {
            Some(again) => Ok(again.report),
            None => ctx.execute_activity(Acts::run_agent, AgentIn { github_auth: None,
            task: task.clone(),
            project: input.project.clone(),
            repo: repo.clone(),
            repos: input.repos.clone(),
            declared_repos: input.base_branches.keys().cloned().collect(),
            spec: spec.clone(),
            run_dir: run_dir.clone(),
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
            round: 1,
            rework: false,
            resume: false,
            rebase_resolution: false,
            agent_timeout: input.agent_timeout,
            agent_stall_s: input.agent_stall_s,
            agent_token_budget: input.agent_token_budget,
            agent_turn_budget: input.agent_turn_budget,
            build_cache: None,
        }, agent_options_for(input.agent_timeout)).await,
        };
        Self::end_round(ctx);
        let mut token_ids: Vec<String> = Vec::new();
        let mut agent_round = 1;
        let agent: AgentOut = if continue_round {
            let stopped = match agent_result {
                Ok(a) => {
                    token_ids.push(a.token_id.clone());
                    StoppedRound::Reported(a)
                }
                Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "run_agent".into(), reason: format!("run_agent was cancelled: {e}") }),
                Err(e) => {
                    let (why, cause) = agent_activity_failure(&e, false, 1);
                    StoppedRound::NoReport { why, cause }
                }
            };
            match Self::continue_round(ctx, &input, &repo, stopped, &spec, 1, false, &mut token_ids, false, infra_retry, round_queue).await? {
                RoundEnd::Agent { out, round } => {
                    agent_round = round;
                    out
                }
                RoundEnd::Closed(done) => return Ok(done),
                RoundEnd::Unreported { why } => return Self::close_canceled(ctx, &input, &run_dir, why, Vec::new(), token_ids).await,
            }
        } else {
            let older = true;
            let mut agent = match agent_result {
                Ok(a) => a,
                Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "run_agent".into(), reason: format!("run_agent was cancelled: {e}") }),
                Err(e) => {
                    let (why, cause) = older_agent_activity_failure("run_agent", &e);
                    if !agent_ruling {
                        return Self::close_canceled(ctx, &input, &run_dir, why, Vec::new(), Vec::new()).await;
                    }
                    match Self::continue_round(ctx, &input, &repo, StoppedRound::NoReport { why, cause }, &spec, 1, false, &mut token_ids, older, false, round_queue).await? {
                        RoundEnd::Unreported { why } => return Self::close_canceled(ctx, &input, &run_dir, format!("{why}; no agent report to continue from"), Vec::new(), Vec::new()).await,
                        RoundEnd::Closed(done) => return Ok(done),
                        RoundEnd::Agent { out, round } => {
                            agent_round = round;
                            out
                        }
                    }
                }
            };
            token_ids.push(agent.token_id.clone());
            match Self::continue_after_budget(ctx, &input, &repo, agent, &spec, agent_round, false, &mut token_ids).await? {
                BudgetResume::Agent { out, round } => {
                    agent = out;
                    agent_round = round;
                }
                BudgetResume::Closed(done) => return Ok(done),
                BudgetResume::Unreported { why } => return Self::close_canceled(ctx, &input, &run_dir, why, Vec::new(), token_ids).await,
            }
            if agent.status != "done" {
                if agent_ruling {
                    match Self::continue_round(ctx, &input, &repo, StoppedRound::Reported(agent.clone()), &spec, agent_round, false, &mut token_ids, older, false, round_queue).await? {
                        RoundEnd::Closed(done) => return Ok(done),
                        RoundEnd::Unreported { why } => return Self::close_canceled(ctx, &input, &run_dir, why, Vec::new(), token_ids).await,
                        RoundEnd::Agent { out, round } => {
                            agent = out;
                            agent_round = round;
                            if agent.status != "done" {
                                agent_ruling_approved = true;
                                if agent.commit.as_deref().filter(|c| !c.is_empty()).is_none() {
                                    return Self::close_canceled(ctx, &input, &run_dir, format!("run_agent ended with status \"{}\" and produced no commit{}", agent.status, report_tail(&agent.report)), Vec::new(), token_ids).await;
                                }
                            }
                        }
                    }
                } else {
                    return Self::close_canceled(ctx, &input, &run_dir, format!("run_agent ended with status \"{}\"{}", agent.status, report_tail(&agent.report)), Vec::new(), token_ids).await;
                }
            }
            agent
        };
        let no_change_ready = agent_round > 1 && !round_needs_a_change(Some(&agent));
        if let Some(reason) = close_reason_for_no_commit(&agent, agent_round) {
            return Self::close_canceled(ctx, &input, &run_dir, reason, Vec::new(), token_ids).await;
        }

        let (mut changed, mut trees) = match ctx.execute_activity(Acts::changed, ChangedIn { task: task.clone(), repos: input.repos.clone() }, quick_options()).await {
            Ok(c) => { input.repos = c.repos; (c.changed, c.trees) },
            Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "land".into(), reason: format!("land was cancelled: {e}") }),
            Err(e) => return Self::close_canceled(ctx, &input, &run_dir, format!("cannot tell which worktrees changed: {}", activity_message(&e)), Vec::new(), token_ids).await,
        };
        if changed.is_empty() && !no_change_ready {
            return Self::close_canceled(ctx, &input, &run_dir, "the agent changed nothing".into(), Vec::new(), token_ids).await;
        }
        let verification_rework = ctx.patched(PATCH_VERIFICATION_REWORK);
        let mut reds: Vec<String> = Vec::new();
        let mut red_briefs: Vec<String> = Vec::new();
        let mut green: BTreeMap<String, Value> = BTreeMap::new();
        let mut stood: BTreeMap<String, Earned> = BTreeMap::new();
        if !measured_together {
            Self::set(ctx, "verifying", "verifying");
            Self::run_verifications(ctx, &input, &task, &repo, &changed, &run_dir, &mut reds, &mut red_briefs, &mut green).await?;
            if !reds.is_empty() && !verification_rework {
                ctx.state_mut(|s| s.reds = reds.clone());
                let reason = format!("verification red: {}", reds.join("; "));
                return Self::close_canceled(ctx, &input, &run_dir, reason, Vec::new(), token_ids).await;
            }
            if reds.is_empty() && green.is_empty() && input.verifications.iter().any(|(_, r, _)| changed.contains_key(r)) {
                return Self::close_canceled(ctx, &input, &run_dir, "no verification was green".into(), Vec::new(), token_ids).await;
            }
        }

        let mut review_approved = false;
        let review_active = if ctx.patched(PATCH_REVIEW_ROUNDS) {
            if let Some(note) = crate::review::skip_note(&input) {
                input.review_note = Some(note.to_owned());
                ctx.state_mut(|s| s.review_note = input.review_note.clone());
                false
            } else {
                true
            }
        } else {
            false
        };
        let reviewer = crate::review::reviewer_of(&input).cloned().unwrap_or_default();
        let original_spec = spec.clone();
        let mut active_spec = original_spec.clone();
        let mut tracker = crate::review::ReviewTracker::default();
        let mut resolution: Option<String> = None;
        let mut conflict_review_bases: Option<BTreeMap<String, String>> = None;
        let mut conflict_review_paths: Vec<String> = Vec::new();
        let mut conflict_review: Option<ConflictResolutionReview> = None;
        let mut approval_done = input.approve.as_deref() != Some("landing") || input.reattach.as_ref().is_some_and(|again| again.approved);
        let mut landed_list: Vec<(String, String)> = Vec::new();
        'review_and_land: loop {
            if let Some(resolution_spec) = resolution.take() {
                Self::set(ctx, "rework", "resolving the rebase conflict");
                ctx.state_mut(|s| s.cause = Some(CAUSE_REBASE.to_owned()));
                let closed = if measured_together {
                    Self::rework_alone(ctx, &mut input, &task, &run_dir, &repo, resolution_spec, rules, &mut MeasuredState { changed: &mut changed, trees: &mut trees, tracker: &mut tracker, token_ids: &mut token_ids, agent_round: &mut agent_round }).await?
                } else {
                    Self::rework_and_verify(ctx, &mut input, &task, &repo, resolution_spec, continue_round, infra_retry, round_queue, &mut changed, &mut trees, &mut agent_round, &mut token_ids, &mut reds, &mut red_briefs, &mut green, &mut stood, false).await?
                };
                if let Some(done) = closed {
                    return Ok(done);
                }
                if conflict_review_patch {
                    if let Some(bases) = conflict_review_bases.take() {
                        let diff_in = crate::activities::resolution_review::ResolutionReviewDiffIn { repos: input.repos.clone(), bases, paths: std::mem::take(&mut conflict_review_paths), max_bytes: None };
                        match ctx.execute_activity(Acts::resolution_review_diff, diff_in, quick_options()).await { Ok(diff) => conflict_review = Some(diff), Err(_) => Self::set(ctx, "review", "conflict-resolution delta diff unavailable") }
                    }
                }
            }
            let mut resume_review: Option<Resuming> = None;
            if measured_together {
                let round = tracker.rounds + 1;
                Self::set(ctx, "verifying", &format!("the suite and the review together, round {round}"));
                match Self::measured_together(ctx, &mut input, &task, &run_dir, &repo, &reviewer, review_active, &active_spec, rules, &mut MeasuredState { changed: &mut changed, trees: &mut trees, tracker: &mut tracker, token_ids: &mut token_ids, agent_round: &mut agent_round }, conflict_review.take()).await? {
                    BesideEnd::Green(measured) => green = measured.green,
                    BesideEnd::Again | BesideEnd::Red(_) => {
                        approval_done = false;
                        continue 'review_and_land;
                    }
                    BesideEnd::Closed(done) => return Ok(done),
                }
            } else if verification_rework || review_active {
                loop {
                    if !reds.is_empty() {
                        ctx.state_mut(|s| s.reds = reds.clone());
                        if !verification_rework {
                            let reason = format!("verification red after the rework: {}", reds.join("; "));
                            return Self::close_canceled(ctx, &input, &run_dir, reason, Vec::new(), token_ids).await;
                        }
                        let rework_brief = match tracker.record_verifications(&reds, input.rework_limit) {
                            crate::review::VerificationDecision::Green => None,
                            crate::review::VerificationDecision::Limit { reason } => {
                                let wait = if continue_round { Wait::from(WaitKind::Rework) } else { Wait::older(WaitKind::Approval) };
                                match Self::wait_again(ctx, &input, &green, &changed, &run_dir, reason, None, Vec::new(), token_ids.clone(), wait).await? {
                                    WaitEnd::Closed(done) => return Ok(done),
                                    WaitEnd::Taken(d) if !continue_round && d.decision == "approve" => {
                                        review_approved = true;
                                        break;
                                    }
                                    WaitEnd::Taken(_) => Some(verification_rework_spec(&active_spec, &red_briefs)),
                                }
                            }
                            crate::review::VerificationDecision::Rework => Some(verification_rework_spec(&active_spec, &red_briefs)),
                        };
                        if let Some(brief) = rework_brief {
                            if let Some(done) = Self::rework_and_verify(ctx, &mut input, &task, &repo, brief, continue_round, infra_retry, round_queue, &mut changed, &mut trees, &mut agent_round, &mut token_ids, &mut reds, &mut red_briefs, &mut green, &mut stood, false).await? {
                                return Ok(done);
                            }
                            continue;
                        }
                    }
                    if !review_active {
                        break;
                    }
                    if agent_round > 1 && green.is_empty() && input.verifications.iter().any(|(_, r, _)| changed.contains_key(r)) {
                        return Self::close_canceled(ctx, &input, &run_dir, "no verification was green after the rework".into(), Vec::new(), token_ids).await;
                    }
                    let round = tracker.rounds + 1;
                    match resume_review.take() {
                        Some(resuming) => Self::set_resuming(ctx, "running", &resuming_words(resuming.attempt), resuming),
                        None => Self::set(ctx, "running", &format!("review round {round}")),
                    }
                    let review_in = ReviewIn {
                        task: task.clone(),
                        project: input.project.clone(),
                        round,
                        timeout_s: input.review_timeout,
                        stall_s: input.review_stall_s,
                        token_budget: input.review_token_budget,
                        turn_budget: input.review_turn_budget,
                        repos: input.repos.clone(),
                        worktrees: crate::review::changed_worktrees(&input, &changed),
                        spec: active_spec.clone(),
                        verifications: review_verifications(&input, &changed, &green),
                        layout: crate::review::repository_layout(&input, &changed),
                        role: reviewer.id.clone(),
                        role_prompt: reviewer.prompt.clone(),
                        model: reviewer.model.clone(),
                        fallback: reviewer.fallback.clone(),
                        thinking: reviewer.thinking.clone(),
                        permission: reviewer.permission.clone(),
                        run_dir: run_dir.clone(),
                        continuation: if rules.review_continuity && round > 1 {
                            Some(crate::types::ReviewContinuation {
                                prior_round: round - 1,
                                prior_findings: tracker.latest.iter().filter(|f| f.blocking).cloned().collect(),
                            })
                        } else {
                            None
                        },
                        retry_note: None,
                        conflict_resolution: conflict_review.take(),
                    };
                    Self::begin_round(ctx);
                    let review_result = ctx.execute_activity(Acts::review, review_in, review_options_for(input.review_timeout)).await;
                    Self::end_round(ctx);
                    let out = match review_result {
                        Ok(o) => o,
                        Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "review".into(), reason: format!("review was cancelled: {e}") }),
                        Err(e) => review_activity_failed(&e, round),
                    };
                    if !out.token_id.is_empty() {
                        token_ids.push(out.token_id.clone());
                    }
                    a_done_round_gives_up_its_queue_place(&mut QuickdevRoundHost { ctx }, &input, &out.status, round_queue).await?;
                    let rework_brief = match tracker.record(&out, input.rework_limit) {
                        crate::review::ReviewDecision::Pass => break,
                        crate::review::ReviewDecision::Failed { reason } => {
                            if continue_round {
                                let mut host = QuickdevRoundHost { ctx };
                                match review_stopped_with(&mut host, &input, round, reason, stop_cause(&out.status, &out.report).class, &mut token_ids, infra_retry, round_queue).await? {
                                    ReviewStop::Again(resuming) => {
                                        resume_review = resuming;
                                        continue;
                                    }
                                    ReviewStop::Closed(done) => return Ok(done),
                                }
                            }
                            let wait = Wait::older(WaitKind::Approval);
                            match Self::wait_agent_ruling(ctx, &input, &run_dir, reason, token_ids.clone(), wait).await? {
                                WaitEnd::Closed(done) => return Ok(done),
                                WaitEnd::Taken(d) if d.decision == "continue" => {
                                    Self::set(ctx, "running", "continuing the stopped review round");
                                    continue;
                                }
                                WaitEnd::Taken(_) => {
                                    review_approved = true;
                                    break;
                                }
                            }
                        }
                        crate::review::ReviewDecision::Limit { reason } => {
                            let mut reason = reason;
                            if !tracker.latest.is_empty() {
                                reason.push_str("\nFindings:");
                                for f in &tracker.latest {
                                    reason.push_str(&format!("\n- [{}] {} ({}{})", if f.blocking { "blocking" } else { "non-blocking" }, f.title, if f.file.is_empty() { "" } else { f.file.as_str() }, if f.file.is_empty() { String::new() } else { format!(":{}", f.line) }));
                                }
                            }
                            let wait = if continue_round { Wait::from(WaitKind::Rework) } else { Wait::older(WaitKind::Approval) };
                            match Self::wait_again(ctx, &input, &green, &changed, &run_dir, reason, None, Vec::new(), token_ids.clone(), wait).await? {
                                WaitEnd::Closed(done) => return Ok(done),
                                WaitEnd::Taken(d) if !continue_round && d.decision == "approve" => {
                                    review_approved = true;
                                    break;
                                }
                                WaitEnd::Taken(_) => Some(crate::review::rework_spec(&active_spec, &tracker.latest)),
                            }
                        }
                        crate::review::ReviewDecision::Rework => Some(crate::review::rework_spec(&active_spec, &tracker.latest)),
                    };
                    if let Some(brief) = rework_brief {
                        if let Some(done) = Self::rework_and_verify(ctx, &mut input, &task, &repo, brief, continue_round, infra_retry, round_queue, &mut changed, &mut trees, &mut agent_round, &mut token_ids, &mut reds, &mut red_briefs, &mut green, &mut stood, false).await? {
                            return Ok(done);
                        }
                    }
                }
            }

            let wait_for_approval = input.approve.as_deref() == Some("landing") && ctx.patched(PATCH_APPROVAL_WAIT) && !approval_done && !agent_ruling_approved && !review_approved;
            let bot_branch_landing = ctx.patched(PATCH_BOT_BRANCH_LANDING);
            let mut signed_by: Option<String> = None;
            let mut on_bot_branch = false;
            if wait_for_approval && (bot_signing || bot_branch_landing) {
                match ctx.execute_activity(Acts::bot_signing, SigningIn { task: task.clone(), verifications: approval_verifications(&input, &changed, &green) }, quick_options()).await {
                    Ok(o) => {
                        signed_by = o.signed_by;
                        on_bot_branch = bot_branch_landing && o.lands_on_bot_branch;
                    }
                    Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "approval".into(), reason: format!("cancelled while the control plane signed for the task's bot: {e}") }),
                    Err(e) => eprintln!("[quickdev] task {}: the control plane could not say whether a bot signs here ({}); the gate waits for a person", task, activity_message(&e)),
                }
            }
            if wait_for_approval && signed_by.is_none() && !on_bot_branch {
                let verifications = approval_verifications(&input, &changed, &green);
                let required = ctx.execute_activity(Acts::approval_required, ApprovalRequiredIn { task: task.clone(), repos: input.repos.clone(), verifications, reason: input.reattach.as_ref().filter(|_| tracker.rounds <= 1).map(|again| again.line.clone()), rebased_onto: None }, quick_options()).await;
                let approval_activity = match required {
                    Ok(r) => r.activity_id,
                    Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "approval".into(), reason: format!("cancelled while recording the approval wait: {e}") }),
                    Err(e) => return Self::close_canceled(ctx, &input, &run_dir, format!("cannot open the approval step: {}", activity_message(&e)), Vec::new(), token_ids.clone()).await,
                };
                ctx.state_mut(|s| { s.approval_activity = approval_activity; });
                Self::set(ctx, "awaiting_ruling", "waiting for approval");
                ctx.state_mut(|s| s.wait_kind = Some(WaitKind::Approval));
                let decision = match Self::await_decision(ctx, Wait::from(WaitKind::Approval), "waiting for approval").await {
                    Ok(d) => d,
                    Err(e) => return Err(e),
                };
                let _ = ctx.execute_activity(Acts::approval_decided, ApprovalDecidedIn { task: task.clone(), decision: decision.clone(), activity_id: approval_activity }, quick_options()).await;
                if decision.decision != "approve" {
                    let why = decision.reason.unwrap_or_default();
                    let reason = if why.trim().is_empty() { "rejected by the reviewer (no reason given)".to_owned() } else { why };
                    return Self::close_canceled(ctx, &input, &run_dir, reason, Vec::new(), token_ids).await;
                }
                Self::set(ctx, "landed", "approved; landing");
            } else if let Some(bot) = signed_by.as_deref() {
                Self::set(ctx, "landed", &format!("approved by {bot}; landing"));
            } else if on_bot_branch {
                Self::set(ctx, "landed", "no person's gate on a bot branch; landing");
            } else if agent_ruling_approved {
                Self::set(ctx, "landed", "agent report approved; landing");
            }
            approval_done = true;
            if landing_waits {
                Self::await_landing_turn(ctx, &task).await?;
            }
            if input.repos.iter().any(|r| r.branch == format!("task/{}", input.task)) {
                return Self::track_prs(ctx, &input, token_ids).await;
            }

            let report = &agent.report;
            let s = |k: &str| report.get(k).and_then(Value::as_str).unwrap_or("").trim().to_owned();
            let open_questions: Vec<String> = report.get("open_questions").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default();

            if !ctx.patched(PATCH_STALE_BASE_REBASE) {
                for (repo_id, commit) in &changed {
                    let lrepo = input.repos.iter().find(|r| r.id == *repo_id).cloned().unwrap_or_else(|| repo.clone());
                    let items = crate::project::verification_ids_for(&input.verifications, repo_id);
                    let tree = trees.get(repo_id).cloned().unwrap_or_default();
                    let evidence = landing_evidence(&items, &green, repo_id, &tree, &[]);
                    let receipt = if items.is_empty() {
                        Value::Null
                    } else {
                        receipt_for(&green, &tree)
                    };
                    let summary: BTreeMap<String, String> = BTreeMap::from([
                        ("What".to_owned(), if repo_id == &repo.id { s("summary") } else { format!("{} (repository {repo_id})", s("summary")) }),
                        ("Why".to_owned(), input.desc.clone()),
                        ("Evidence".to_owned(), evidence),
                        ("Rulings".to_owned(), "none".to_owned()),
                        ("Leftovers".to_owned(), open_questions.join("; ")),
                    ]);
                    let attempt = match ctx.execute_activity(Acts::land, LandIn { task: task.clone(), repo: lrepo.clone(), commit: commit.clone(), summary, receipt: receipt.clone(), verifications: items.clone(), run_dir: run_dir.clone(), reds: Vec::new(), round_commit: None, worktree_commit: None, earned_on: None }, land_options()).await {
                        Ok(l) => LandAttempt::landed(&l),
                        Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "land".into(), reason: format!("land was cancelled: {e}") }),
                        Err(e) => LandAttempt::Failed { reason: format!("land refused or failed (repository {repo_id}): {}", activity_message(&e)), stale: false },
                    };
                    match attempt {
                        LandAttempt::Landed { sha, already } => {
                            if already {
                                Self::set(ctx, "landed", &format!("{repo_id} was already landed"));
                            }
                            landed_list.push((repo_id.clone(), sha));
                        }
                        LandAttempt::Failed { reason, .. } => return Self::close_canceled(ctx, &input, &run_dir, reason, landed_list.clone(), token_ids).await,
                    }
                }
            } else {
                let mut needs_reverify = false;
                let mut last_rebased_onto: Option<String> = None;
                let mut stale_retries = 0;
                let mut rebase_attempt = 0;
                let mut landing_reds: Vec<String> = Vec::new();
                let mut taken: BTreeMap<String, (String, String)> = BTreeMap::new();
                loop {
                    rebase_attempt += 1;
                    let mut rebased_any = false;
                    let mut conflicts: Vec<String> = Vec::new();
                    let mut conflict_files: Vec<String> = Vec::new();
                    let mut conflict_tips: Vec<String> = Vec::new();
                    let mut sync_error: Option<String> = None;
                    let mut targets: BTreeMap<String, String> = BTreeMap::new();
                    let mut unresolved: Vec<String> = Vec::new();
                    let mut rebased: Vec<Rebased> = Vec::new();
                    for (repo_id, commit) in changed.clone() {
                        let lrepo = input.repos.iter().find(|r| r.id == *repo_id).cloned().unwrap_or_else(|| repo.clone());
                        Self::set(ctx, "landed", &format!("checking main for {repo_id}"));
                        let r = match ctx.execute_activity(Acts::rebase, RebaseIn { task: task.clone(), base_branch: input.base_branches.get(&repo_id).cloned(), repo: lrepo, commit, round: rebase_attempt }, quick_options()).await {
                            Ok(r) => r,
                            Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "rebase".into(), reason: format!("rebase was cancelled: {e}") }),
                            Err(e) => { sync_error = Some(format!("cannot check or rebase (repository {repo_id}): {}", activity_message(&e))); break; }
                        };
                        targets.insert(repo_id.clone(), r.branch.clone());
                        if let (Some(round_commit), Some(worktree_commit)) = (&r.round_commit, &r.worktree_commit) {
                            taken.insert(repo_id.clone(), (round_commit.clone(), worktree_commit.clone()));
                        }
                        let rebased_here = Rebased { repo: repo_id.clone(), approved: r.old_commit.clone(), tree: trees.get(&repo_id).cloned(), checks_stand: r.checks_stand };
                        match note_rebase(&repo_id, r, &mut changed, &mut trees) {
                            RebaseNote::Conflict { why, files, tip, branch } => {
                                conflicts.push(why);
                                conflict_files.extend(files);
                                conflict_tips.push(format!("{branch} at {tip}"));
                            }
                            RebaseNote::Unresolved(why) => unresolved.push(why),
                            RebaseNote::Rebased { onto } => {
                                rebased_any = true;
                                last_rebased_onto = Some(onto);
                                rebased.push(rebased_here);
                            }
                            RebaseNote::Unchanged => {}
                        }
                    }
                    let stood_now = stood_after_rebase(earned_checks_stand, &targets, &rebased);
                    let gate_runs_again = match &stood_now {
                        Some(_) => needs_reverify,
                        None => {
                            needs_reverify |= rebased_any;
                            rebased_any || needs_reverify
                        }
                    };
                    if let Some(reason) = sync_error {
                        if let WaitEnd::Closed(done) = Self::wait_again(ctx, &input, &green, &changed, &run_dir, reason, last_rebased_onto.clone(), landed_list.clone(), token_ids.clone(), landing_retry_wait()).await? {
                            return Ok(done);
                        }
                        continue;
                    }
                    if !unresolved.is_empty() {
                        let reason = unresolved_wait_reason(&unresolved);
                        if let WaitEnd::Closed(done) = Self::wait_again(ctx, &input, &green, &changed, &run_dir, reason, last_rebased_onto.clone(), landed_list.clone(), token_ids.clone(), Wait::from(WaitKind::Rebase)).await? {
                            return Ok(done);
                        }
                        let spec = unresolved_round_spec(&original_spec, &unresolved);
                        Self::set(ctx, "rework", &format!("resolving the rebase conflict (attempt {rebase_attempt})"));
                        ctx.state_mut(|s| s.cause = Some(CAUSE_REBASE.to_owned()));
                        active_spec = spec.clone();
                        resolution = Some(spec);
                        continue 'review_and_land;
                    }
                    if !conflicts.is_empty() {
                        if !rebase_resolution {
                            let reason = format!("rebase conflict on main: {}", conflicts.join("; "));
                            if let WaitEnd::Closed(done) = Self::wait_again(ctx, &input, &green, &changed, &run_dir, reason, last_rebased_onto.clone(), landed_list.clone(), token_ids.clone(), landing_retry_wait()).await? {
                                return Ok(done);
                            }
                            continue;
                        }
                        let tips = unique(&conflict_tips);
                        let files = unique(&conflict_files);
                        let reason = rebase_conflict_reason(&conflicts);
                        let budget = Self::rebase_conflict(ctx, &input, rebase_attempt, &reason).await?;
                        let (attempt, resolution_spec) = match rebase_step(&original_spec, budget.used, budget.limit, &conflicts, &tips, &files) {
                            RebaseStep::Resolve { attempt, spec } => (attempt, spec),
                            RebaseStep::Wait { reason } => {
                                match Self::wait_again(ctx, &input, &green, &changed, &run_dir, reason, last_rebased_onto.clone(), landed_list.clone(), token_ids.clone(), Wait::from(WaitKind::Rebase)).await? {
                                    WaitEnd::Closed(done) => return Ok(done),
                                    WaitEnd::Taken(_) => (budget.used + 1, rebase_resolution_spec(&original_spec, &tips, &files)),
                                }
                            }
                        };
                        Self::set(ctx, "rework", &format!("resolving the rebase conflict (attempt {attempt})"));
                        ctx.state_mut(|s| s.cause = Some(CAUSE_REBASE.to_owned()));
                        active_spec = resolution_spec.clone();
                        resolution = Some(resolution_spec);
                        conflict_review_bases = Some(input.repos.iter().map(|r| (r.id.clone(), changed.get(&r.id).cloned().unwrap_or_else(|| r.base_commit.clone()))).collect());
                        conflict_review_paths = files.clone();
                        continue 'review_and_land;
                    }
                    if gate_runs_again && measured_together {
                        green.clear();
                        stood.clear();
                        reds.clear();
                        red_briefs.clear();
                        Self::set(ctx, "verifying", "the whole set again on the rebased tree");
                        match Self::remeasured_after_rebase(ctx, &mut input, &task, &run_dir, &repo, &active_spec, rules, &mut MeasuredState { changed: &mut changed, trees: &mut trees, tracker: &mut tracker, token_ids: &mut token_ids, agent_round: &mut agent_round }).await? {
                            BesideEnd::Green(measured) => {
                                green = measured.green;
                                needs_reverify = false;
                                landing_reds.clear();
                                ctx.state_mut(|s| s.reds.clear());
                            }
                            BesideEnd::Red(measured) => {
                                green = measured.green;
                                reds = measured.reds;
                                red_briefs = measured.red_briefs;
                                needs_reverify = true;
                                if red_after_rebase_lands(bot_branch_landing, &targets) {
                                    landing_reds = reds.clone();
                                } else {
                                    let reason = format!("verification red after the rebase: {}", reds.join("; "));
                                    let wait = red_landing_wait(ctx.patched(PATCH_RED_LANDING_CONTINUE));
                                    match Self::wait_again(ctx, &input, &green, &changed, &run_dir, reason, last_rebased_onto.clone(), landed_list.clone(), token_ids.clone(), wait).await? {
                                        WaitEnd::Closed(done) => return Ok(done),
                                        WaitEnd::Taken(d) if red_landing_next(&d, verification_rework) == RedLandingNext::OneMoreRound => {
                                            Self::set(ctx, "rework", "one more round after the red landing");
                                            let brief = rework_brief(&active_spec, &red_briefs, &[]);
                                            if let Some(done) = Self::rework_alone(ctx, &mut input, &task, &run_dir, &repo, brief, rules, &mut MeasuredState { changed: &mut changed, trees: &mut trees, tracker: &mut tracker, token_ids: &mut token_ids, agent_round: &mut agent_round }).await? {
                                                return Ok(done);
                                            }
                                            approval_done = false;
                                            continue 'review_and_land;
                                        }
                                        WaitEnd::Taken(_) => continue,
                                    }
                                }
                            }
                            BesideEnd::Again => {
                                approval_done = false;
                                continue 'review_and_land;
                            }
                            BesideEnd::Closed(done) => return Ok(done),
                        }
                    } else if gate_runs_again {
                        green.clear();
                        stood.clear();
                        reds.clear();
                        red_briefs.clear();
                        Self::run_verifications(ctx, &input, &task, &repo, &changed, &run_dir, &mut reds, &mut red_briefs, &mut green).await?;
                        if !reds.is_empty() {
                            needs_reverify = true;
                            ctx.state_mut(|s| s.reds = reds.clone());
                            if red_after_rebase_lands(ctx.patched(PATCH_BOT_BRANCH_LANDING), &targets) {
                                landing_reds = reds.clone();
                            } else {
                                let reason = format!("verification red after the rebase: {}", reds.join("; "));
                                let wait = red_landing_wait(ctx.patched(PATCH_RED_LANDING_CONTINUE));
                                match Self::wait_again(ctx, &input, &green, &changed, &run_dir, reason, last_rebased_onto.clone(), landed_list.clone(), token_ids.clone(), wait).await? {
                                    WaitEnd::Closed(done) => return Ok(done),
                                    WaitEnd::Taken(d) if red_landing_next(&d, verification_rework) == RedLandingNext::OneMoreRound => {
                                        Self::set(ctx, "rework", "one more round after the red landing");
                                        let brief = verification_rework_spec(&active_spec, &red_briefs);
                                        if let Some(done) = Self::rework_and_verify(ctx, &mut input, &task, &repo, brief, continue_round, infra_retry, round_queue, &mut changed, &mut trees, &mut agent_round, &mut token_ids, &mut reds, &mut red_briefs, &mut green, &mut stood, true).await? {
                                            return Ok(done);
                                        }
                                        continue 'review_and_land;
                                    }
                                    WaitEnd::Taken(_) => continue,
                                }
                            }
                        } else {
                            needs_reverify = false;
                            landing_reds.clear();
                            ctx.state_mut(|s| s.reds.clear());
                        }
                    } else if let Some(now) = stood_now {
                        keep_earned(&mut stood, now);
                    }

                    if landing_waits && Self::await_landing_turn(ctx, &task).await? {
                        continue;
                    }

                    let mut land_failure: Option<(String, bool)> = None;
                    for (repo_id, commit) in changed.clone() {
                        let lrepo = input.repos.iter().find(|r| r.id == *repo_id).cloned().unwrap_or_else(|| repo.clone());
                        let items = crate::project::verification_ids_for(&input.verifications, &repo_id);
                        let tree = trees.get(&repo_id).cloned().unwrap_or_default();
                        let earned = checks_earned_on(&stood, &repo_id, &commit);
                        let measured = earned.map(|(_, tree)| tree.as_str()).unwrap_or(tree.as_str());
                        let mut evidence = landing_evidence(&items, &green, &repo_id, measured, &landing_reds);
                        if let Some((earned_commit, _)) = earned {
                            evidence.push_str(&earned_evidence(earned_commit, &tree));
                        }
                        let receipt = if items.is_empty() {
                            Value::Null
                        } else {
                            receipt_for(&green, measured)
                        };
                        let summary: BTreeMap<String, String> = BTreeMap::from([
                            ("What".to_owned(), if repo_id == repo.id { s("summary") } else { format!("{} (repository {repo_id})", s("summary")) }),
                            ("Why".to_owned(), input.desc.clone()),
                            ("Evidence".to_owned(), evidence),
                            ("Rulings".to_owned(), "none".to_owned()),
                            ("Leftovers".to_owned(), open_questions.join("; ")),
                        ]);
                        Self::set(ctx, "landed", &format!("landing {repo_id}"));
                        let attempt = match ctx.execute_activity(Acts::land, LandIn { task: task.clone(), repo: lrepo.clone(), commit: commit.clone(), summary, receipt: receipt.clone(), verifications: items.clone(), run_dir: run_dir.clone(), reds: landing_reds.clone(), round_commit: taken.get(&repo_id).map(|(round, _)| round.clone()), worktree_commit: taken.get(&repo_id).map(|(_, worktree)| worktree.clone()), earned_on: earned.map(|(earned_commit, _)| earned_commit.clone()) }, land_options()).await {
                            Ok(l) => LandAttempt::landed(&l),
                            Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "land".into(), reason: format!("land was cancelled: {e}") }),
                            Err(e) => {
                                let msg = activity_message(&e);
                                let stale = is_stale_base_refusal(&msg);
                                LandAttempt::Failed { reason: format!("land refused or failed (repository {repo_id}): {msg}"), stale }
                            }
                        };
                        match attempt {
                            LandAttempt::Landed { sha, already } => {
                                if already {
                                    Self::set(ctx, "landed", &format!("{repo_id} was already landed"));
                                }
                                if !sha.is_empty() {
                                    changed.insert(repo_id.clone(), sha.clone());
                                }
                                landed_list.push((repo_id.clone(), sha));
                            }
                            LandAttempt::Failed { reason, stale } => {
                                land_failure = Some((reason, stale));
                                break;
                            }
                        }
                    }
                    if let Some((reason, stale)) = land_failure {
                        if stale && landed_list.is_empty() && stale_retries < 2 {
                            stale_retries += 1;
                            continue;
                        }
                        if let WaitEnd::Closed(done) = Self::wait_again(ctx, &input, &green, &changed, &run_dir, reason, last_rebased_onto.clone(), landed_list.clone(), token_ids.clone(), landing_retry_wait()).await? {
                            return Ok(done);
                        }
                        continue;
                    }
                    break;
                }
            }
            break;
        }

        Self::set(ctx, "closed", "closing");
        let close = ctx
            .execute_activity(
                Acts::close,
                CloseIn { task: task.clone(), project: input.project.clone(), workspace: input.workspace.clone(), title: input.title.clone(), desc: input.desc.clone(), spec_files: input.spec_files.clone(), close_state: "completed".into(), reason: None, landed: landed_list.clone(), history: input.history.clone(), token_ids, rounds: 1, no_checks: false, actor: None, review_note: input.review_note.clone() },
                quick_options(),
            )
            .await;
        match close {
            Ok(c) => Ok(RunResult { close_state: c.close_state, reason: c.reason, landed: landed_list, history_error: c.history_error }),
            Err(ActivityExecutionError::Cancelled(e)) => Err(Cancelled { during: "close".into(), reason: format!("close was cancelled: {e}") }),
            Err(e) => Err(Cancelled { during: "close".into(), reason: format!("landed but close failed: {e}") }),
        }
    }

    async fn continue_after_budget(
        ctx: &mut WorkflowContext<Self>,
        input: &TaskInput,
        repo: &RepoTarget,
        out: AgentOut,
        spec: &str,
        round: i64,
        rework: bool,
        token_ids: &mut Vec<String>,
    ) -> Result<BudgetResume, Cancelled> {
        let mut host = QuickdevRoundHost { ctx };
        continue_after_budget_with(&mut host, input, repo, out, spec, round, rework, token_ids).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn continue_round(
        ctx: &mut WorkflowContext<Self>,
        input: &TaskInput,
        repo: &RepoTarget,
        stopped: StoppedRound,
        spec: &str,
        round: i64,
        rework: bool,
        token_ids: &mut Vec<String>,
        older: bool,
        infra_retry: bool,
        round_queue: bool,
    ) -> Result<RoundEnd, Cancelled> {
        let mut host = QuickdevRoundHost { ctx };
        continue_round_with(&mut host, input, repo, stopped, spec, round, rework, token_ids, older, infra_retry, round_queue).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn rework_and_verify(
        ctx: &mut WorkflowContext<Self>,
        input: &mut TaskInput,
        task: &str,
        repo: &RepoTarget,
        brief: String,
        continue_round: bool,
        infra_retry: bool,
        round_queue: bool,
        changed: &mut BTreeMap<String, String>,
        trees: &mut BTreeMap<String, String>,
        agent_round: &mut i64,
        token_ids: &mut Vec<String>,
        reds: &mut Vec<String>,
        red_briefs: &mut Vec<String>,
        green: &mut BTreeMap<String, Value>,
        stood: &mut BTreeMap<String, Earned>,
        resume: bool,
    ) -> Result<Option<RunResult>, Cancelled> {
        *agent_round += 1;
        let rrepo = round_repo(repo, changed);
        let (closed, last) = match Self::rework_agent(ctx, input, &rrepo, brief, agent_round, token_ids, continue_round, infra_retry, round_queue, resume).await? {
            ReworkEnd::Closed(done) => return Ok(Some(done)),
            ReworkEnd::Ran(out) => (out.is_none(), out),
        };
        match ctx.execute_activity(Acts::changed, ChangedIn { task: task.to_owned(), repos: input.repos.clone() }, quick_options()).await {
            Ok(c) => { input.repos = c.repos; *changed = c.changed; *trees = c.trees; }
            Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "land".into(), reason: format!("land was cancelled: {e}") }),
            Err(e) => return Self::close_canceled(ctx, input, &input.run_dir, format!("cannot tell which worktrees changed after rework: {}", activity_message(&e)), Vec::new(), token_ids.clone()).await.map(Some),
        }
        if changed.is_empty() && (closed || round_needs_a_change(last.as_ref())) {
            return Self::close_canceled(ctx, input, &input.run_dir, "the rework changed nothing".into(), Vec::new(), token_ids.clone()).await.map(Some);
        }
        Self::set(ctx, "verifying", "verifying after rework");
        reds.clear();
        red_briefs.clear();
        green.clear();
        stood.clear();
        Self::run_verifications(ctx, input, task, repo, changed, &input.run_dir, reds, red_briefs, green).await?;
        if reds.is_empty() {
            ctx.state_mut(|s| s.reds.clear());
        }
        Ok(None)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn rework_agent(
        ctx: &mut WorkflowContext<Self>,
        input: &TaskInput,
        repo: &RepoTarget,
        spec: String,
        round: &mut i64,
        token_ids: &mut Vec<String>,
        continue_round: bool,
        infra_retry: bool,
        round_queue: bool,
        resume: bool,
    ) -> Result<ReworkEnd, Cancelled> {
        Self::set(ctx, "rework", &format!("rework round {round}"));
        let round_slots = ctx.patched(PATCH_ROUND_SLOTS);
        Self::await_round_slot(ctx, &input.task, *round, true, round_slots).await?;
        Self::begin_round(ctx);
        let agent_result = ctx.execute_activity(Acts::run_agent, AgentIn { github_auth: None,
            task: input.task.clone(),
            project: input.project.clone(),
            repo: repo.clone(),
            repos: input.repos.clone(),
            declared_repos: input.base_branches.keys().cloned().collect(),
            spec: spec.clone(),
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
            round: *round,
            rework: true,
            resume,
            rebase_resolution: false,
            agent_timeout: input.agent_timeout,
            agent_stall_s: input.agent_stall_s,
            agent_token_budget: input.agent_token_budget,
            agent_turn_budget: input.agent_turn_budget,
            build_cache: None,
        }, agent_options_for(input.agent_timeout)).await;
        Self::end_round(ctx);
        if continue_round {
            let stopped = match agent_result {
                Ok(a) => {
                    token_ids.push(a.token_id.clone());
                    StoppedRound::Reported(a)
                }
                Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "run_agent".into(), reason: format!("the rework agent was cancelled: {e}") }),
                Err(e) => {
                    let (why, cause) = agent_activity_failure(&e, true, *round);
                    StoppedRound::NoReport { why, cause }
                }
            };
            return match Self::continue_round(ctx, input, repo, stopped, &spec, *round, true, token_ids, false, infra_retry, round_queue).await? {
                RoundEnd::Agent { out, round: last } => {
                    *round = last;
                    Ok(ReworkEnd::Ran(Some(out)))
                }
                RoundEnd::Closed(done) => Ok(ReworkEnd::Closed(done)),
                RoundEnd::Unreported { why } => Self::close_canceled(ctx, input, &input.run_dir, why, Vec::new(), token_ids.clone()).await.map(ReworkEnd::Closed),
            };
        }
        let older = true;
        let out = match agent_result {
            Ok(a) => a,
            Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "run_agent".into(), reason: format!("the rework agent was cancelled: {e}") }),
            Err(e) => {
                let why = if activity_timed_out(&e) {
                    format!("the rework agent timed out (round {round}); no automatic retry")
                } else {
                    format!("the rework agent failed (round {round}): {}", activity_message(&e))
                };
                let cause = activity_failure_cause(&e);
                return match Self::continue_round(ctx, input, repo, StoppedRound::NoReport { why, cause }, &spec, *round, true, token_ids, older, false, round_queue).await? {
                    RoundEnd::Unreported { .. } => Ok(ReworkEnd::Ran(None)),
                    RoundEnd::Agent { out, round: last } => {
                        *round = last;
                        Ok(ReworkEnd::Ran(Some(out)))
                    }
                    RoundEnd::Closed(done) => Ok(ReworkEnd::Closed(done)),
                };
            }
        };
        token_ids.push(out.token_id.clone());
        let out = match Self::continue_after_budget(ctx, input, repo, out, &spec, *round, true, token_ids).await? {
            BudgetResume::Agent { out, round: last } => {
                *round = last;
                out
            }
            BudgetResume::Closed(done) => return Ok(ReworkEnd::Closed(done)),
            BudgetResume::Unreported { why } => return Self::close_canceled(ctx, input, &input.run_dir, why, Vec::new(), token_ids.clone()).await.map(ReworkEnd::Closed),
        };
        if out.status != "done" {
            return match Self::continue_round(ctx, input, repo, StoppedRound::Reported(out), &spec, *round, true, token_ids, older, false, round_queue).await? {
                RoundEnd::Agent { out, round: last } => {
                    *round = last;
                    Ok(ReworkEnd::Ran(Some(out)))
                }
                RoundEnd::Closed(done) => Ok(ReworkEnd::Closed(done)),
                RoundEnd::Unreported { why } => Self::close_canceled(ctx, input, &input.run_dir, why, Vec::new(), token_ids.clone()).await.map(ReworkEnd::Closed),
            };
        }
        Ok(ReworkEnd::Ran(Some(out)))
    }

    async fn run_verifications(
        ctx: &mut WorkflowContext<Self>,
        input: &TaskInput,
        task: &str,
        repo: &RepoTarget,
        changed: &BTreeMap<String, String>,
        run_dir: &str,
        reds: &mut Vec<String>,
        red_briefs: &mut Vec<String>,
        green: &mut BTreeMap<String, Value>,
    ) -> Result<(), Cancelled> {
        for r in verification_runs(input, changed, repo) {
            let item = r.id.clone();
            let vrepo = r.repo.clone();
            let repo_id = vrepo.id.clone();
            let timeout_s = r.timeout_s;
            let step = r.key.clone();
            Self::set(ctx, "verifying", &step);
            let vcommit = changed.get(&vrepo.id).cloned().unwrap_or_else(|| vrepo.base_commit.clone());
            let command = r.command.clone().unwrap_or_default();
            match ctx.execute_activity(Acts::verify, VerifyIn { task: task.to_owned(), item: item.clone(), repo: vrepo, commit: vcommit, command, tool: r.tool.clone(), workspace: input.workspace.clone(), timeout_s, runtime: r.runtime.clone(), run_dir: run_dir.to_owned() }, gate_options_for(timeout_s)).await {
                Ok(v) => {
                    let verdict = v.receipt.get("verdict").and_then(Value::as_str).unwrap_or("red");
                    let mut receipt = v.receipt.clone();
                    if receipt.get("elapsed_s").is_none() {
                        receipt["elapsed_s"] = json!(v.elapsed_s);
                    }
                    if verdict == crate::builtin::NOT_RUN {
                        green.insert(step.clone(), receipt);
                    } else if verdict != "green" {
                        reds.push(verification_red_summary(&item, &v.receipt, timeout_s));
                        red_briefs.push(verification_red_brief(&item, &repo_id, &v.receipt, timeout_s));
                    } else {
                        green.insert(step.clone(), receipt);
                    }
                }
                Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: step, reason: format!("verify:{item} was cancelled: {e}") }),
                Err(e) => {
                    let why = format!("no receipt ({})", activity_message(&e));
                    reds.push(format!("{item}: {why}"));
                    red_briefs.push(format!("{item} (repository {repo_id}): verdict red — {why}"));
                }
            }
        }
        Ok(())
    }

    pub(crate) async fn preserve_wip(ctx: &mut WorkflowContext<Self>, input: &TaskInput, status: &str, summary: &str, report: &Value, agent_activity: Option<i64>) -> Result<(), Cancelled> {
        let out = ctx.execute_activity(
            Acts::preserve_wip,
            PreserveWipIn { task: input.task.clone(), repos: input.repos.clone(), run_dir: input.run_dir.clone(), status: status.to_owned(), summary: summary.to_owned(), report: report.clone(), agent_activity },
            quick_options(),
        ).await;
        match out {
            Ok(o) => {
                if !o.errors.is_empty() {
                    eprintln!("[quickdev] task {}: could not keep uncommitted work in {}; the worktree is left intact", input.task, o.errors.join("; "));
                }
                Ok(())
            }
            Err(ActivityExecutionError::Cancelled(e)) => Err(Cancelled { during: "preserve_wip".into(), reason: format!("preserve_wip was cancelled: {e}") }),
            Err(e) => {
                eprintln!("[quickdev] task {}: preserve_wip failed ({}); the worktree is left intact", input.task, activity_message(&e));
                Ok(())
            }
        }
    }

    fn begin_wait(ctx: &mut WorkflowContext<Self>, approval_activity: i64, wait: Wait, reason: &str) {
        let cause = cause_word_of_reason(reason);
        ctx.state_mut(|s| { s.approval_activity = approval_activity; s.decision = None; });
        Self::set(ctx, "awaiting_ruling", reason);
        ctx.state_mut(|s| {
            s.wait_kind = Some(wait.kind);
            s.cause = cause;
        });
    }

    async fn await_decision(ctx: &mut WorkflowContext<Self>, wait: Wait, what: &str) -> Result<Decision, Cancelled> {
        let mut latch = QuickdevLatch { ctx };
        await_decision_on(&mut latch, wait, what).await
    }

    async fn await_landing_turn(ctx: &mut WorkflowContext<Self>, task: &str) -> Result<bool, Cancelled> {
        let (state, detail) = ctx.state(|s| (s.state, s.detail.clone()));
        let mut waited = false;
        loop {
            let read = ctx.execute_activity(Acts::merge_ticket_wait, MergeTicketWaitIn { task: task.to_owned() }, quick_options()).await;
            let waiting = match read {
                Ok(waiting) => waiting,
                Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "land".into(), reason: format!("waiting for the landing branch's merge ticket was cancelled: {e}") }),
                Err(e) => {
                    eprintln!("[quickdev] task {task}: cannot say whether a merge ticket holds the landing's branch ({}); the landing goes on", activity_message(&e));
                    None
                }
            };
            let Some(waiting) = waiting else {
                if waited {
                    Self::set(ctx, state, &detail);
                }
                return Ok(waited);
            };
            Self::set_slot(ctx, "queued", &waiting.reason);
            waited = true;
            match ctx.timer(Duration::from_secs(MERGE_TICKET_WAIT_POLL_S)).await {
                TimerResult::Fired => {}
                TimerResult::Cancelled => return Err(Cancelled { during: "land".into(), reason: "cancelled while the landing waited for the branch's merge ticket".to_owned() }),
            }
        }
    }

    pub(crate) async fn wait_agent_ruling(ctx: &mut WorkflowContext<Self>, input: &TaskInput, run_dir: &str, reason: String, token_ids: Vec<String>, wait: Wait) -> Result<WaitEnd, Cancelled> {
        let required = ctx.execute_activity(
            Acts::approval_required,
            ApprovalRequiredIn { task: input.task.clone(), repos: input.repos.clone(), verifications: Vec::new(), reason: Some(reason.clone()), rebased_onto: None },
            quick_options(),
        ).await;
        let approval_activity = match required {
            Ok(r) => r.activity_id,
            Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "approval".into(), reason: format!("cancelled while recording the agent ruling: {e}") }),
            Err(e) => {
                eprintln!("[quickdev] task {}: cannot open the agent ruling row: {}", input.task, activity_message(&e));
                0
            }
        };
        Self::begin_wait(ctx, approval_activity, wait, &reason);
        let decision = Self::await_decision(ctx, wait, "an agent report waited for a ruling").await?;
        if approval_activity > 0 {
            let _ = ctx.execute_activity(Acts::approval_decided, ApprovalDecidedIn { task: input.task.clone(), decision: decision.clone(), activity_id: approval_activity }, quick_options()).await;
        }
        if decision.decision == "reject" {
            let why = decision.reason.unwrap_or_default();
            let why = if why.trim().is_empty() { "rejected by the reviewer (no reason given)".to_owned() } else { why };
            return Self::close_canceled(ctx, input, run_dir, why, Vec::new(), token_ids).await.map(WaitEnd::Closed);
        }
        Self::set(ctx, "running", if decision.decision == "continue" { "continuing the stopped round" } else { "agent report approved; continuing" });
        Ok(WaitEnd::Taken(decision))
    }

    pub(crate) async fn round_interrupted(ctx: &mut WorkflowContext<Self>, input: &TaskInput, kind: &str, round: i64, why: &str, cause: RoundCause) -> Result<i64, Cancelled> {
        let out = ctx
            .execute_activity(
                Acts::round_interrupted,
                InterruptedIn { task: input.task.clone(), kind: kind.to_owned(), round, reason: why.to_owned(), cause: cause.as_str().to_owned() },
                quick_options(),
            )
            .await;
        match out {
            Ok(o) => Ok(o.count),
            Err(ActivityExecutionError::Cancelled(e)) => Err(Cancelled { during: "round_interrupted".into(), reason: format!("recording the interrupted round was cancelled: {e}") }),
            Err(e) => {
                eprintln!("[quickdev] task {}: cannot record the interrupted {} round: {}; the task waits for a person", input.task, kind, activity_message(&e));
                Ok(INTERRUPT_LIMIT)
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
                eprintln!("[quickdev] task {}: cannot record the rebase conflict: {}; the task waits for a person", input.task, activity_message(&e));
                Ok(RebaseConflictOut { used: INTERRUPT_LIMIT, limit: INTERRUPT_LIMIT, activity_id: None })
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn wait_again(
        ctx: &mut WorkflowContext<Self>,
        input: &TaskInput,
        green: &BTreeMap<String, Value>,
        changed: &BTreeMap<String, String>,
        run_dir: &str,
        reason: String,
        rebased_onto: Option<String>,
        landed: Vec<(String, String)>,
        token_ids: Vec<String>,
        wait: Wait,
    ) -> Result<WaitEnd, Cancelled> {
        let verifications = approval_verifications(input, changed, green);
        let required = ctx.execute_activity(Acts::approval_required, ApprovalRequiredIn { task: input.task.clone(), repos: input.repos.clone(), verifications, reason: Some(reason.clone()), rebased_onto: rebased_onto.clone() }, quick_options()).await;
        let approval_activity = match required {
            Ok(r) => r.activity_id,
            Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "approval".into(), reason: format!("cancelled while recording the approval wait: {e}") }),
            Err(e) => {
                eprintln!("[quickdev] task {}: cannot open the approval row for the retry: {}", input.task, activity_message(&e));
                0
            }
        };
        Self::begin_wait(ctx, approval_activity, wait, &reason);
        let decision = Self::await_decision(ctx, wait, "waiting for approval").await?;
        if approval_activity > 0 {
            let _ = ctx.execute_activity(Acts::approval_decided, ApprovalDecidedIn { task: input.task.clone(), decision: decision.clone(), activity_id: approval_activity }, quick_options()).await;
        }
        if decision.decision == "reject" {
            let why = decision.reason.unwrap_or_default();
            let why = if why.trim().is_empty() { "rejected by the reviewer (no reason given)".to_owned() } else { why };
            return Self::close_canceled(ctx, input, run_dir, why, landed, token_ids).await.map(WaitEnd::Closed);
        }
        if decision.decision == "continue" {
            Self::set(ctx, "rework", "one more rework round");
        } else {
            match wait.kind {
                WaitKind::Approval => Self::set(ctx, "landed", "approved; landing again"),
                WaitKind::Rework => Self::set(ctx, "rework", "one more rework round"),
                WaitKind::Round => Self::set(ctx, "running", "continuing the stopped round"),
                WaitKind::Rebase => Self::set(ctx, "rework", "resolving the rebase conflict"),
            }
        }
        Ok(WaitEnd::Taken(decision))
    }

    fn pr_track_options() -> ActivityOptions {
        ActivityOptions::with_start_to_close_timeout(Duration::from_secs(900))
            .retry_policy(RetryPolicy::builder().maximum_attempts(1).build())
            .build()
    }

    async fn run_pr_agent_round(ctx: &mut WorkflowContext<Self>, input: &TaskInput, prompt: String, round_no: i64, token_ids: &mut Vec<String>) -> Result<(), Cancelled> {
        let round_slots = ctx.patched(PATCH_ROUND_SLOTS);
        Self::await_round_slot(ctx, &input.task, round_no, true, round_slots).await?;
        Self::set(ctx, "rework", &format!("PR rework round {round_no}"));
        let repo = input.repos.first().cloned().ok_or_else(|| Cancelled { during: "run_agent".into(), reason: "no repository declared for PR task".to_owned() })?;
        Self::begin_round(ctx);
        let agent_result = ctx.execute_activity(Acts::run_agent, AgentIn { github_auth: None,
            task: input.task.clone(),
            project: input.project.clone(),
            repo,
            repos: input.repos.clone(),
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
        match ctx.execute_activity(Acts::slot_release, SlotReleaseIn { task: input.task.clone() }, quick_options()).await {
            Ok(()) => {}
            Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "slot_release".into(), reason: format!("releasing PR rework slot was cancelled: {e}") }),
            Err(_) => {}
        }
        match agent_result {
            Ok(a) => token_ids.push(a.token_id.clone()),
            Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "run_agent".into(), reason: format!("PR rework agent was cancelled: {e}") }),
            Err(_) => {}
        }
        Ok(())
    }

    async fn run_pr_after_round(ctx: &mut WorkflowContext<Self>, input: &TaskInput) -> Result<crate::pr_events::PrSyncOut, Cancelled> {
        ctx.execute_activity(Acts::pr_after_round, crate::pr_events::PrAfterRoundIn { task: input.task.clone(), owner_kind: crate::pr_events::default_owner_kind() }, Self::pr_track_options())
            .await
            .map_err(|e| Cancelled { during: "pr_after_round".into(), reason: format!("syncing PR branches after round failed: {e}") })
    }

    async fn run_pr_round_with_sync(ctx: &mut WorkflowContext<Self>, input: &TaskInput, prompt: String, round_no: i64, token_ids: &mut Vec<String>) -> Result<(), Cancelled> {
        Self::run_pr_agent_round(ctx, input, prompt, round_no, token_ids).await?;
        let sync = Self::run_pr_after_round(ctx, input).await?;
        if !sync.non_fast_forward.is_empty() && !sync.nff_prompt.is_empty() {
            Self::run_pr_agent_round(ctx, input, sync.nff_prompt, round_no + 1, token_ids).await?;
            let _ = Self::run_pr_after_round(ctx, input).await?;
        }
        Ok(())
    }

    async fn wait_pr_signal(ctx: &mut WorkflowContext<Self>, secs: u64) -> Result<Option<Decision>, Cancelled> {
        let timer = Box::pin(ctx.timer(Duration::from_secs(secs)));
        let cond = Box::pin(ctx.wait_condition(|s: &Quickdev| s.decision.is_some()));
        let outcome = futures::future::select(timer, cond).await;
        let which: u8 = match outcome {
            futures::future::Either::Left((TimerResult::Fired, _)) => 0,
            futures::future::Either::Left(_) => 1,
            futures::future::Either::Right((Ok(()), _)) => 2,
            futures::future::Either::Right((Err(_), _)) => 1,
        };
        if which == 1 {
            return Err(Cancelled { during: "pr_track".into(), reason: "cancelled while waiting on PR delivery".into() });
        }
        if which == 0 {
            return Ok(None);
        }
        Ok(ctx.state_mut(|s| s.decision.take()))
    }

    async fn track_prs(ctx: &mut WorkflowContext<Self>, input: &TaskInput, token_ids: Vec<String>) -> Result<RunResult, Cancelled> {
        let published = ctx
            .execute_activity(Acts::pr_publish, crate::pr_tracking::PrPublishIn { task: input.task.clone() }, quick_options())
            .await
            .map_err(|e| Cancelled { during: "pr_publish".into(), reason: format!("opening pull requests failed: {e}") })?;
        if !published.enabled {
            return Self::close_canceled(ctx, input, &input.run_dir, "not a task-pr delivery task".to_owned(), Vec::new(), token_ids).await;
        }
        let _ = ctx.execute_activity(Acts::slot_release, SlotReleaseIn { task: input.task.clone() }, quick_options()).await;
        Self::set(ctx, "awaiting_ruling", &published.detail);
        ctx.state_mut(|s| s.wait_kind = Some(WaitKind::Round));

        let mut token_ids = token_ids;
        let mut round_no: i64 = 1;
        'track: loop {
            let step = ctx.execute_activity(Acts::pr_track_step, crate::pr_events::PrTrackStepIn { task: input.task.clone(), round: round_no, owner_kind: crate::pr_events::default_owner_kind() }, Self::pr_track_options()).await;
            let step = match step {
                Ok(s) => s,
                Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: "pr_poll".into(), reason: format!("PR tracking poll was cancelled: {e}") }),
                Err(_) => {
                    Self::set(ctx, "awaiting_ruling", "PR poll failed; waiting to retry");
                    ctx.state_mut(|s| s.wait_kind = Some(WaitKind::Round));
                    if let Some(d) = Self::wait_pr_signal(ctx, crate::pr_tracking::PR_POLL_INTERVAL_S).await? {
                        match d.decision.as_str() {
                            "reject" => return Self::close_canceled(ctx, input, &input.run_dir, d.reason.unwrap_or_else(|| "rejected while tracking PRs".to_owned()), Vec::new(), token_ids).await,
                            "continue" => {
                                let prompt = Self::run_pr_manual_resume(ctx, input, d.reason, round_no).await?;
                                Self::run_pr_round_with_sync(ctx, input, prompt, round_no, &mut token_ids).await?;
                                round_no += 1;
                                continue 'track;
                            }
                            _ => {}
                        }
                    }
                    continue 'track;
                }
            };
            Self::set(ctx, "awaiting_ruling", &step.detail);
            ctx.state_mut(|s| s.wait_kind = Some(WaitKind::Round));
            if step.all_merged || step.action == "close" {
                if ctx.patched("pr-remote-branch-cleanup") {
                    let clean = ctx.execute_activity(Acts::pr_cleanup_remote, crate::pr_batch::RemoteCleanupIn { task: input.task.clone(), owner_kind: crate::pr_events::default_owner_kind() }, Self::pr_track_options()).await;
                    if let Ok(out) = clean {
                        for w in out.warnings {
                            eprintln!("[quickdev] task {}: {w}", input.task);
                        }
                    }
                }
                Self::set(ctx, "closed", "all pull requests merged");
                let close = ctx
                    .execute_activity(
                        Acts::close,
                        CloseIn {
                            task: input.task.clone(),
                            project: input.project.clone(),
                            workspace: input.workspace.clone(),
                            title: input.title.clone(),
                            desc: input.desc.clone(),
                            spec_files: input.spec_files.clone(),
                            close_state: "completed".into(),
                            reason: Some("delivered via GitHub pull requests".to_owned()),
                            landed: step.landed_pairs.clone(),
                            history: input.history.clone(),
                            token_ids: token_ids.clone(),
                            rounds: 1,
                            no_checks: false,
                            actor: None,
                            review_note: input.review_note.clone(),
                        },
                        quick_options(),
                    )
                    .await;
                return match close {
                    Ok(c) => Ok(RunResult { close_state: c.close_state, reason: c.reason, landed: step.landed_pairs, history_error: c.history_error }),
                    Err(ActivityExecutionError::Cancelled(e)) => Err(Cancelled { during: "close".into(), reason: format!("close was cancelled: {e}") }),
                    Err(e) => Err(Cancelled { during: "close".into(), reason: format!("closing after all PRs merged failed: {e}") }),
                };
            }
            if step.action == "rework" && !step.prompt.is_empty() {
                Self::run_pr_round_with_sync(ctx, input, step.prompt.clone(), round_no, &mut token_ids).await?;
                round_no += 1;
                continue 'track;
            }

            let wait_secs = if step.paused_closed { 120 } else { crate::pr_tracking::PR_POLL_INTERVAL_S };
            loop {
                Self::set(ctx, "awaiting_ruling", &step.detail);
                ctx.state_mut(|s| s.wait_kind = Some(WaitKind::Round));
                let Some(d) = Self::wait_pr_signal(ctx, wait_secs).await? else { break };
                match d.decision.as_str() {
                    "continue" => {
                        let prompt = Self::run_pr_manual_resume(ctx, input, d.reason, round_no).await?;
                        Self::run_pr_round_with_sync(ctx, input, prompt, round_no, &mut token_ids).await?;
                        round_no += 1;
                        continue 'track;
                    }
                    "reject" => {
                        return Self::close_canceled(ctx, input, &input.run_dir, d.reason.unwrap_or_else(|| "rejected while tracking PRs".to_owned()), Vec::new(), token_ids).await;
                    }
                    _ => continue,
                }
            }
        }
    }

    async fn run_pr_manual_resume(ctx: &mut WorkflowContext<Self>, input: &TaskInput, instruction: Option<String>, round_no: i64) -> Result<String, Cancelled> {
        let out = ctx.execute_activity(Acts::pr_resume, crate::pr_events::PrResumeIn { task: input.task.clone(), round: round_no, instruction, owner_kind: crate::pr_events::default_owner_kind() }, Self::pr_track_options())
            .await
            .map_err(|e| Cancelled { during: "pr_resume".into(), reason: format!("manual PR continue failed: {e}") })?;
        Ok(out.prompt)
    }

    pub(crate) async fn close_canceled(ctx: &mut WorkflowContext<Self>, input: &TaskInput, run_dir: &str, reason: String, _landed: Vec<(String, String)>, token_ids: Vec<String>) -> Result<RunResult, Cancelled> {
        let _ = run_dir;
        Self::set(ctx, "closed", "closing as canceled");
        let close = ctx
            .execute_activity(
                Acts::close,
                CloseIn { task: input.task.clone(), project: input.project.clone(), workspace: input.workspace.clone(), title: input.title.clone(), desc: input.desc.clone(), spec_files: input.spec_files.clone(), close_state: "canceled".into(), reason: Some(reason.clone()), landed: Vec::new(), history: input.history.clone(), token_ids, rounds: 1, no_checks: false, actor: None, review_note: input.review_note.clone() },
                quick_options(),
            )
            .await;
        match close {
            Ok(_) => Ok(RunResult { close_state: "canceled".into(), reason: Some(reason), landed: Vec::new(), history_error: None }),
            Err(ActivityExecutionError::Cancelled(e)) => Err(Cancelled { during: "close".into(), reason: format!("close was cancelled: {e}") }),
            Err(e) => Err(Cancelled { during: "close".into(), reason: format!("close after a failure failed too: {e}; the task stays open until reconciliation") }),
        }
    }
}
