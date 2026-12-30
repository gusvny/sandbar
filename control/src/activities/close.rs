use super::*;

pub async fn perform_close(c: &Ctx, input: CloseIn) -> anyhow::Result<CloseOut> {
    {
        let task = input.task.clone();
        c.store.blocking().close_round_slots(&task, "closed").await?;
        let t = c.store.blocking().task(&task).await?.with_context(|| format!("task {task} not found"))?;
        let mut worktrees: Vec<Value> = t.worktrees.as_array().cloned().unwrap_or_default();
        let recorded = |repo: &str| worktrees.iter().any(|w| w.get("repo").and_then(Value::as_str) == Some(repo) && w.get("commit").and_then(Value::as_str).is_some_and(|s| !s.is_empty()));
        let landed: Vec<String> = input.landed.iter().map(|(r, _)| r.clone()).collect();
        let all_landed = !landed.is_empty() && landed.iter().all(|r| recorded(r));
        let (close_state, reason) = close_decision(input.close_state.as_str(), input.reason.as_deref(), all_landed, &landed);
        let acts = c.store.blocking().activities_of(&task).await?;
        let mut produced: Vec<String> = Vec::new();
        for w in &worktrees {
            for k in ["commit", "kept_commit", "kept_sha", "kept_task_commit", "wip_commit"] {
                if let Some(c) = w.get(k).and_then(Value::as_str).filter(|c| !c.is_empty()) {
                    produced.push(c.to_owned());
                }
            }
        }
        for (_, c) in &input.landed {
            produced.push(c.clone());
        }
        for a in &acts {
            if let Some(r) = &a.result {
                for k in ["commit", "old_commit", "new_commit"] {
                    if let Some(c) = r.get(k).and_then(Value::as_str).filter(|c| !c.is_empty()) {
                        produced.push(c.to_owned());
                    }
                }
            }
        }
        produced.sort();
        produced.dedup();
        let workspace = if !input.workspace.trim().is_empty() {
            Some(PathBuf::from(&input.workspace))
        } else {
            c.store.blocking().project(&t.project).await.ok().flatten().map(|p| PathBuf::from(p.workspace))
        };
        let close_run_dir = PathBuf::from(input.history["run_dir"].as_str().unwrap_or(""));
        let mut sweep_dirs: Vec<PathBuf> = Vec::new();
        if !close_run_dir.as_os_str().is_empty() {
            sweep_dirs.push(close_run_dir.clone());
            if let Some(task_dir) = close_run_dir.parent() {
                sweep_dirs.push(task_dir.to_path_buf());
                for w in &worktrees {
                    if let Some(repo) = w.get("repo").and_then(Value::as_str) {
                        sweep_dirs.push(crate::types::task_worktree_dir(task_dir, &t.id, repo));
                    }
                }
            }
        }
        if let Some(ws) = &workspace {
            sweep_dirs.push(ws.join(".sandbar/runs").join(&t.id));
        }
        sweep_dirs.sort();
        sweep_dirs.dedup();
        let sweep_refs: Vec<&Path> = sweep_dirs.iter().map(PathBuf::as_path).collect();
        let processes_stopped = crate::cli::procs::stop_processes_under(&sweep_refs, crate::cli::procs::SWEEP_BUDGET);
        let newly = c.store.blocking().close_task(&task, &close_state, input.rounds).await?;
        let act = c.store.blocking().start_activity(&task, "close", Some(input.rounds)).await?;
        let close_task_dir = if close_run_dir.as_os_str().is_empty() {
            workspace.as_ref().map(|ws| ws.join(".sandbar/runs").join(&t.id))
        } else {
            close_run_dir.parent().map(Path::to_path_buf)
        };
        let removed = match close_task_dir {
            Some(dir) if dir.is_dir() => crate::disk::remove_target_dirs(&dir),
            _ => crate::disk::Removed::nothing(),
        };
        let (build_output, removed_by_attempt) = build_output_of_close(removed, &acts);
        if removed_by_attempt.is_none() && (build_output.dirs > 0 || !build_output.problems.is_empty()) {
            c.store.blocking().set_activity_result(act, &json!({"build_output": build_output_json(&build_output, None)})).await?;
        }
        let wip_patch = close_run_dir.join("agent-wip.patch");
        let mut wip_records: Vec<Value> = Vec::new();
        let mut kept: Vec<crate::history::KeptBranch> = Vec::new();
        let mut keep_failed: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for w in worktrees.iter_mut() {
            let Some(repo) = w.get("repo").and_then(Value::as_str).map(str::to_owned) else { continue };
            w["kept_checked"] = json!(true);
            let Some(base) = w.get("base_commit").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned) else { continue };
            let wt = close_run_dir.parent().map(|p| crate::types::task_worktree_dir(p, &t.id, &repo));
            let wt = wt.filter(|p| p.join(".git").exists());
            let repo_dir = match &wt {
                Some(wt) => main_checkout_of(wt).unwrap_or_else(|| wt.clone()),
                None => match &workspace {
                    Some(ws) if ws.join(&repo).join(".git").exists() => ws.join(&repo),
                    _ => continue,
                },
            };
            let head = match &wt {
                Some(wt) => crate::project::git(wt, &["rev-parse", "HEAD"]).ok(),
                None => w.get("commit").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned),
            };
            let Some(head) = head else { continue };
            let branch = format!("sandbar/{}", t.id);
            let mut wip_branch_done = false;
            if let Some(wt) = &wt {
                match crate::worktrees::keep_uncommitted(wt, &branch, &close_state, reason.as_deref().unwrap_or("task closed"), &wip_patch) {
                    Ok(Some(k)) => {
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
                        wip_records.push(json!({"repo": repo, "branch": k.branch, "commit": k.commit, "patch": k.patch, "note": k.note}));
                        if let Some(commit) = &k.commit {
                            wip_branch_done = true;
                            w["kept"] = json!(true);
                            w["kept_branch"] = json!(branch);
                            w["kept_commit"] = json!(commit);
                            w["kept_sha"] = json!(commit);
                            kept.push(crate::history::KeptBranch { repo: repo.clone(), branch: branch.clone(), sha: commit.clone(), note: None });
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        let note = format!("keeping uncommitted work failed: {e}");
                        keep_failed.insert(repo.clone());
                        w["wip_note"] = json!(note);
                        wip_records.push(json!({"repo": repo, "note": note}));
                    }
                }
            }
            if wip_branch_done {
                continue;
            }
            if head == base {
                w["kept"] = json!(false);
                continue;
            }
            match crate::worktrees::keep_branch(&repo_dir, &branch, &head, &produced) {
                Ok(crate::worktrees::KeepOutcome::Kept { .. }) => {
                    w["kept"] = json!(true);
                    w["kept_branch"] = json!(branch);
                    w["kept_commit"] = json!(head);
                    w["kept_sha"] = json!(head);
                    kept.push(crate::history::KeptBranch { repo: repo.clone(), branch, sha: head.clone(), note: None });
                }
                Ok(crate::worktrees::KeepOutcome::NotMoved { existing }) => {
                    let note = format!("branch {branch} already existed at {existing} and was not moved: that commit was not produced by this task");
                    w["kept"] = json!(false);
                    w["kept_branch"] = json!(branch);
                    w["kept_commit"] = json!(existing);
                    w["kept_sha"] = json!(existing);
                    w["kept_task_commit"] = json!(head);
                    w["kept_note"] = json!(note);
                    kept.push(crate::history::KeptBranch { repo: repo.clone(), branch, sha: head.clone(), note: Some(note) });
                }
                Err(e) => {
                    let note = format!("keeping work on branch {branch} failed: {e}");
                    keep_failed.insert(repo.clone());
                    w["kept"] = json!(false);
                    w["kept_branch"] = json!(branch);
                    w["kept_task_commit"] = json!(head);
                    w["kept_note"] = json!(note);
                    kept.push(crate::history::KeptBranch { repo: repo.clone(), branch, sha: head.clone(), note: Some(note) });
                }
            }
        }
        if worktrees.iter().any(|w| w.get("kept_checked").is_some()) {
            c.store.blocking().set_worktrees(&task, &worktrees).await?;
        }
        let mut revoked = Vec::new();
        let mut ids: Vec<String> = input.token_ids.clone();
        for a in &acts {
            if a.kind == "agent" || a.kind == "review" {
                ids.extend(a.tokens.as_ref().map(crate::gateway::Gateway::recorded_token_ids).unwrap_or_default());
            }
        }
        ids.sort();
        ids.dedup();
        for id in &ids {
            revoked.push(format!("{id}: {}", c.gateway.revoke(id).await.unwrap_or("gateway unreachable")));
        }
        let _agent = c.store.blocking().last_activity_of_kind(&task, "agent").await?;
        let agent_out: Value = std::fs::read_to_string(PathBuf::from(input.history["run_dir"].as_str().unwrap_or("")).join("run_agent.stdout.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .unwrap_or(Value::Null);
        let agent_report = agent_out.get("report").cloned().unwrap_or(Value::Null);
        let mut unverified: Vec<String> = acts.iter().filter(|a| a.kind == "land").filter_map(|a| {
            let r = a.result.as_ref()?;
            (r.get("verification").and_then(Value::as_str) == Some(crate::history::NO_VERIFICATION_NOTE))
                .then(|| r.get("repo").and_then(Value::as_str).map(str::to_owned))
                .flatten()
        }).collect();
        unverified.sort();
        unverified.dedup();
        let facts = crate::history::HistoryFacts {
            task_id: task.clone(),
            project: input.project.clone(),
            title: input.title.clone(),
            desc: input.desc.clone(),
            spec_files: input.spec_files.clone(),
            close_state: close_state.clone(),
            cancel_reason: reason.clone(),
            stopped_for_person: stopped_for_person(&acts),
            worktrees: worktrees.iter().map(|w| (w["repo"].as_str().unwrap_or("").into(), w["branch"].as_str().unwrap_or("").into(), w["base_commit"].as_str().unwrap_or("").into(), w["commit"].as_str().map(str::to_owned))).collect(),
            rebases: rebase_facts(&acts),
            activities: acts.iter().map(|a| (a.kind.clone(), a.status.clone().unwrap_or_default(), a.elapsed_s, a.tokens.clone(), a.round)).collect(),
            agent_summary: agent_report.get("summary").and_then(Value::as_str).map(str::to_owned),
            agent_files_changed: agent_report.get("files_changed").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default(),
            agent_open_questions: agent_report.get("open_questions").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default(),
            agent_session: agent_out.get("session").and_then(Value::as_str).map(str::to_owned),
            model: crate::fallback::model_used(&acts),
            model_switches: crate::fallback::switches_of(&acts).iter().map(crate::fallback::Switch::line).collect(),
            model_rounds: crate::fallback::round_sources(&acts, &crate::fallback::declared_model(crate::fallback::recorded_declared_model(&acts), &t.model_overrides, None)),
            approved_by: approved_by(&acts),
            no_checks: input.no_checks,
            skipped: acts.iter().filter(|a| a.kind == "land" && a.status.as_deref() == Some("skipped")).filter_map(|a| a.result.as_ref().and_then(|r| r.get("repo")).and_then(Value::as_str).map(|r| (r.to_owned(), a.reason.clone().unwrap_or_default()))).collect(),
            unverified,
            review_rounds: crate::review::review_rounds(&acts),
            review_note: input.review_note.clone(),
        };
        let (w, history_error) = if input.history.is_null() {
            (
                crate::history::Written {
                    path: PathBuf::new(),
                    committed: None,
                    skipped: Some("not written: the project's workspace is gone".to_owned()),
                },
                None,
            )
        } else {
            let on_branch = (t.workflow != crate::types::MERGE_WORKFLOW_NAME)
                .then(|| {
                    let repo = input.history.get("repo").and_then(Value::as_str).filter(|r| !r.is_empty())?;
                    let branch = landing_branch(&t, repo).filter(|b| crate::types::is_bot_branch(b))?;
                    let task_dir = close_run_dir.parent()?;
                    Some(crate::history::HistoryBranch {
                        worktree: crate::types::task_worktree_dir(task_dir, &t.id, repo),
                        branch,
                    })
                })
                .flatten();
            let loc = match &input.history.get("kind").and_then(Value::as_str) {
                Some("knowledge") => crate::history::Location::Knowledge {
                    repo_dir: PathBuf::from(input.history["repo_dir"].as_str().unwrap_or("")),
                    sub_dir: PathBuf::from(input.history["sub_dir"].as_str().unwrap_or("")),
                    on_branch,
                },
                _ => crate::history::Location::Local(PathBuf::from(input.history["dir"].as_str().unwrap_or(""))),
            };
            match crate::history::write_with_kept(&facts, &loc, chrono::Utc::now(), &kept) {
                Ok(w) => (w, None),
                Err(e) => (crate::history::Written { path: PathBuf::new(), committed: None, skipped: None }, Some(format!("{e:#}"))),
            }
        };
        let mut cleanup: Vec<String> = Vec::new();
        if build_output.dirs > 0 {
            cleanup.push(match removed_by_attempt {
                Some(id) => format!("build output removed by an earlier attempt of this close ({id}): {}", build_output.line()),
                None => format!("build output removed: {}", build_output.line()),
            });
        }
        cleanup.extend(build_output.problems.iter().map(|p| format!("build output NOT removed: {p}")));
        let run_dir = PathBuf::from(input.history["run_dir"].as_str().unwrap_or(""));
        let mut repo_dirs: Vec<PathBuf> = Vec::new();
        for repo in worktree_repo_ids(&t) {
            let wt = run_dir.parent().map(|p| crate::types::task_worktree_dir(p, &t.id, &repo));
            let Some(wt) = wt.filter(|p| p.join(".git").is_file()) else {
                cleanup.push(format!("worktree {repo}: already gone"));
                continue;
            };
            let repo_dir = main_checkout_of(&wt).unwrap_or_else(|| wt.clone());
            repo_dirs.push(repo_dir.clone());
            if keep_failed.contains(&repo) {
                cleanup.push(format!("worktree {repo} NOT removed: keeping its work on sandbar/{} failed", t.id));
                continue;
            }
            match crate::worktrees::remove(&repo_dir, &wt) {
                Ok(_) => cleanup.push(format!("worktree {repo} removed, pruned")),
                Err(e) => cleanup.push(format!("worktree {repo} NOT removed: {e}")),
            }
        }
        if let Some(task_dir) = run_dir.parent() {
            for repo in worktree_repo_ids(&t) {
                match measured::remove_measured_tree(task_dir, &t.id, &repo) {
                    Ok(true) => cleanup.push(format!("measured tree {repo} removed")),
                    Ok(false) => {}
                    Err(e) => cleanup.push(format!("measured tree {repo} NOT removed: {e}")),
                }
            }
            cleanup.extend(measured::remove_measured_trees_beside(task_dir, &t.id));
        }
        let state = run_dir.join("state");
        if state.is_dir() {
            match std::fs::remove_dir_all(&state) {
                Ok(_) => cleanup.push("pi state removed".to_owned()),
                Err(e) => cleanup.push(format!("pi state NOT removed: {e}")),
            }
        }
        for repo_dir in &repo_dirs {
            let _ = crate::worktrees::prune(repo_dir);
        }
        let mut status = close_state.clone();
        if !newly {
            status = format!("{status} (already closed)");
        }
        if let Some(s) = &w.skipped {
            status = format!("{status}; history {s}");
        }
        if let Some(err) = &history_error {
            status = format!("{status}; history not written: {err}");
        }
        c.store.blocking().finish_activity(act, 0.0, &status, None, None).await?;
        let kept_json: Vec<Value> = kept.iter().map(|k| json!({
            "repo": k.repo, "branch": k.branch, "commit": k.sha, "note": k.note,
        })).collect();
        let mut recorded = json!({
            "close_state": close_state,
            "reason": reason,
            "history_path": w.path.to_string_lossy(),
            "history_committed": w.committed,
            "history_skipped": w.skipped,
            "history_error": history_error,
            "cleanup": cleanup,
            "build_output": build_output_json(&build_output, removed_by_attempt),
            "kept": kept_json,
            "wip": wip_records,
            "processes_stopped": processes_stopped,
        });
        if let Some(actor) = &input.actor {
            recorded["actor"] = json!(actor);
        }
        c.store.blocking().set_activity_result(act, &recorded).await?;
        let mut event = json!({"state": "closed", "close_state": close_state, "reason": reason, "history": w.path.to_string_lossy(), "changed": newly, "processes_stopped": recorded["processes_stopped"].clone()});
        if let Some(err) = &history_error {
            event["history_error"] = json!(err);
        }
        if let Some(actor) = &input.actor {
            event["actor"] = json!(actor);
        }
        c.events.push(&task, "task", event);
        Ok(CloseOut {
            close_state,
            reason,
            history_path: w.path.to_string_lossy().into_owned(),
            history_committed: w.committed,
            history_skipped: w.skipped,
            history_error,
            tokens_revoked: revoked,
        })
    }
}
fn rebase_facts(acts: &[crate::store::ActivityRow]) -> Vec<crate::history::HistoryRebase> {
    let text = |r: &Value, k: &str| r.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned);
    acts.iter().enumerate().filter(|(_, a)| a.kind == "rebase" && a.status.as_deref() == Some("rebased")).filter_map(|(at, a)| {
        let r = a.result.as_ref()?;
        let repo = text(r, "repo")?;
        let moved = if r.get("merge").and_then(Value::as_bool) == Some(true) { text(r, "target").or_else(|| text(r, "branch")) } else { text(r, "branch") };
        Some(crate::history::HistoryRebase {
            checks: rebase_checks(acts, at, &repo),
            repo,
            branch: moved.unwrap_or_else(|| "the landing branch".to_owned()),
            approved: text(r, "old_commit")?,
            rebased: text(r, "new_commit")?,
            onto: text(r, "onto")?,
        })
    }).collect()
}

fn rebase_checks(acts: &[crate::store::ActivityRow], at: usize, repo: &str) -> crate::history::RebaseChecks {
    let row = &acts[at];
    let tree = row.result.as_ref().and_then(|r| r.get("tree")).and_then(Value::as_str);
    let run_again = acts[at + 1..].iter().any(|a| {
        a.kind.starts_with("verify:") && a.result.as_ref().is_some_and(|r| r.get("repo").and_then(Value::as_str) == Some(repo) && r.get("tree").and_then(Value::as_str) == tree)
    });
    if run_again {
        return crate::history::RebaseChecks::RunAgain;
    }
    if row.result.as_ref().and_then(|r| r.get("checks_stand")).and_then(Value::as_bool) != Some(true) {
        return crate::history::RebaseChecks::NotRunAgain;
    }
    let earned = acts.iter().rev().find_map(|a| {
        let r = a.result.as_ref()?;
        (a.kind == "land" && r.get("repo").and_then(Value::as_str) == Some(repo)).then(|| r.get("earned_on")).flatten().and_then(Value::as_str).map(str::to_owned)
    });
    crate::history::RebaseChecks::Stood { earned_on: earned.unwrap_or_else(|| row.result.as_ref().and_then(|r| r.get("old_commit")).and_then(Value::as_str).unwrap_or_default().to_owned()) }
}

fn build_output_of_close(removed: crate::disk::Removed, prior: &[crate::store::ActivityRow]) -> (crate::disk::Removed, Option<i64>) {
    if removed.dirs > 0 || removed.bytes > 0 || !removed.problems.is_empty() {
        return (removed, None);
    }
    for a in prior.iter().rev().filter(|a| a.kind == "close") {
        let Some(b) = a.result.as_ref().and_then(|r| r.get("build_output")) else { continue };
        let dirs = b.get("dirs").and_then(Value::as_u64).unwrap_or(0) as usize;
        let bytes = b.get("bytes").and_then(Value::as_u64).unwrap_or(0);
        if dirs == 0 && bytes == 0 {
            continue;
        }
        let problems: Vec<String> = b.get("problems").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default();
        return (crate::disk::Removed { dirs, bytes, problems }, Some(a.id));
    }
    (removed, None)
}
fn build_output_json(b: &crate::disk::Removed, removed_by_attempt: Option<i64>) -> Value {
    json!({
        "dirs": b.dirs,
        "bytes": b.bytes,
        "removed": crate::disk::human_bytes(b.bytes),
        "problems": b.problems,
        "earlier_attempt": removed_by_attempt,
    })
}
pub fn close_decision(requested: &str, reason: Option<&str>, all_landed: bool, landed: &[String]) -> (String, Option<String>) {
    match requested {
        "completed" if all_landed => ("completed".to_owned(), reason.map(str::to_owned)),
        "completed" => ("canceled".to_owned(), Some(format!("landing recorded no commit for every landed worktree ({})", if landed.is_empty() { "none was handed to close".to_owned() } else { landed.join(", ") }))),
        other => (other.to_owned(), reason.map(str::to_owned)),
    }
}
