use super::*;

enum ReviewBackoffEnd {
    Done,
    Stopped,
    Cancelled,
}

#[activities]
impl Acts {
    #[activity]
    pub async fn run_agent(self: Arc<Self>, ctx: ActivityContext, input: AgentIn) -> Result<AgentOut, ActivityError> {
        let c = &self.c;
        let mut input = input;
        if input.github_auth.is_none() && input.role != "reviewer" {
            if let Ok(Some(t)) = c.store.task(&input.task) {
                input.github_auth = crate::pr_tracking::github_auth_for_task_round(&c.store, &c.data_dir, &input.project, Some(&input.task), t.owner.as_deref(), Path::new(&input.repo.worktree));
            }
        }
        let worktrees: Vec<PathBuf> = input.repos.iter().map(|repo| PathBuf::from(&repo.worktree)).collect();
        input.build_cache = Some(crate::build_cache::detect(&c.data_dir, crate::build_cache::target_basedirs(&worktrees)));
        let task_repos: Vec<String> = input.repos.iter().map(|r| r.id.clone()).chain(std::iter::once(input.repo.id.clone())).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
        let workspace = c.store.blocking().project(&input.project).await.ok().flatten().map(|p| PathBuf::from(p.workspace));
        input.checks_summary = Some(crate::checks::summary_at(workspace.as_deref(), &task_repos));
        let task = input.task.clone();
        let run_dir = PathBuf::from(&input.run_dir);
        std::fs::create_dir_all(&run_dir)?;
        let round = if input.round > 0 { input.round } else { 1 };
        let previous = c.store.blocking().last_activity_of_kind(&task, "agent").await.ok().flatten();
        let act = c.store.blocking().start_activity(&task, "agent", Some(round)).await?;
        c.events.push(&task, "activity", json!({"kind": "agent", "status": "started", "activity_id": act, "round": round, "rework": input.rework}));
        let (heartbeat, _heartbeat_task) = crate::agent_runtime::start_heartbeat(ctx.clone());

        let issued = match Acts::issue_round_token(c, &task, &input.project).await {
            Ok(i) => i,
            Err(e) => { eprintln!("[run_agent] token issue failed: {e:?}"); c.store.blocking().finish_activity(act, 0.0, "error", None, None).await?; return Err(ActivityError::from(e)); }
        };
        let lease = Acts::round_lease(c, act, "agent", &issued).await;
        c.store.blocking().set_activity_tokens(act, &Acts::tokens_named(&lease.ids()), None).await?;
        let catalog = c.gateway.catalog_with_token(&issued.token).await.ok();
        let choice = crate::fallback::choose(
            input.model.as_deref().unwrap_or(""),
            &input.fallback,
            catalog.as_deref(),
            &crate::fallback::marks(),
            crate::fallback::now_epoch(),
        );
        input.model = Some(choice.model.clone());
        input.declared_model = choice.declared.clone();
        let switch = crate::fallback::switch_of("developer", round, &choice, previous.as_ref());
        eprintln!("[run_agent] {} token issued, starting in-process agent on {} in {}", task, choice.model, input.repo.worktree);
        let t0 = Instant::now();
        let round_started_ms = chrono::Utc::now().timestamp_millis();
        let agent_ctx = crate::agent_runtime::ctx(c);
        let repo_tool = crate::repo_open::tool(c.store.clone(), task.clone());
        let round_out = match crate::task_agent::run_round_with_tools(&agent_ctx, &input, lease.clone(), round, Some(&heartbeat), move |_jobs| vec![repo_tool]).await {
            Ok(r) => r,
            Err(e) => {
                let _ = Acts::revoke_round_tokens(c, &lease.ids()).await;
                finish(c, act, t0, "error", None, None, &task, "activity", json!({"kind": "agent", "status": "error", "error": e.to_string(), "round": round, "rework": input.rework})).await?;
                Acts::announce_cap(c, &task).await;
                return Err(ActivityError::from(e));
            }
        };
        let token_ids = lease.ids();
        let mut tokens = Acts::round_tokens(c, RoundUsageIn { task: &task, role: crate::roles::TASK_ROLE, round, token_ids: &token_ids, transcript: &round_out.transcript, since_ms: round_started_ms }).await;
        let turns = Some(round_out.turns);
        let revoked = Acts::revoke_round_tokens(c, &token_ids).await;
        tokens["revoked_after_agent"] = json!(revoked);
        name_waits(&mut tokens, &round_out.waits);
        let status = round_out.status.clone();
        let commit = round_out.commit.clone();
        let report = round_out.report.clone();
        let session = round_out.session.clone();
        let mut usage = json!({
            "input_tokens": tokens["input"], "output_tokens": tokens["output"],
            "cached_tokens": tokens["cached"], "turns": turns,
            "wall_s": (t0.elapsed().as_secs_f64() * 100.0).round() / 100.0,
        });
        if let Some(fields) = round_out.waits.fields() {
            usage["wait_s"] = fields["wait_s"].clone();
        }
        let out = json!({ "status": status, "commit": commit, "report": report, "usage": usage, "session": session });
        std::fs::write(run_dir.join("run_agent.stdout.json"), serde_json::to_vec(&out)?)?;
        if status != "done" {
            if let Some(reason) = report.get("error").and_then(Value::as_str).or_else(|| report.get("summary").and_then(Value::as_str)) {
                c.store.blocking().set_activity_reason(act, Some(reason)).await?;
            }
        }
        finish(c, act, t0, &status, Some(&tokens), turns, &task, "activity", json!({"kind": "agent", "status": status, "commit": commit, "tokens": tokens, "round": round, "rework": input.rework})).await?;
        Acts::announce_cap(c, &task).await;
        let recorded_model = crate::sessions::recorded_model(
            input.model.as_deref().unwrap_or(""),
            crate::sessions::fake_model_url().is_some(),
        );
        let mut result = json!({
            "status": status, "commit": commit, "report": report, "session": session,
            "transcript": round_out.transcript.to_string_lossy(), "model": recorded_model,
            "model_route": choice.model, "declared_model": choice.declared,
            "round": round, "rework": input.rework,
            "build_cache": serde_json::to_value(input.build_cache.as_ref()).unwrap_or(Value::Null),
        });
        if let Some(switch) = &switch {
            result["switch"] = json!(switch);
        }
        if status != "done" {
            let cause = crate::types::stop_cause(&status, &report);
            result["cause"] = json!(cause.class);
            result["reset_at"] = json!(cause.reset_at);
            result["quota"] = json!(cause.quota);
            if cause.quota {
                crate::fallback::mark(&choice.model, crate::fallback::PROVIDER_QUOTA, cause.reset_at.as_deref());
            }
        }
        c.store.blocking().set_activity_result(act, &result).await?;
        Ok(AgentOut { status, commit, report, session, token_id: issued.id, activity_id: act, round, rework: input.rework })
    }

    #[activity]
    pub async fn preserve_wip(self: Arc<Self>, _ctx: ActivityContext, input: PreserveWipIn) -> Result<PreserveWipOut, ActivityError> {
        let c = &self.c;
        let task = input.task.clone();
        let act = c.store.blocking().start_activity(&task, "preserve_wip", Some(1)).await?;
        c.events.push(&task, "activity", json!({"kind": "preserve_wip", "status": "started", "activity_id": act}));
        let t0 = Instant::now();
        let run_dir = PathBuf::from(&input.run_dir);
        std::fs::create_dir_all(&run_dir)?;
        let patch = run_dir.join("agent-wip.patch");
        let branch = format!("sandbar/{}", task);
        let actual = { let store = c.store.clone(); let task = task.clone(); store.blocking().run(move |store| task_repo_targets(store, &task)).await.ok().and_then(|r| r.ok()).unwrap_or_default() };
        let repos = if actual.is_empty() { input.repos.clone() } else { actual };
        let mut kept = Vec::new();
        let mut errors = Vec::new();
        for r in &repos {
            match crate::worktrees::keep_uncommitted(Path::new(&r.worktree), &branch, &input.status, &input.summary, &patch) {
                Ok(Some(k)) => kept.push(WipKept { repo: r.id.clone(), branch: k.branch, commit: k.commit, patch: k.patch, note: k.note }),
                Ok(None) => {}
                Err(e) => errors.push(format!("{}: {e}", r.id)),
            }
        }
        if !kept.is_empty() {
            if let Some(t) = c.store.blocking().task(&task).await? {
                let mut wts = t.worktrees.as_array().cloned().unwrap_or_default();
                for k in &kept {
                    if let Some(w) = wts.iter_mut().find(|w| w.get("repo").and_then(Value::as_str) == Some(k.repo.as_str())) {
                        w["wip_branch"] = json!(k.branch);
                        if let Some(commit) = &k.commit {
                            w["wip_commit"] = json!(commit);
                        }
                        if let Some(patch) = &k.patch {
                            w["wip_patch"] = json!(patch);
                        }
                        if let Some(note) = &k.note {
                            w["wip_note"] = json!(note);
                        }
                    }
                }
                c.store.blocking().set_worktrees(&task, &wts).await?;
            }
            let agent_activity = match input.agent_activity {
                Some(id) => Some(id),
                None => c.store.blocking().last_activity_of_kind(&task, "agent").await.ok().flatten().map(|a| a.id),
            };
            if let Some(aid) = agent_activity {
                if let Some(row) = c.store.blocking().activity(aid).await? {
                    let mut result = row.result.filter(|v| v.is_object()).unwrap_or_else(|| json!({}));
                    result["report"] = input.report.clone();
                    result["wip"] = serde_json::to_value(&kept).unwrap_or(Value::Null);
                    if let Some(p) = kept.iter().find_map(|k| k.patch.as_deref()) {
                        result["wip_patch"] = json!(p);
                    }
                    c.store.blocking().set_activity_result(aid, &result).await?;
                }
            }
        }
        let out = PreserveWipOut { kept, errors };
        let status = if !out.errors.is_empty() { "error" } else if out.kept.is_empty() { "clean" } else { "kept" };
        finish(c, act, t0, status, None, None, &task, "activity", json!({"kind": "preserve_wip", "status": status, "kept": out.kept.clone(), "errors": out.errors.clone()})).await?;
        Ok(out)
    }

    #[activity]
    pub async fn round_slot(self: Arc<Self>, _ctx: ActivityContext, input: RoundSlotIn) -> Result<RoundSlotOut, ActivityError> {
        let store = self.c.store.clone();
        let configs = store.blocking().run(move |store| crate::subscriptions::configs_for(store)).await?;
        let sink = ActivitySlotSink { store: self.c.store.clone(), data_dir: self.c.data_dir.clone() };
        let slot = crate::subscriptions::check_round_slot(&self.c.store, &configs, &input.task, input.round, &sink).await?;
        if slot.started && slot.waited {
            self.c.events.push(&input.task, "activity", json!({"kind": "slot", "status": "started", "round": input.round, "running": slot.running, "max": slot.max}));
        }
        Ok(slot)
    }

    #[activity]
    pub async fn round_slot_wait(self: Arc<Self>, ctx: ActivityContext, input: RoundSlotIn) -> Result<RoundSlotOut, ActivityError> {
        let sink = ActivitySlotSink { store: self.c.store.clone(), data_dir: self.c.data_dir.clone() };
        let mut host = crate::activities::slot_wait::ActivitySlotWait::new(&ctx, &self.c.store, &sink, &input.task, input.round);
        let slot = match crate::activities::slot_wait::wait_for_slot(&mut host, crate::activities::slot_wait::SLOT_WAIT_PACING).await {
            Ok(slot) => slot,
            Err(crate::activities::slot_wait::SlotWaitEnd::Cancelled) => return Err(ActivityError::cancelled()),
            Err(crate::activities::slot_wait::SlotWaitEnd::Gone(task)) => {
                return Err(ActivityError::application(
                    ApplicationFailure::builder(anyhow::anyhow!("task {task} is gone or closed, so there is no slot left to wait for"))
                        .type_name(crate::activities::slot_wait::SLOT_WAIT_REFUSED.to_owned())
                        .non_retryable(true)
                        .build(),
                ))
            }
            Err(crate::activities::slot_wait::SlotWaitEnd::Failed(e)) => return Err(ActivityError::from(e)),
        };
        if slot.started && slot.waited {
            self.c.events.push(&input.task, "activity", json!({"kind": "slot", "status": "started", "round": input.round, "running": slot.running, "max": slot.max}));
        }
        Ok(slot)
    }

    #[activity]
    pub async fn slot_queue(self: Arc<Self>, _ctx: ActivityContext, input: SlotQueueIn) -> Result<Option<String>, ActivityError> {
        Ok(self.c.store.blocking().open_slot_reason(&input.task).await?)
    }

    #[activity]
    pub async fn slot_release(self: Arc<Self>, _ctx: ActivityContext, input: SlotReleaseIn) -> Result<(), ActivityError> {
        Ok(self.c.store.blocking().close_round_slots(&input.task, "released").await?)
    }

    #[activity]
    pub async fn round_interrupted(self: Arc<Self>, _ctx: ActivityContext, input: InterruptedIn) -> Result<InterruptedOut, ActivityError> {
        let c = &self.c;
        let kind = if input.kind == "review" { "review" } else { "agent" };
        let row = c.store.blocking().last_activity_of_round(&input.task, kind, input.round).await?;
        let (count, counted) = c.store.blocking().mark_round_interrupted(&input.task, kind, input.round, &input.reason, &input.cause, INTERRUPT_LIMIT, true, "workflow").await?;
        if count >= INTERRUPT_LIMIT && input.cause == RoundCause::Infrastructure.as_str() {
            if let Some(model) = row.as_ref().and_then(crate::fallback::route_of) {
                crate::fallback::mark(model, crate::fallback::INFRASTRUCTURE, None);
            }
        }
        if counted {
            let mut change = json!({"kind": kind, "status": "interrupted", "round": input.round, "cause": input.cause, "reason": input.reason, "count": count, "limit": INTERRUPT_LIMIT});
            if let Some(r) = &row {
                change["activity_id"] = json!(r.id);
            }
            c.events.push(&input.task, "activity", change);
        }
        Ok(InterruptedOut { count, limit: INTERRUPT_LIMIT, activity_id: row.map(|r| r.id) })
    }

    #[activity]
    pub async fn changed(self: Arc<Self>, _ctx: ActivityContext, input: ChangedIn) -> Result<ChangedOut, ActivityError> {
        let actual = { let store = self.c.store.clone(); let task = input.task.clone(); store.blocking().run(move |store| task_repo_targets(store, &task)).await.ok().and_then(|r| r.ok()).unwrap_or_default() };
        let repos = if actual.is_empty() { input.repos.clone() } else { actual };
        let (changed, trees) = changed_of(&repos)?;
        Ok(ChangedOut { changed, trees, repos })
    }

    #[activity]
    pub async fn rebase(self: Arc<Self>, _ctx: ActivityContext, input: RebaseIn) -> Result<RebaseOut, ActivityError> {
        let c = self.c.clone();
        let out = self.c.store.blocking().run(move |_| Self::rebase_step(&c, input)).await.map_err(ActivityError::from)?;
        out.map_err(ActivityError::from)
    }

    pub(crate) fn rebase_step(c: &Ctx, input: RebaseIn) -> anyhow::Result<RebaseOut> {
        let task = input.task.clone();
        let repo = input.repo.id.clone();
        if let Some(t) = c.store.task(&task)?.filter(|t| t.workflow == crate::types::MERGE_WORKFLOW_NAME) {
            let Some(source) = merge_source(&t, &repo) else { bail!("merge ticket {task} names no source branch for repository {repo}; nothing to bring up to date") };
            return Self::merge_sync_step(c, input, &source, &t);
        }
        let round = if input.round > 0 { input.round } else { 1 };
        let act = c.store.start_activity(&task, "rebase", Some(round))?;
        c.events.push(&task, "activity", json!({"kind": "rebase", "status": "started", "activity_id": act, "repo": repo}));
        let t0 = Instant::now();
        let base_branch = input.base_branch.as_deref().map(str::trim).filter(|b| !b.is_empty()).unwrap_or(&input.repo.branch).to_owned();
        let target = landing_target(&c.store, &task, &repo, &input.repo.branch);
        let round_commit = input.commit.clone();
        let mut input = input;
        input.repo.branch = target;
        let worktree_path = input.repo.worktree.clone();
        let worktree = Path::new(&worktree_path);
        let target_exists = match crate::activities::rebase::branch_exists(worktree, &input.repo.branch) {
            Ok(v) => v,
            Err(e) => return Err(rebase_failed(c, act, t0, &task, &repo, e)),
        };
        let bot = c
            .store
            .task(&task)
            .ok()
            .flatten()
            .filter(|t| lands_on_a_bot_branch(t))
            .and_then(|t| landing_branch(&t, &repo))
            .and_then(|b| crate::types::bot_name_of_branch(&b).map(str::to_owned));
        let taken = match bot.as_deref() {
            Some(bot) => match crate::activities::rebase::take_worktree(worktree, bot, &task, &round_commit) {
                Ok(t) => Some(t),
                Err(e) => return Err(rebase_failed(c, act, t0, &task, &repo, e)),
            },
            None => None,
        };
        let landing_commit = taken.as_ref().map(|t| t.worktree_commit.clone()).unwrap_or_else(|| round_commit.clone());
        let sync_branch = if target_exists { input.repo.branch.clone() } else { base_branch.clone() };
        let resolved_against = resolution_against(&c.store, &task, &repo).unwrap_or_else(|e| {
            eprintln!("[rebase] task {task}: cannot tell whether a resolution round ran for repository {repo} ({e:#}); the round's tree is treated as any other commit");
            None
        });
        let synced = match resolved_against {
            Some(onto) => crate::activities::rebase::resolve(worktree, &sync_branch, &landing_commit, &onto, Some(&task)),
            None => crate::activities::rebase::sync(worktree, &sync_branch, &landing_commit, Some(&task)),
        }
        .and_then(|r| settle_rebase(worktree, target_exists, &base_branch, &input.repo.branch, &landing_commit, taken.as_ref(), r));
        match synced {
            Ok((r, checks_stand)) => {
                let elapsed = t0.elapsed().as_secs_f64();
                c.store.finish_activity(act, elapsed, &r.outcome, None, None)?;
                c.store.set_activity_reason(act, r.reason.as_deref())?;
                let mut result = json!({
                    "repo": repo, "branch": input.repo.branch, "base_branch": base_branch, "created_branch": !target_exists, "outcome": r.outcome,
                    "old_commit": r.old_commit, "new_commit": r.new_commit, "onto": r.onto,
                    "tree": r.tree, "conflicts": r.conflicts, "reason": r.reason, "checks_stand": checks_stand,
                    "activity_id": act,
                });
                if let Some(t) = &taken {
                    for (k, v) in t.json().as_object().into_iter().flatten() {
                        result[k] = v.clone();
                    }
                }
                c.store.set_activity_result(act, &result)?;
                if rebase_records_base(&r) {
                    c.store.set_worktree_base(&task, &repo, &r.onto)?;
                }
                c.events.push(&task, "activity", result);
                Ok(RebaseOut {
                    outcome: r.outcome, repo, branch: input.repo.branch, old_commit: r.old_commit,
                    new_commit: r.new_commit, onto: r.onto, tree: r.tree, conflicts: r.conflicts,
                    reason: r.reason, round_commit: taken.as_ref().map(|t| t.round_commit.clone()), worktree_commit: taken.map(|t| t.worktree_commit),
                    checks_stand, activity_id: act,
                })
            }
            Err(e) => Err(rebase_failed(c, act, t0, &task, &repo, e)),
        }
    }

    pub(crate) fn merge_sync_step(c: &Ctx, input: RebaseIn, source: &str, t: &crate::store::TaskRow) -> anyhow::Result<RebaseOut> {
        let task = input.task.clone();
        let repo = input.repo.id.clone();
        let round = if input.round > 0 { input.round } else { 1 };
        let act = c.store.start_activity(&task, "rebase", Some(round))?;
        c.events.push(&task, "activity", json!({"kind": "rebase", "status": "started", "activity_id": act, "repo": repo, "merge": true}));
        let t0 = Instant::now();
        let worktree = Path::new(&input.repo.worktree);
        let target = input.repo.branch.clone();
        let settled = rebase::merge_sync(worktree, &target, source, rebase_from(t, &repo).as_deref(), rebase_stopped_at(t, &repo).as_deref(), &task);
        let (r, branch_moved) = match settled {
            Ok(v) => v,
            Err(e) => return Err(rebase_failed(c, act, t0, &task, &repo, e)),
        };
        let elapsed = t0.elapsed().as_secs_f64();
        c.store.finish_activity(act, elapsed, &r.outcome, None, None)?;
        c.store.set_activity_reason(act, r.reason.as_deref())?;
        let result = json!({
            "repo": repo, "branch": source, "target": target, "outcome": r.outcome, "branch_moved": branch_moved,
            "old_commit": r.old_commit, "new_commit": r.new_commit, "onto": r.onto,
            "tree": r.tree, "conflicts": r.conflicts, "reason": r.reason,
            "activity_id": act, "merge": true,
        });
        c.store.set_activity_result(act, &result)?;
        c.events.push(&task, "activity", result);
        note_merge_candidate(c, t, &repo, worktree, &r)?;
        Ok(RebaseOut {
            outcome: r.outcome, repo, branch: source.to_owned(), old_commit: r.old_commit,
            new_commit: r.new_commit, onto: r.onto, tree: r.tree, conflicts: r.conflicts,
            reason: r.reason, round_commit: None, worktree_commit: None,
            checks_stand: false, activity_id: act,
        })
    }

    #[activity]
    pub async fn rebase_conflict(self: Arc<Self>, _ctx: ActivityContext, input: InterruptedIn) -> Result<RebaseConflictOut, ActivityError> {
        let c = &self.c;
        let row = c.store.blocking().last_activity_of_round(&input.task, "rebase", input.round).await?;
        if let Some(used) = row.as_ref().and_then(|r| r.result.as_ref()).and_then(|v| v.get("rebase_budget_used")).and_then(Value::as_i64) {
            return Ok(RebaseConflictOut { used, limit: INTERRUPT_LIMIT, activity_id: row.as_ref().map(|r| r.id) });
        }
        let (used, _) = c.store.blocking().mark_round_interrupted(&input.task, "rebase", input.round, &input.reason, &input.cause, INTERRUPT_LIMIT, false, "workflow").await?;
        if used < INTERRUPT_LIMIT {
            let (count, counted) = c.store.blocking().mark_round_interrupted(&input.task, "rebase", input.round, &input.reason, &input.cause, INTERRUPT_LIMIT, true, "workflow").await?;
            if counted {
                let mut change = json!({"kind": "rebase", "status": "interrupted", "round": input.round, "cause": input.cause, "reason": input.reason, "count": count, "limit": INTERRUPT_LIMIT});
                if let Some(r) = &row {
                    change["activity_id"] = json!(r.id);
                }
                c.events.push(&input.task, "activity", change);
            }
        }
        if let Some(r) = &row {
            let mut result = c.store.blocking().activity(r.id).await?.and_then(|r| r.result).filter(|v| v.is_object()).unwrap_or_else(|| json!({}));
            result["rebase_budget_used"] = json!(used);
            c.store.blocking().set_activity_result(r.id, &result).await?;
        }
        Ok(RebaseConflictOut { used, limit: INTERRUPT_LIMIT, activity_id: row.map(|r| r.id) })
    }

    #[activity]
    pub async fn approval_required(self: Arc<Self>, _ctx: ActivityContext, input: ApprovalRequiredIn) -> Result<ApprovalRequiredOut, ActivityError> {
        let c = &self.c;
        let act = c.store.blocking().start_activity(&input.task, "approval", Some(1)).await?;
        c.store.blocking().set_activity_reason(act, input.reason.as_deref()).await?;
        let view = ApprovalView {
            required: true,
            waiting: true,
            reason: input.reason.clone(),
            rebased_onto: input.rebased_onto.clone(),
            actor: None,
            decision: None,
            waiting_for: None,
            stop: None,
            changes: changes_of(&input.repos)?,
            verifications: input.verifications.iter().map(|(id, repo, status)| json!({"id": id, "repo": repo, "status": status})).collect(),
        };
        c.events.push(&input.task, "approval-required", serde_json::to_value(&view).unwrap_or(Value::Null));
        Ok(ApprovalRequiredOut { view, activity_id: act })
    }

    #[activity]
    pub async fn approval_decided(self: Arc<Self>, _ctx: ActivityContext, input: ApprovalDecidedIn) -> Result<(), ActivityError> {
        let c = &self.c;
        let status = match input.decision.decision.as_str() {
            "approve" => "approved",
            "continue" => "continued",
            "resolve_rebase" => "continued",
            _ => "rejected",
        }
        .to_owned();
        let record = approval_record(&input.decision);
        c.store.blocking().finish_land_activity(input.activity_id, 0.0, &status, input.decision.reason.as_deref()).await?;
        c.store.blocking().set_activity_result(input.activity_id, &record).await?;
        let mut event = record;
        event["activity_id"] = json!(input.activity_id);
        c.events.push(&input.task, &status, event);
        Ok(())
    }

    #[activity]
    pub async fn bot_signing(self: Arc<Self>, _ctx: ActivityContext, input: SigningIn) -> Result<SigningOut, ActivityError> {
        let c = self.c.clone();
        let out = self.c.store.blocking().run(move |_| sign_as_owner(&c, &input)).await??;
        Ok(out)
    }

    #[activity]
    pub async fn land_only(self: Arc<Self>, ctx: ActivityContext, input: LandOnlyIn) -> Result<LandOnlyOut, ActivityError> {
        let c = &self.c;
        let task = input.task.clone();
        let clock = c.store.blocking().run(move |store| LandAttemptClock::start(store, &task, Some(1))).await??;
        c.events.push(&input.task, "activity", json!({"kind": "land", "status": "started", "activity_id": clock.id, "attempt": clock.attempt, "repo": input.repo.id, "workflow": "land-only"}));
        land_only_step(c, &clock, &input, crate::sessions::running(), land_only::TURN_WAIT, ctx.cancelled(), |w| waiting_heartbeat(&ctx, &input.task, w.words())).await
    }

    #[activity]
    pub async fn verify(self: Arc<Self>, ctx: ActivityContext, input: VerifyIn) -> Result<VerifyOut, ActivityError> {
        let c = &self.c;
        let task = input.task.clone();
        let kind = format!("verify:{}", input.item);
        let run_dir = PathBuf::from(&input.run_dir);
        std::fs::create_dir_all(&run_dir)?;
        let act = c.store.blocking().start_activity(&task, &kind, Some(1)).await?;
        c.events.push(&task, "activity", json!({"kind": kind, "status": "started", "activity_id": act}));
        if let Some(tool) = input.tool.clone() {
            return Self::verify_builtin(c, &ctx, act, input, tool).await;
        }
        let timeout_s = input.timeout_s.max(1);
        let slug_item = slug(&input.item);
        let stdout_path = run_dir.join(format!("verify_{slug_item}.stdout.log"));
        let stderr_path = run_dir.join(format!("verify_{slug_item}.stderr.log"));
        let output_path = run_dir.join(format!("verify_{slug_item}.output.log"));
        let t0 = Instant::now();
        let started_at = chrono::Utc::now().to_rfc3339();
        let pre = (|| -> anyhow::Result<(String, String)> {
            let wt = Path::new(&input.repo.worktree);
            let head = crate::project::git(wt, &["rev-parse", "HEAD"])?;
            if head != input.commit {
                bail!("HEAD {head} is not the commit under test {}", input.commit);
            }
            let dirty = crate::project::git(wt, &["status", "--porcelain", "--untracked-files=all"])?;
            if !dirty.is_empty() {
                bail!("workspace is not clean:\n{dirty}");
            }
            let tree = crate::project::git(wt, &["rev-parse", &format!("{}^{{tree}}", input.commit)])
                .with_context(|| format!("cannot resolve tree of {}", input.commit))?;
            Ok((tree, crate::project::git(wt, &["rev-parse", "HEAD"])?))
        })();
        let (tree, _head) = match pre {
            Ok(v) => v,
            Err(e) => {
                finish(c, act, t0, "error", None, None, &task, "activity", json!({"kind": kind, "status": "error", "error": e.to_string()})).await?;
                return Err(ActivityError::from(e));
            }
        };
        if !crate::host_gate::available() {
            let why = format!("{} is not available on this host, so the command cannot run in a sandbox profile; a verification that runs on the host is not run rather than run unsandboxed", sandbar_agent::sandbox::SANDBOX_EXEC);
            return Self::verify_not_run(c, &ctx, act, t0, &input, tree, &why).await.map_err(ActivityError::from);
        }
        let host_cache = Some(crate::build_cache::attach(&c.data_dir, crate::build_cache::target_basedirs(&[PathBuf::from(&input.repo.worktree)])));
        let _lease = host_cache.as_ref().filter(|c| c.wrapped()).and_then(|c| sandbar_agent::build_cache::attach_lease(c));
        let host_cache = host_cache.map(|c| sandbar_agent::build_cache::with_sharing(c));
        let env = crate::host_gate::receipt_environment(host_cache.as_ref()).await;
        let worktree = PathBuf::from(&input.repo.worktree);
        let state_root = c.data_dir.join("verifications").join(&task);
        let state_dir = state_root.join(format!("verify-{slug_item}"));
        let control_dir = state_root.join(format!("verify-{slug_item}-control"));
        let documents = UserDocumentsBeside::present(&worktree, &input.workspace);
        let runtime = match crate::host_gate::prepare(&worktree, &state_dir, &control_dir, host_cache.as_ref()) {
            Ok(r) => r,
            Err(e) => return Self::verify_not_run(c, &ctx, act, t0, &input, tree, &format!("the sandbox profile could not be prepared: {e:#}")).await.map_err(ActivityError::from),
        };
        let run_env = crate::host_gate::environment(&runtime.state_dir, host_cache.as_ref());
        let worktree = PathBuf::from(&input.repo.worktree);
        let ctx_for_beat = ctx.clone();
        let task_for_beat = task.clone();
        let heartbeat = move || {
            let (ctx, task) = (ctx_for_beat.clone(), task_for_beat.clone());
            async move {
                if let Err(e) = ctx.record_heartbeat("running").await {
                    eprintln!("[verify] task {task}: the host run's progress could not be recorded as the activity's heartbeat ({e})");
                    return false;
                }
                true
            }
        };
        let server = crate::gate::daemon_named(host_cache.as_ref());
        let activity_cancelled = CancellationToken::new();
        let watch_cancellation = {
            let (ctx, token) = (ctx.clone(), activity_cancelled.clone());
            tokio::spawn(async move {
                ctx.cancelled().await;
                token.cancel();
            })
        };
        let turn = format!("verify:{task}:{slug_item}");
        let lockfiles = crate::host_gate::lockfile_dirs(&worktree);
        let fetch_budget = std::time::Duration::from_secs(timeout_s).saturating_sub(t0.elapsed()).min(crate::host_gate::FETCH_BUDGET);
        let fetch = if lockfiles.is_empty() || fetch_budget.is_zero() {
            None
        } else {
            let fetch_log = run_dir.join(format!("verify_{slug_item}.fetch.log"));
            match crate::host_gate::fetch_locked(&lockfiles, &fetch_log, &turn, fetch_budget, crate::host_gate::PROBES, &run_env, heartbeat.clone(), activity_cancelled.clone().cancelled_owned()).await {
                Ok(fetched) => Some(fetched),
                Err(e) => {
                    watch_cancellation.abort();
                    drop(documents);
                    finish(c, act, t0, "error", None, None, &task, "activity", json!({"kind": kind, "status": "error", "error": e.to_string()})).await?;
                    return Err(ActivityError::from(e));
                }
            }
        };
        let measuring = {
            let (runtime, run_env) = (runtime.clone(), run_env.clone());
            let (heartbeat, worktree) = (heartbeat.clone(), worktree.clone());
            let command = input.command.clone();
            let turn = turn.clone();
            let (stdout_path, stderr_path) = (stdout_path.clone(), stderr_path.clone());
            crate::host_gate::run_measuring(t0, timeout_s, &server, move |left| {
                let run = crate::host_gate::HostRun {
                    worktree: worktree.clone(),
                    command: command.clone(),
                    timeout: std::time::Duration::from_secs(left.max(1)),
                    stdout_path: stdout_path.clone(),
                    stderr_path: stderr_path.clone(),
                    turn: turn.clone(),
                };
                let (heartbeat, runtime, run_env) = (heartbeat.clone(), runtime.clone(), run_env.clone());
                let (stdout_path, stderr_path) = (stdout_path.clone(), stderr_path.clone());
                let cancelled = activity_cancelled.clone().cancelled_owned();
                async move {
                    let outcome = crate::host_gate::run(run, &runtime, &run_env, heartbeat, cancelled).await?;
                    let mut output = std::fs::read_to_string(&stdout_path).unwrap_or_default();
                    let stderr = std::fs::read_to_string(&stderr_path).unwrap_or_default();
                    if !stderr.is_empty() {
                        if !output.is_empty() && !output.ends_with('\n') {
                            output.push('\n');
                        }
                        output.push_str(&stderr);
                    }
                    Ok(crate::host_gate::Measured { timed_out: outcome.timed_out, exit_code: outcome.exit_code, processes_stopped: outcome.processes_stopped, output })
                }
            })
        }
        .await;
        let measuring = match measuring {
            Ok(m) => m,
            Err(e) => {
                watch_cancellation.abort();
                drop(documents);
                finish(c, act, t0, "error", None, None, &task, "activity", json!({"kind": kind, "status": "error", "error": e.to_string()})).await?;
                return Err(ActivityError::from(e));
            }
        };
        watch_cancellation.abort();
        let crate::host_gate::Measured { timed_out, exit_code, processes_stopped, .. } = measuring.last;
        let lost_server = measuring.lost_server;
        drop(documents);
        let sandbox = json!({"profile": runtime.profile.to_string_lossy(), "permission": crate::host_gate::PERMISSION, "launcher": sandbar_agent::sandbox::SANDBOX_EXEC});
        let stdout = std::fs::read_to_string(&stdout_path).unwrap_or_default();
        let stderr = std::fs::read_to_string(&stderr_path).unwrap_or_default();
        let mut output = stdout.clone();
        if !stderr.is_empty() {
            if !output.is_empty() && !output.ends_with('\n') {
                output.push('\n');
            }
            output.push_str(&stderr);
        }
        let cache_cause = crate::builtin::cache_tempdir_cause(&output, host_cache.as_ref());
        let output = crate::gate::keep_tail_bytes(&output, crate::gate::OUTPUT_TAIL_BYTES);
        let (verdict, reds) = if timed_out {
            (crate::gate::verdict(true, None), vec![crate::gate::Red { name: "<timeout>".into(), class: "real".into() }])
        } else if exit_code == Some(0) {
            (crate::gate::verdict(false, exit_code), Vec::new())
        } else {
            (crate::gate::verdict(false, exit_code), crate::gate::parse_reds(&output))
        };
        let mut detail = crate::gate::detail(&stdout, &stderr, &reds);
        if timed_out {
            detail = format!("gate timed out after {timeout_s} s on the host in a sandbox profile (command: {})\n{detail}", input.command);
        }
        let detail = match (&verdict[..], cache_cause) {
            ("green", _) | (_, None) => detail,
            (_, Some(cause)) => format!("{detail}\n{cause}"),
        };
        let (verdict, reds, detail) = match lost_server.said() {
            Some(said) if verdict == "green" => (verdict, reds, format!("{detail}\n\n{said}")),
            Some(_) => {
                let (reds, detail) = lost_server.red_receipt(reds, &detail, &output);
                (verdict, reds, detail)
            }
            None => (verdict, reds, detail),
        };
        let missing = if reds.iter().any(|r| r.name == "<unparsed>") { crate::gate::missing_crate(&output).or_else(|| fetch.as_ref().and_then(|f| crate::gate::missing_crate(&f.text))) } else { None };
        let fetch_said = fetch.as_ref().map(|f| f.said()).unwrap_or_else(|| "No `Cargo.lock` was found in the worktree before the run, so no crate was fetched on the host.".to_owned());
        let (reds, detail) = match &missing {
            Some(name) => crate::gate::receipt_with_missing_crate(reds, &detail, name, &fetch_said),
            None => (reds, detail),
        };
        let note = match (&missing, &fetch) {
            (Some(name), _) => Some(format!("The command's build could not get `{name}`. {fetch_said}")),
            (None, Some(fetched)) if !fetched.downloaded.is_empty() => Some(fetched.said()),
            _ => None,
        };
        std::fs::write(&output_path, &detail)?;
        let reds_json: Vec<Value> = reds.iter().map(crate::gate::Red::as_json).collect();
        let red_names: Vec<String> = reds.iter().map(|r| r.name.clone()).collect();
        let measured = Self::repo_diff_for_task(&c.store, &task, &input.repo, &input.commit)?;
        let measured_base = measured.measured_base();
        let measured_range = measured.measured_range();
        let receipt = json!({
            "ticket": task,
            "activity": "run_gate",
            "started_at": started_at,
            "elapsed_s": (t0.elapsed().as_secs_f64() * 100.0).round() / 100.0,
            "verdict": verdict,
            "command": input.command,
            "exit_code": exit_code,
            "reds": reds_json,
            "tree": tree,
            "base": measured_base,
            "commit": input.commit,
            "range": measured_range,
            "env": env,
            "runtime": input.runtime,
            "permission": "workspace-write",
            "sandbox": sandbox,
            "processes_stopped": processes_stopped.clone(),
            "fetch": fetch.as_ref().map(crate::host_gate::Fetched::json).unwrap_or(Value::Null),
            "note": note,
            "detail": detail,
        });
        let mut change = json!({"kind": kind, "status": verdict, "reds": red_names, "processes_stopped": processes_stopped.clone()});
        if let Some(note) = &note {
            change["note"] = json!(note);
        }
        finish(c, act, t0, verdict, None, None, &task, "activity", change).await?;
        if verdict != "green" {
            let why = if red_names.iter().any(|n| n == crate::gate::LOST_SERVER_RED) {
                format!("verification {}: red: the build lost the shared build cache's daemon, ran once more and lost it again; the tree's own tests were not reached ({})", input.item, host_cache.as_ref().map(|c| c.socket().display().to_string()).unwrap_or_else(|| "no shared build cache was handed to this run".into()))
            } else if let Some(name) = &missing {
                format!("verification {}: red: the command's build could not get `{name}`; the receipt's note says what was fetched on the host before the run", input.item)
            } else {
                verification_reason(&input.item, &red_names, timeout_s)
            };
            c.store.blocking().set_activity_reason(act, Some(&why)).await?;
        }
        let info = ctx.info();
        c.store.blocking().set_activity_result(act, &json!({
            "verdict": verdict,
            "item": input.item,
            "repo": input.repo.id,
            "tree": receipt.get("tree").and_then(Value::as_str),
            "base": receipt.get("base").and_then(Value::as_str),
            "range": receipt.get("range").and_then(Value::as_str),
            "fingerprint": receipt.pointer("/env/fingerprint").and_then(Value::as_str),
            "runtime": input.runtime,
            "sandbox": receipt.get("sandbox").cloned().unwrap_or(Value::Null),
            "workflow_id": info.workflow_id,
            "run_id": info.workflow_run_id,
            "reds": red_names,
            "findings": [],
            "processes_stopped": processes_stopped,
            "fetch": receipt.get("fetch").cloned().unwrap_or(Value::Null),
            "builtin": false,
        })).await?;
        let elapsed = t0.elapsed().as_secs_f64();
        Ok(VerifyOut { receipt, activity_id: act, elapsed_s: elapsed })
    }

    async fn verify_not_run(c: &Ctx, ctx: &ActivityContext, act: i64, t0: Instant, input: &VerifyIn, tree: String, why: &str) -> anyhow::Result<VerifyOut> {
        let kind = format!("verify:{}", input.item);
        let note = format!("not run: {why}");
        let receipt = json!({
            "ticket": input.task,
            "activity": "run_gate",
            "verdict": crate::builtin::NOT_RUN,
            "command": input.command,
            "tree": tree,
            "runtime": input.runtime,
            "env": { "runtime": input.runtime },
            "permission": "workspace-write",
            "detail": format!("{}: {note}", input.item),
            "reds": [],
            "findings": [],
            "error": Value::Null,
            "note": note,
        });
        finish(c, act, t0, crate::builtin::NOT_RUN, None, None, &input.task, "activity", json!({"kind": kind, "status": crate::builtin::NOT_RUN, "note": note})).await?;
        c.store.blocking().set_activity_reason(act, Some(&note)).await?;
        let info = ctx.info();
        c.store.blocking().set_activity_result(act, &json!({
            "verdict": crate::builtin::NOT_RUN,
            "item": input.item,
            "repo": input.repo.id,
            "tree": tree,
            "runtime": input.runtime,
            "workflow_id": info.workflow_id,
            "run_id": info.workflow_run_id,
            "reds": [],
            "findings": [],
            "note": note,
            "builtin": false,
        })).await?;
        Ok(VerifyOut { receipt, activity_id: act, elapsed_s: t0.elapsed().as_secs_f64() })
    }

async fn verify_builtin(c: &Ctx, ctx: &ActivityContext, act: i64, input: VerifyIn, tool: String) -> Result<VerifyOut, ActivityError> {
    let task = input.task.clone();
    let kind = format!("verify:{}", input.item);
    let t0 = Instant::now();
    if !crate::builtin::is_builtin(&tool) {
        let info = ctx.info();
        return Self::record_not_run(c, act, t0, &input, &tool, info.workflow_id.clone(), info.workflow_run_id.clone()).await.map_err(ActivityError::from);
    }
    let ws = PathBuf::from(&input.workspace);
    let store = c.store.clone();
    let (task_for_diff, repo_for_diff, commit_for_diff) = (task.clone(), input.repo.clone(), input.commit.clone());
    let repo = store.blocking().run(move |store| Self::repo_diff_for_task(store, &task_for_diff, &repo_for_diff, &commit_for_diff)).await.map_err(ActivityError::from)?.map_err(ActivityError::from)?;
    let measured_base = repo.measured_base();
    let measured_range = repo.measured_range();
    let history = if tool == crate::builtin::NO_SECRETS { crate::builtin::history_files(&ws, &task) } else { Vec::new() };
    let timeout = std::time::Duration::from_secs(input.timeout_s.max(1));
    let cache = (crate::builtin::host_suite(&tool).is_some())
        .then(|| crate::build_cache::detect(&c.data_dir, crate::build_cache::target_basedirs(&[PathBuf::from(&input.repo.worktree)])));
    let tool_for_run = tool.clone();
    let task_for_run = task.clone();
    let stop = CancellationToken::new();
    let stop_for_run = stop.clone();
    let cache_for_run = cache.clone();
    let running = tokio::task::spawn_blocking(move || {
        crate::builtin::run(&tool_for_run, std::slice::from_ref(&repo), &task_for_run, &history, &ws, timeout, &stop_for_run, cache_for_run.as_ref())
    });
    let words = format!("running the built-in {tool}");
    let beat = || {
        let (ctx, words) = (ctx.clone(), words.clone());
        let task = task.clone();
        async move {
            if let Err(e) = ctx.record_heartbeat(words).await {
                eprintln!("[verify] task {task}: the built-in tool's progress could not be recorded as the activity's heartbeat ({e})");
            }
        }
    };
    let report = match Self::wait_for_builtin(&tool, running, stop, Duration::from_secs(HEARTBEAT_INTERVAL_S), beat, ctx.cancelled()).await {
        Ok(report) => report,
        Err(stopped) => {
            finish(c, act, t0, "error", None, None, &task, "activity", json!({"kind": kind, "status": "error", "error": stopped.to_string()})).await?;
            return Err(ActivityError::from(stopped));
        }
    };
    let verdict = report.verdict.clone();
    let findings = report.findings.clone();
    let error = report.error.clone();
    let note = report.note.clone();
    let stopped = report.stopped.as_ref().map(|s| serde_json::to_value(s).unwrap_or(Value::Null)).unwrap_or(Value::Null);
    let tree = crate::project::git(std::path::Path::new(&input.repo.worktree), &["rev-parse", &format!("{}^{{tree}}", input.commit)]).ok();
    let reds: Vec<String> = if let Some(e) = &error {
        vec![e.clone()]
    } else {
        findings.iter().map(|f| format!("{}:{} {} ({})", f.file, f.line, f.rule, f.excerpt)).collect()
    };
    let receipt = json!({
        "ticket": task,
        "activity": "run_gate",
        "verdict": verdict,
        "tree": tree,
        "base": measured_base,
        "commit": input.commit,
        "range": measured_range,
        "reds": reds,
        "env": {
            "runner": "control-plane",
            "toolchain": tool,
            "fingerprint": format!("builtin:{tool}:v1"),
            "build_cache": cache.as_ref().map(|c| serde_json::to_value(c).unwrap_or(Value::Null)).unwrap_or(Value::Null),
        },
        "permission": "workspace-write",
        "detail": if let Some(e) = &error { e.clone() } else if let Some(n) = &note { n.clone() } else if findings.is_empty() { format!("{tool}: no findings") } else { format!("{tool}: {} finding(s)", findings.len()) },
        "findings": findings,
        "error": error,
        "note": note,
        "stopped": stopped.clone(),
    });
    finish(c, act, t0, &verdict, None, None, &task, "activity", json!({"kind": kind, "status": verdict, "findings": receipt["findings"], "error": receipt["error"]})).await?;
    if verdict != "green" {
        let why = if let Some(e) = receipt.get("error").and_then(Value::as_str) {
            format!("verification {}: red ({e})", input.item)
        } else if report.stopped.is_some() {
            format!("verification {}: stopped (its command was stopped from outside while it ran and no test result was read, which is not a result of the code; run the item again)", input.item)
        } else {
            format!("verification {}: red ({} finding(s))", input.item, receipt["findings"].as_array().map(Vec::len).unwrap_or(0))
        };
        c.store.blocking().set_activity_reason(act, Some(&why)).await?;
    }
    let info = ctx.info();
    c.store.blocking().set_activity_result(act, &json!({
        "verdict": verdict,
        "item": input.item,
        "repo": input.repo.id,
        "tree": receipt.get("tree").and_then(Value::as_str),
        "base": receipt.get("base").and_then(Value::as_str),
        "range": receipt.get("range").and_then(Value::as_str),
        "fingerprint": receipt.pointer("/env/fingerprint").and_then(Value::as_str),
        "workflow_id": info.workflow_id,
        "run_id": info.workflow_run_id,
        "reds": receipt["reds"],
        "findings": receipt["findings"],
        "error": receipt["error"],
        "note": receipt["note"],
        "stopped": stopped,
        "builtin": true,
        "build_cache": receipt.pointer("/env/build_cache").cloned().unwrap_or(Value::Null),
    })).await?;
    Ok(VerifyOut { receipt, activity_id: act, elapsed_s: t0.elapsed().as_secs_f64() })
}



    #[activity]
    pub async fn resolution_review_diff(self: Arc<Self>, _ctx: ActivityContext, input: crate::activities::resolution_review::ResolutionReviewDiffIn) -> Result<ConflictResolutionReview, ActivityError> {
        Ok(crate::activities::resolution_review::resolution_review_diff(&input))
    }

    #[activity]
    pub async fn measured(self: Arc<Self>, _ctx: ActivityContext, input: crate::activities::measured::MeasuredIn) -> Result<crate::activities::measured::MeasuredOut, ActivityError> {
        let store = self.c.store.clone();
        let out = store.blocking().run(move |store| crate::activities::measured::measured_trees_of(store, &input)).await.map_err(ActivityError::from)?;
        out.map_err(ActivityError::from)
    }

    #[activity]
    pub async fn review(self: Arc<Self>, ctx: ActivityContext, input: ReviewIn) -> Result<ReviewOut, ActivityError> {
        let c = &self.c;
        let mut input = input;
        let task = input.task.clone();
        let round = input.round.max(1);
        let run_dir = PathBuf::from(&input.run_dir);
        std::fs::create_dir_all(&run_dir)?;
        let previous = c.store.blocking().last_activity_of_kind(&task, "review").await.ok().flatten();
        let act = c.store.blocking().start_activity(&task, "review", Some(round)).await?;
        c.events.push(&task, "activity", json!({"kind": "review", "status": "started", "activity_id": act, "round": round}));
        let t0 = Instant::now();
        let (heartbeat, _heartbeat_task) = crate::agent_runtime::start_heartbeat(ctx.clone());
        if input.worktrees.first().is_none() {
            let reason = "no changed worktree to review".to_owned();
            c.store.blocking().finish_activity(act, 0.0, "failed", None, None).await?;
            c.store.blocking().set_activity_reason(act, Some(&reason)).await?;
            c.store.blocking().set_activity_result(act, &json!({"kind": "review", "round": round, "status": "failed", "blocking": 0, "non_blocking": 0, "notes": [], "note_count": 0, "findings": [], "error": reason})).await?;
            return Ok(ReviewOut { status: "failed".into(), findings: Vec::new(), notes: Vec::new(), report: json!({"error": reason}), session: String::new(), token_id: String::new(), activity_id: act, round });
        }
        let issued = match Acts::issue_round_token(c, &task, &input.project).await {
            Ok(i) => i,
            Err(e) => {
                c.store.blocking().finish_activity(act, 0.0, "error", None, None).await?;
                c.store.blocking().set_activity_reason(act, Some(&format!("gateway token issue failed: {e}"))).await?;
                return Err(ActivityError::from(e));
            }
        };
        let lease = Acts::round_lease(c, act, "review", &issued).await;
        c.store.blocking().set_activity_tokens(act, &Acts::tokens_named(&lease.ids()), None).await?;
        let catalog = c.gateway.catalog_with_token(&issued.token).await.ok();
        let choice = crate::fallback::choose(
            input.model.as_str(),
            &input.fallback,
            catalog.as_deref(),
            &crate::fallback::marks(),
            crate::fallback::now_epoch(),
        );
        input.model = choice.model.clone();
        let switch = crate::fallback::switch_of("reviewer", round, &choice, previous.as_ref());
        let round_started_ms = chrono::Utc::now().timestamp_millis();
        let agent_ctx = crate::agent_runtime::ctx(c);
        let orig_timeout_s = input.timeout_s;
        let activity_budget_s = orig_timeout_s.map(|t| t.saturating_add(120).max(600));
        let stop_path = Path::new(&input.run_dir).join("stop");
        let mut retry_input = input.clone();
        let mut infra_retries = 0u32;
        let mut infra_backoff_s = 0u64;
        let round_out = loop {
            match crate::reviewer::run_round(&agent_ctx, &retry_input, lease.clone(), round, Some(&heartbeat)).await {
                Ok(r) => {
                    if r.status == "done" || !crate::review::is_transient_review_infra(&r.status, &r.report) {
                        break r;
                    }
                    let reason = crate::review::review_failure_reason(&r.status, &r.report);
                    let Some((delay_s, next_timeout_s)) = crate::review::review_infra_retry_plan(
                        infra_retries,
                        orig_timeout_s,
                        t0.elapsed().as_secs(),
                        activity_budget_s,
                    ) else {
                        break r;
                    };
                    infra_retries += 1;
                    eprintln!(
                        "[review] task {task} review round {round}: transient infra failure ({reason}); retry {infra_retries} of {} after {delay_s}s",
                        crate::review::MAX_REVIEW_INFRA_RETRIES
                    );
                    c.events.push(&task, "activity", json!({
                        "kind": "review", "status": "retrying", "activity_id": act, "round": round,
                        "retry": infra_retries, "max_retries": crate::review::MAX_REVIEW_INFRA_RETRIES,
                        "backoff_s": delay_s, "reason": reason,
                    }));
                    let mut left = delay_s;
                    let mut slept_s = 0u64;
                    let mut outcome = ReviewBackoffEnd::Done;
                    loop {
                        if stop_path.is_file() {
                            outcome = ReviewBackoffEnd::Stopped;
                            break;
                        }
                        if left == 0 {
                            break;
                        }
                        let chunk = left.min(2);
                        tokio::select! {
                            _ = ctx.cancelled() => {
                                outcome = ReviewBackoffEnd::Cancelled;
                                break;
                            }
                            _ = tokio::time::sleep(std::time::Duration::from_secs(chunk)) => {}
                        }
                        left -= chunk;
                        slept_s += chunk;
                    }
                    infra_backoff_s += slept_s;
                    match outcome {
                        ReviewBackoffEnd::Done => {}
                        ReviewBackoffEnd::Stopped => {
                            let _ = std::fs::remove_file(&stop_path);
                            break crate::review::person_stopped_review(r);
                        }
                        ReviewBackoffEnd::Cancelled => {
                            let _ = Acts::revoke_round_tokens(c, &lease.ids()).await;
                            let reason = format!("review activity cancelled during infra retry backoff (after {infra_retries} retries)");
                            finish(c, act, t0, "error", None, None, &task, "activity", json!({"kind": "review", "status": "cancelled", "error": reason, "round": round, "infra_retries": infra_retries, "infra_backoff_s": infra_backoff_s})).await?;
                            c.store.blocking().set_activity_reason(act, Some(&reason)).await?;
                            return Err(ActivityError::cancelled());
                        }
                    }
                    retry_input.timeout_s = next_timeout_s;
                    retry_input.retry_note = Some(reason);
                }
                Err(e) => {
                    let _ = Acts::revoke_round_tokens(c, &lease.ids()).await;
                    let reason = format!("review round could not run: {e:#}");
                    finish(c, act, t0, "error", None, None, &task, "activity", json!({"kind": "review", "status": "error", "error": reason, "round": round})).await?;
                    Acts::announce_cap(c, &task).await;
                    c.store.blocking().set_activity_reason(act, Some(&reason)).await?;
                    return Err(ActivityError::from(e));
                }
            }
        };
        let status = round_out.status.clone();
        let findings = round_out.findings.clone();
        let notes = round_out.notes.clone();
        let report = round_out.report.clone();
        let session = round_out.session.clone();
        let token_ids = lease.ids();
        let mut tokens = Acts::round_tokens(c, RoundUsageIn { task: &task, role: "reviewer", round, token_ids: &token_ids, transcript: &round_out.transcript, since_ms: round_started_ms }).await;
        let turns = Some(round_out.turns);
        let revoked = Acts::revoke_round_tokens(c, &token_ids).await;
        tokens["revoked_after_review"] = json!(revoked);
        name_waits(&mut tokens, &round_out.waits);
        let blocking = findings.iter().filter(|f| f.blocking).count();
        let non_blocking = findings.len() - blocking;
        let note_count = notes.len();
        finish(c, act, t0, &status, Some(&tokens), turns, &task, "activity", json!({"kind": "review", "status": status, "round": round, "blocking": blocking, "non_blocking": non_blocking, "note_count": note_count, "infra_retries": infra_retries, "infra_backoff_s": infra_backoff_s})).await?;
        Acts::announce_cap(c, &task).await;
        let recorded_model = crate::sessions::recorded_model(
            &input.model,
            crate::sessions::fake_model_url().is_some(),
        );
        let mut result = json!({
            "kind": "review", "round": round, "status": status,
            "blocking": blocking, "non_blocking": non_blocking,
            "notes": notes, "note_count": note_count,
            "findings": findings, "report": report, "session": session,
            "transcript": round_out.transcript.to_string_lossy(),
            "model": recorded_model, "model_route": choice.model, "declared_model": choice.declared,
            "token_id": issued.id,
            "infra_retries": infra_retries, "infra_backoff_s": infra_backoff_s,
        });
        if let Some(switch) = &switch {
            result["switch"] = json!(switch);
        }
        if status != "done" {
            let cause = crate::types::stop_cause(&status, &report);
            result["cause"] = json!(cause.class);
            result["reset_at"] = json!(cause.reset_at);
            result["quota"] = json!(cause.quota);
            if cause.quota {
                crate::fallback::mark(&choice.model, crate::fallback::PROVIDER_QUOTA, cause.reset_at.as_deref());
            }
        }
        c.store.blocking().set_activity_result(act, &result).await?;
        if status != "done" {
            let mut why = crate::review::review_failure_reason(&status, &report);
            if infra_retries > 0 {
                why.push_str(&format!(" (after {infra_retries} infra retries and {infra_backoff_s}s in backoff)"));
            }
            c.store.blocking().set_activity_reason(act, Some(&why)).await?;
        }
        Ok(ReviewOut { status, findings, notes, report, session, token_id: issued.id, activity_id: act, round })
    }

    #[activity]
    pub async fn land(self: Arc<Self>, ctx: ActivityContext, input: LandIn) -> Result<LandOut, ActivityError> {
        let run_id = ctx.info().workflow_run_id.clone().unwrap_or_default();
        let c = self.c.clone();
        let out = self.c.store.blocking().run(move |_| Self::land_step(&c, &run_id, input)).await.map_err(|e| ActivityError::from(e))?;
        out.map_err(|problem| problem.into_activity_error())
    }

    pub(crate) fn land_step(c: &Ctx, run_id: &str, input: LandIn) -> Result<LandOut, LandProblem> {
        let task = input.task.clone();
        let taken = c.store.task(&task).ok().flatten().filter(|t| lands_on_a_bot_branch(t)).and_then(|_| input.round_commit.clone().zip(input.worktree_commit.clone()));
        let taken_note = match &taken {
            Some((round_commit, worktree_commit)) => format!("; the worktree's commit {worktree_commit} was taken for this bot's task (the round recorded {round_commit})"),
            None => String::new(),
        };
        let target = landing_target(&c.store, &task, &input.repo.id, &input.repo.branch);
        let mut input = input;
        input.repo.branch = target;
        let run_dir = PathBuf::from(&input.run_dir);
        std::fs::create_dir_all(&run_dir).map_err(anyhow::Error::from)?;
        let round = c.store.activity_count_of_kind(&task, "approval")?.max(1);
        let clock = LandAttemptClock::start(&c.store, &task, Some(round))?;
        let act = clock.id;
        c.events.push(&task, "activity", json!({"kind": "land", "status": "started", "activity_id": clock.id, "attempt": clock.attempt}));
        let worktree = std::path::Path::new(&input.repo.worktree);
        let _repo_lock = match crate::worktrees::lock(worktree) {
            Ok(l) => l,
            Err(e) => {
                let problem = LandProblem::Infrastructure(e.context(format!("cannot take the landing lock for {}", input.repo.worktree)));
                let reason = problem.reason();
                finish_land(c, &clock, "error", Some(&reason), &task, json!({"kind": "land", "status": "error", "error": reason}))?;
                return Err(problem);
            }
        };
        let stale = stale_base(worktree, &input.repo.branch, &input.commit, &task);
        match stale {
            Ok(None) => {}
            Ok(Some(tip)) => {
                let problem = LandProblem::StaleBase(unverified::non_fast_forward(&input.repo.branch, &tip, &input.commit));
                let reason = problem.reason();
                finish_land(c, &clock, "stale-base", Some(&reason), &task, json!({"kind": "land", "status": "stale-base", "repo": input.repo.id, "branch": input.repo.branch, "tip": tip, "reason": reason}))?;
                return Err(problem);
            }
            Err(e) => {
                let problem = LandProblem::Refused(format!("commit {} cannot be checked against the tip of {}: {e}", input.commit, input.repo.branch));
                let reason = problem.reason();
                finish_land(c, &clock, "error", Some(&reason), &task, json!({"kind": "land", "status": "error", "error": reason}))?;
                return Err(problem);
            }
        }
        let pre = (|| -> anyhow::Result<(String, Option<String>, String)> {
            let commit_tree = crate::project::git(worktree, &["rev-parse", &format!("{}^{{tree}}", input.commit)])
                .with_context(|| format!("commit {} is not in {}", input.commit, input.repo.worktree))?;
            let r = input.receipt.get("receipt").unwrap_or(&input.receipt);
            let q = check::LandingQuery {
                task: &task, repo: &input.repo.id, tree: &commit_tree, run_id, receipt: r, expected_items: &input.verifications, reds: &input.reds,
                earned_on: input.earned_on.as_deref(),
            };
            match check::precheck(&c.store, &q, worktree, &input.repo.branch, &input.commit)? {
                check::LandingDecision::AlreadyLanded(sha) => Ok((commit_tree.clone(), Some(sha), commit_tree)),
                check::LandingDecision::Checked(checked) => Ok((commit_tree, None, checked.measured)),
            }
        })();
        let (commit_tree, already, measured) = match pre {
            Ok(v) => v,
            Err(e) => {
                let problem = LandProblem::Refused(e.to_string());
                let reason = problem.reason();
                finish_land(c, &clock, "error", Some(&reason), &task, json!({"kind": "land", "status": "error", "error": reason}))?;
                return Err(problem);
            }
        };
        let earned_on = if already.is_none() && !input.verifications.is_empty() && measured != commit_tree { input.earned_on.as_deref() } else { None };
        let gate = match earned_on {
            Some(earned) => format!("the checks were earned on {earned} (tree {measured}) and were not run again on the rebased tree {commit_tree}: {} had moved", input.repo.branch),
            None => format!("gate receipt covered tree {commit_tree}"),
        };
        let out: Result<Value, LandProblem> = if let Some(sha) = &already {
            let previous_tip = previous_tip_from_reflog(std::path::Path::new(&input.repo.worktree), &input.repo.branch);
            Ok(json!({
                "receipt": {
                    "activity": "land", "ticket": task, "verdict": "green", "tree": commit_tree,
                    "detail": format!("already landed: {sha} is on refs/heads/{}; nothing moved", input.repo.branch),
                },
                "landed": {"repo": input.repo.id, "commit": sha, "branch": input.repo.branch},
                "previous_tip": previous_tip,
            }))
        } else if input.verifications.is_empty() {
            let tree = commit_tree.clone();
            unverified::land_commit(std::path::Path::new(&input.repo.worktree), &input.repo.branch, &input.commit, &task, &input.summary)
                .map(|l| {
                    let detail = if l.already {
                        format!("already landed: refs/heads/{} is at {}; nothing moved", input.repo.branch, l.commit)
                    } else {
                        format!("landed {} on {}; {NO_VERIFICATION_NOTE}", l.commit, input.repo.branch)
                    };
                    json!({
                        "receipt": {
                            "activity": "land", "ticket": task, "verdict": "green", "tree": tree,
                            "detail": detail,
                        },
                        "landed": {"repo": input.repo.id, "commit": l.commit, "branch": input.repo.branch},
                        "previous_tip": l.previous_tip,
                    })
                })
        } else {
            let tree = commit_tree.clone();
            unverified::land_commit(std::path::Path::new(&input.repo.worktree), &input.repo.branch, &input.commit, &task, &input.summary)
                .map(|l| {
                    let detail = if l.already {
                        format!("already landed: refs/heads/{} is at {} (same tree {tree}, message names the ticket); nothing moved", input.repo.branch, l.commit)
                    } else {
                        format!("landed {} on {} (was {}); {gate}{taken_note}", l.commit, input.repo.branch, l.previous_tip)
                    };
                    json!({
                        "receipt": {
                            "activity": "land", "ticket": task, "verdict": "green", "tree": tree,
                            "detail": detail,
                        },
                        "landed": {"repo": input.repo.id, "commit": l.commit, "branch": input.repo.branch},
                        "previous_tip": l.previous_tip,
                    })
                })
        };
        let mut out = match out {
            Ok(v) => v,
            Err(problem) => {
                let reason = problem.reason();
                finish_land(c, &clock, "error", Some(&reason), &task, json!({"kind": "land", "status": "error", "error": reason}))?;
                return Err(problem);
            }
        };
        if let Some(earned) = earned_on {
            out["receipt"]["earned_on"] = json!(earned);
        }
        let landed_with_red = already.is_none() && !input.reds.is_empty();
        if landed_with_red {
            let items = match landing_red_items(&c.store, &task, &input.repo.id, &input.verifications, &measured, run_id, &input.reds) {
                Ok(items) => items,
                Err(e) => {
                    let problem = LandProblem::Refused(format!("cannot read the red verification rows of tree {measured}: {e}"));
                    let reason = problem.reason();
                    finish_land(c, &clock, "error", Some(&reason), &task, json!({"kind": "land", "status": "error", "error": reason}))?;
                    return Err(problem);
                }
            };
            out["receipt"]["verdict"] = json!("red");
            out["receipt"]["reds"] = json!(input.reds);
            out["receipt"]["items"] = json!(items);
            let detail = out.pointer("/receipt/detail").and_then(Value::as_str).unwrap_or("").to_owned();
            out["receipt"]["detail"] = json!(format!("{detail}; landed on a bot branch with the red re-verification: {}", input.reds.join("; ")));
        }
        let landed = out.get("landed").cloned().unwrap_or(Value::Null);
        let sha = landed.get("commit").and_then(Value::as_str).unwrap_or("").to_owned();
        let detail = out.pointer("/receipt/detail").and_then(Value::as_str).unwrap_or("").to_owned();
        let status = if detail.starts_with("already landed") { "already-landed" } else if landed_with_red { "red" } else { "green" };
        let previous_tip = out.get("previous_tip").and_then(Value::as_str).map(str::to_owned);
        c.store.set_worktree_commit(&task, &input.repo.id, &sha)?;
        let refreshed = refresh_main_checkout_from(&input.repo, &sha, &input.repo.branch, previous_tip.as_deref());
        let checkout = refreshed.note;
        let mut change = json!({"kind": "land", "status": status, "repo": input.repo.id, "commit": sha, "branch": input.repo.branch, "main_checkout": checkout});
        match refreshed.outcome {
            CheckoutOutcome::Refused(warning) => change["main_checkout_warning"] = json!(warning),
            CheckoutOutcome::NotOnBranch => change["main_checkout_not_on_branch"] = json!(true),
            CheckoutOutcome::AtTip => {}
        }
        if let Some((round_commit, worktree_commit)) = &taken {
            change["round_commit"] = json!(round_commit);
            change["worktree_commit"] = json!(worktree_commit);
        }
        if let Some(earned) = earned_on {
            change["earned_on"] = json!(earned);
        }
        if input.verifications.is_empty() {
            change["verification"] = json!(NO_VERIFICATION_NOTE);
        }
        let red_reason = landed_with_red.then(|| format!("landed with the red re-verification on its receipt: {}", input.reds.join("; ")));
        if landed_with_red {
            change["reds"] = json!(input.reds);
        }
        finish_land(c, &clock, status, red_reason.as_deref(), &task, change)?;
        Ok(LandOut { receipt: out.get("receipt").cloned().unwrap_or(Value::Null), landed, activity_id: act, previous_tip, outcome: status.to_owned() })
    }

    #[activity]
    pub async fn merge(self: Arc<Self>, _ctx: ActivityContext, input: MergeIn) -> Result<MergeOut, ActivityError> {
        let c = &self.c;
        let task = input.task.clone();
        let act = c.store.blocking().start_activity(&task, "merge", Some(1)).await?;
        c.events.push(&task, "activity", json!({"kind": "merge", "status": "started", "activity_id": act}));
        let t0 = Instant::now();
        let (checked, refusal) = match crate::activities::merge::check_all(&c.store, &task, &input.repos) {
            Ok(checked) => (checked, None),
            Err(e) => (Vec::new(), Some(e.reason())),
        };
        let mut checkouts: Vec<Value> = Vec::new();
        let out = if let Some(reason) = refusal {
            MergeOut { outcome: "not-fast-forward".into(), moved: Vec::new(), reason: Some(reason), activity_id: act }
        } else {
            let mut moved = Vec::new();
            let mut failure = None;
            for (id, target, _source, target_tip, source_tip) in &checked {
                let r = input.repos.iter().find(|r| &r.id == id).unwrap();
                let wt = Path::new(&r.worktree);
                match crate::activities::merge::fast_forward(wt, target, source_tip, target_tip, &task) {
                    Ok(()) => {
                        c.store.blocking().set_worktree_commit(&task, id, source_tip).await?;
                        let refreshed = crate::activities::merge::update_main_checkout(wt, target, target_tip, source_tip);
                        match refreshed.outcome {
                            CheckoutOutcome::Refused(warning) => checkouts.push(json!({"repo": id, "warning": warning})),
                            CheckoutOutcome::AtTip => checkouts.push(json!({"repo": id, "warning": null})),
                            CheckoutOutcome::NotOnBranch => {}
                        }
                        moved.push((id.clone(), source_tip.clone()));
                    }
                    Err(e) => { failure = Some(e.reason()); break; }
                }
            }
            match failure {
                Some(reason) => MergeOut { outcome: "error".into(), moved, reason: Some(reason), activity_id: act },
                None => MergeOut { outcome: "merged".into(), moved, reason: None, activity_id: act },
            }
        };
        let status = match out.outcome.as_str() { "merged" => "green", "not-fast-forward" => "error", _ => "error" };
        c.store.blocking().finish_activity(act, t0.elapsed().as_secs_f64(), status, None, None).await?;
        c.store.blocking().set_activity_reason(act, out.reason.as_deref()).await?;
        c.store.blocking().set_activity_result(act, &json!({
            "kind": "merge", "status": status, "outcome": out.outcome,
            "repos": out.moved.iter().map(|(r, c)| json!({"repo": r, "commit": c})).collect::<Vec<_>>(),
            "main_checkouts": checkouts, "reason": out.reason, "activity_id": act,
        })).await?;
        c.events.push(&task, "activity", json!({"kind": "merge", "status": status, "outcome": out.outcome, "reason": out.reason, "activity_id": act}));
        Ok(out)
    }

    #[activity]
    pub async fn merge_fix(self: Arc<Self>, _ctx: ActivityContext, input: MergeFixIn) -> Result<MergeFixOut, ActivityError> {
        let c = self.c.clone();
        self.c.store.blocking().run(move |_| Self::merge_fix_step(&c, input)).await?.map_err(ActivityError::from)
    }

    pub(crate) fn merge_fix_step(c: &Ctx, input: MergeFixIn) -> anyhow::Result<MergeFixOut> {
        let opened = c.store.last_activity_of_round(&input.ticket, "fix", input.fix_no)?.and_then(|row| fix_opened(&row.result));
        if let Some(opened) = opened {
            let _ = c.store.set_workflow_id(&opened.task, &opened.workflow_id);
            return Ok(opened);
        }
        let act = c.store.start_activity(&input.ticket, "fix", Some(input.fix_no))?;
        c.events.push(&input.ticket, "activity", json!({"kind": "fix", "status": "started", "activity_id": act, "round": input.fix_no}));
        let t0 = Instant::now();
        let made = open_merge_fix(c, &input, act);
        match made {
            Ok(out) => {
                let result = json!({
                    "kind": "fix", "task": out.task, "title": out.title, "reds": input.reds, "branch": input.branch,
                    "workflow_id": out.workflow_id, "owner": input.owner, "activity_id": act, "input": serde_json::to_value(&out.input)?,
                });
                c.store.finish_activity(act, t0.elapsed().as_secs_f64(), "opened", None, None)?;
                c.store.set_activity_result(act, &result)?;
                c.events.push(&out.task, "task", json!({"state": "pending", "workflow_id": out.workflow_id, "opened_by": input.ticket}));
                c.events.push(&input.ticket, "activity", result);
                Ok(out)
            }
            Err(e) => {
                let reason = format!("{e:#}");
                let _ = c.store.finish_activity(act, t0.elapsed().as_secs_f64(), "error", None, None);
                let _ = c.store.set_activity_reason(act, Some(&reason));
                c.events.push(&input.ticket, "activity", json!({"kind": "fix", "status": "error", "activity_id": act, "round": input.fix_no, "reason": reason}));
                Err(e)
            }
        }
    }

    #[activity]
    pub async fn merge_fix_state(self: Arc<Self>, _ctx: ActivityContext, input: MergeFixStateIn) -> Result<MergeFixStateOut, ActivityError> {
        let t = self.c.store.blocking().task(&input.fix).await?.with_context(|| format!("fix task {} not found", input.fix))?;
        let acts = self.c.store.blocking().activities_of(&input.fix).await?;
        Ok(crate::workflow::fix_task_standpoint(&t, &acts))
    }

    #[activity]
    pub async fn merge_auto_approve(self: Arc<Self>, _ctx: ActivityContext, input: MergeAutoApproveIn) -> Result<MergeAutoApproveOut, ActivityError> {
        let store = self.c.store.clone();
        Ok(store.blocking().run(move |store| crate::activities::merge::auto_approve_of(store, &input.ticket)).await?)
    }

    #[activity]
    pub async fn merge_ticket_wait(self: Arc<Self>, _ctx: ActivityContext, input: MergeTicketWaitIn) -> Result<Option<MergeTicketWaitOut>, ActivityError> {
        let store = self.c.store.clone();
        Ok(store.blocking().run(move |store| crate::activities::merge::merge_ticket_wait_of(store, &input.task)).await?)
    }

    #[activity]
    pub async fn close(self: Arc<Self>, _ctx: ActivityContext, input: CloseIn) -> Result<CloseOut, ActivityError> {
        Ok(perform_close(&self.c, input).await?)
    }

    #[activity]
    pub async fn pr_publish(self: Arc<Self>, _ctx: ActivityContext, input: crate::pr_tracking::PrPublishIn) -> Result<crate::pr_tracking::PrPublishOut, ActivityError> {
        let out = crate::pr_tracking::publish_task_prs(&self.c.store, &input.task)?;
        if out.enabled {
            self.c.events.push(&input.task, "pr_published", json!({ "task": input.task, "status": out.status, "prs": out.prs.len() }));
        }
        Ok(out)
    }

    #[activity]
    pub async fn pr_poll(self: Arc<Self>, _ctx: ActivityContext, input: crate::pr_tracking::PrPollIn) -> Result<crate::pr_tracking::PrPollOut, ActivityError> {
        let c = &self.c;
        match crate::pr_tracking::poll_task_prs_recorded(&c.store, &input.task) {
            Ok(out) => {
                c.events.push(&input.task, "pr_poll", json!({ "kind": "pr_poll", "status": "green", "detail": out.detail, "all_merged": out.all_merged, "paused_closed": out.paused_closed }));
                if out.paused_closed {
                    c.events.push(&input.task, "pr_closed_unmerged", json!({ "task": input.task, "detail": out.detail }));
                }
                Ok(out)
            }
            Err(e) => {
                c.events.push(&input.task, "pr_poll", json!({ "kind": "pr_poll", "status": "error", "error": format!("{e:#}") }));
                Err(ActivityError::from(e))
            }
        }
    }

    #[activity]
    pub async fn pr_track_step(self: Arc<Self>, _ctx: ActivityContext, input: crate::pr_events::PrTrackStepIn) -> Result<crate::pr_events::PrTrackStepOut, ActivityError> {
        crate::pr_events::pr_track_step_recorded_for(&self.c.store, &self.c.events, &input.owner_kind, &input.task, input.round).map_err(ActivityError::from)
    }

    #[activity]
    pub async fn pr_after_round(self: Arc<Self>, _ctx: ActivityContext, input: crate::pr_events::PrAfterRoundIn) -> Result<crate::pr_events::PrSyncOut, ActivityError> {
        crate::pr_events::sync_pr_branches_after_round_for(&self.c.store, &input.owner_kind, &input.task).map_err(ActivityError::from)
    }

    #[activity]
    pub async fn pr_resume(self: Arc<Self>, _ctx: ActivityContext, input: crate::pr_events::PrResumeIn) -> Result<crate::pr_events::PrResumeOut, ActivityError> {
        crate::pr_events::manual_resume_pr_tracking_for(&self.c.store, &input.owner_kind, &input.task, input.instruction.as_deref(), &input.round.to_string()).map_err(ActivityError::from)
    }

    #[activity]
    pub async fn pr_batch_publish(self: Arc<Self>, _ctx: ActivityContext, input: crate::pr_batch::MergeBatchPublishIn) -> Result<crate::pr_batch::MergeBatchPublishOut, ActivityError> {
        crate::pr_batch::publish_merge_batch_prs(&self.c.store, &input).map_err(ActivityError::from)
    }

    #[activity]
    pub async fn pr_batch_worktrees(self: Arc<Self>, _ctx: ActivityContext, input: crate::pr_batch::BatchWorktreesIn) -> Result<std::collections::BTreeMap<String, String>, ActivityError> {
        crate::pr_batch::prepare_batch_worktrees(&self.c.store, &input).map_err(ActivityError::from)
    }

    #[activity]
    pub async fn pr_cleanup_remote(self: Arc<Self>, _ctx: ActivityContext, input: crate::pr_batch::RemoteCleanupIn) -> Result<crate::pr_batch::RemoteCleanupOut, ActivityError> {
        Ok(crate::pr_batch::cleanup_remote_pr_branches(&self.c.store, &input))
    }

    #[activity]
    pub async fn bot_branch_align(self: Arc<Self>, _ctx: ActivityContext, input: crate::pr_batch::BotAlignIn) -> Result<crate::pr_batch::BotAlignOut, ActivityError> {
        Ok(crate::pr_batch::align_bot_branch_after_merge(&self.c.store, &input))
    }
}
