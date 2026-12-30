use super::*;


pub(super) fn stops_a_round(state: &str, wf_state: Option<&Value>) -> bool {
    matches!(state, "running" | "rework")
        && wf_state.and_then(|v| v.get("round_active")).and_then(Value::as_bool).unwrap_or(false)
}

pub(crate) fn write_stop_marker(run_dir: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(run_dir)?;
    let marker = run_dir.join("stop");
    std::fs::write(&marker, "stopped by a person")?;
    Ok(marker)
}

pub(super) async fn stop_round(c: &crate::activities::Ctx, t: &TaskRow, state: &str, wf_state: Option<&Value>) -> Result<PathBuf, ApiFault> {
    if !stops_a_round(state, wf_state) {
        api_fail!(StatusCode::CONFLICT, "no-round-running", format!("cannot stop task {}: no agent or review round is running ({state}); cancel it to close it as canceled", t.id));
    }
    let run_dir = match history_for_task(c, t).await {
        Ok((history, _)) => history.get("run_dir").and_then(Value::as_str).map(PathBuf::from),
        Err(e) => api_fail!(StatusCode::INTERNAL_SERVER_ERROR, "history", format!("cannot locate the task's run directory: {e}")),
    };
    let Some(run_dir) = run_dir else { api_fail!(StatusCode::INTERNAL_SERVER_ERROR, "stop", "the task has no run directory") };
    let marker = match write_stop_marker(&run_dir) {
        Ok(m) => m,
        Err(e) => api_fail!(StatusCode::INTERNAL_SERVER_ERROR, "stop", format!("cannot ask the round to stop: {e}")),
    };
    c.events.push(&t.id, "task", json!({"state": "stop-requested", "reason": "stopped by a person"}));
    Ok(marker)
}

pub(super) async fn stop_round_for_cancel(c: &crate::activities::Ctx, t: &TaskRow, state: &str, wf_state: Option<&Value>) -> Option<ApiFault> {
    if !stops_a_round(state, wf_state) {
        return None;
    }
    stop_round(c, t, state, wf_state).await.err()
}

pub(super) async fn stop_task(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>, headers: HeaderMap) -> Response {
    let actor = actor_from_headers(&headers);
    let (store, check_id, check_actor) = (s.store.clone(), id.clone(), actor.clone());
    if let Some(e) = on_store_fault(&s.store, move |store| authorized_task(store, &check_id, &check_actor, "stop")).await.err().map(ApiFault::response) {
        return e;
    }
    let _ = store;
    let open_id = id.clone();
    let t = match on_store_fault(&s.store, move |store| open_task_or_refusal(store, &open_id)).await {
        Ok(t) => t,
        Err(e) => return e.response(),
    };
    let (state, wf_state) = derive_state(&s, &t).await;
    let ctx = ctx_of(&s);
    match stop_round(&ctx, &t, &state, wf_state.as_ref()).await {
        Ok(_) => {
            match s.store.blocking().start_activity(&id, "stop", None).await {
                Ok(act) => {
                    let _ = s.store.blocking().finish_activity(act, 0.0, "requested", None, None).await;
                    let _ = s.store.blocking().set_activity_result(act, &json!({"actor": actor, "reason": "stopped by a person"})).await;
                }
                Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
            }
            (StatusCode::OK, Json(json!({"id": id, "state": state, "stop": "requested", "reason": "stopped by a person", "actor": actor}))).into_response()
        }
        Err(e) => e.response(),
    }
}

fn worktree_of(t: &TaskRow, repo: &str, workspace: &Path, run_dir: &Path) -> PathBuf {
    let task_dir = if run_dir.as_os_str().is_empty() {
        workspace.join(".sandbar/runs").join(&t.id)
    } else {
        run_dir.parent().map(Path::to_path_buf).unwrap_or_else(|| workspace.join(".sandbar/runs").join(&t.id))
    };
    let wt = crate::types::task_worktree_dir(&task_dir, &t.id, repo);
    if wt.join(".git").exists() {
        return wt;
    }
    let main = workspace.join(repo);
    if main.join(".git").exists() {
        return main;
    }
    wt
}

pub(super) fn landed_changes(t: &TaskRow, workspace: &Path, run_dir: &Path) -> Option<Vec<(String, String)>> {
    let mut out = Vec::new();
    let mut changed = 0;
    for w in t.worktrees.as_array()? {
        let repo = w.get("repo").and_then(Value::as_str)?;
        let branch = w.get("branch").and_then(Value::as_str)?;
        let base = w.get("base_commit").and_then(Value::as_str).unwrap_or("");
        let worktree = worktree_of(t, repo, workspace, run_dir);
        let commit = w
            .get("commit")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| worktree.join(".git").exists().then(|| crate::project::git(&worktree, &["rev-parse", "HEAD"]).ok()).flatten())?;
        if commit == base {
            continue;
        }
        changed += 1;
        let sha = crate::activities::check::already_landed(&worktree, branch, &commit, Some(&t.id)).ok().flatten()?;
        out.push((repo.to_owned(), sha));
    }
    (changed > 0).then_some(out)
}

async fn workspace_for(c: &crate::activities::Ctx, t: &TaskRow) -> anyhow::Result<PathBuf> {
    let p = c.store.blocking().project(&t.project).await?.with_context(|| format!("project {:?} is not registered", t.project))?;
    let loaded = project::load_workspace(Path::new(&p.workspace)).map_err(|r| anyhow::anyhow!("{r}"))?;
    Ok(PathBuf::from(loaded.workspace))
}

async fn wait_landing_settled(s: &Arc<ApiState>, id: &str, workspace: &Path, run_dir: &Path, secs: u64) {
    for _ in 0..secs * 10 {
        let Some(t) = s.store.blocking().task(id).await.ok().flatten() else { return };
        if t.close_state.is_some() {
            return;
        }
        let land_running = s.store.blocking().activities_of(id).await.ok().is_some_and(|acts| acts.iter().any(|a| a.kind == "land" && a.status.is_none()));
        if !land_running && landed_changes(&t, workspace, run_dir).is_some() {
            return;
        }
        let (state, _) = derive_state(s, &t).await;
        if state != "landed" {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

pub(super) async fn close_after_cancel(
    c: &crate::activities::Ctx,
    t: &TaskRow,
    workspace: &Path,
    history: Value,
    no_checks: bool,
    actor: &str,
    canceled_reason: String,
) -> anyhow::Result<crate::types::CloseOut> {
    let run_dir = PathBuf::from(history["run_dir"].as_str().unwrap_or(""));
    if let Some(landed) = landed_changes(t, workspace, &run_dir) {
        for (repo, sha) in &landed {
            c.store.blocking().set_worktree_commit(&t.id, repo, sha).await?;
        }
        let mut input = close_input_of(t, "completed", Some(CANCEL_AFTER_LANDING_NOTE.to_owned()), history, no_checks, Some(actor.to_owned()));
        input.landed = landed;
        crate::activities::perform_close(c, input).await
    } else {
        crate::activities::perform_close(c, close_input_of(t, "canceled", Some(canceled_reason), history, no_checks, Some(actor.to_owned()))).await
    }
}

pub(super) async fn cancel_task(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>, headers: HeaderMap) -> Response {
    let actor = actor_from_headers(&headers);
    match cancel_as(&s, &id, &actor, &format!("POST /v1/tasks/{id}/cancel")).await {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => e.response(),
    }
}

pub(crate) async fn cancel_as(s: &Arc<ApiState>, id: &str, actor: &str, through: &str) -> Result<Value, ApiFault> {
    let (check_id, check_actor) = (id.to_owned(), actor.to_owned());
    on_store_fault(&s.store, move |store| authorized_task(store, &check_id, &check_actor, "cancel")).await?;
    let open_id = id.to_owned();
    let t = on_store_fault(&s.store, move |store| open_task_or_refusal(store, &open_id)).await?;
    let ctx = ctx_of(s);
    let (state, _wf_state) = derive_state(s, &t).await;
    if let Err(who) = claim(&s.decided, id, "cancel") {
        api_fail!(StatusCode::CONFLICT, "task-already-decided", who);
    }
    let Some(w) = t.workflow_id.clone() else {
        release(&s.decided, id);
        api_fail!(StatusCode::CONFLICT, "task-not-started", format!("task {id} has no workflow yet"));
    };
    let workspace = match workspace_for(&ctx, &t).await {
        Ok(w) => w,
        Err(e) => {
            release(&s.decided, id);
            api_fail!(StatusCode::INTERNAL_SERVER_ERROR, "workspace", format!("cannot locate the task's workspace: {e}"));
        }
    };
    let (history, no_checks) = match history_for_task(&ctx, &t).await {
        Ok(h) => h,
        Err(e) => {
            release(&s.decided, id);
            api_fail!(StatusCode::INTERNAL_SERVER_ERROR, "history", format!("cannot locate the task's run directory: {e}"));
        }
    };
    let run_dir = PathBuf::from(history["run_dir"].as_str().unwrap_or(""));
    if state == "landed" {
        wait_landing_settled(s, id, &workspace, &run_dir, 60).await;
    }
    let Some(t) = s.store.blocking().task(id).await.ok().flatten() else {
        release(&s.decided, id);
        api_fail!(StatusCode::NOT_FOUND, "task-not-found", format!("task {id:?} does not exist"));
    };
    if let Some(c) = t.close_state.clone() {
        release(&s.decided, id);
        let reason = s.store.blocking().activities_of(id).await.ok().as_deref().and_then(task_reason);
        return Ok(json!({"id": id, "state": "closed", "close_state": c, "reason": reason}));
    }
    let (state, wf_state) = derive_state(s, &t).await;
    if let Some(e) = stop_round_for_cancel(&ctx, &t, &state, wf_state.as_ref()).await {
        s.events.push(id, "task", json!({"state": "stop-request-failed", "error": e.code, "message": e.message}));
    }
    let said = format!("cancelled through {through}");
    let opts = WorkflowCancelOptions::builder().reason(said.clone()).build();
    if let Err(e) = handle(&s.temporal, &w).cancel(opts).await {
        release(&s.decided, id);
        api_fail!(StatusCode::INTERNAL_SERVER_ERROR, "temporal", format!("cannot cancel workflow {w}: {e}"));
    }
    s.events.push(id, "task", json!({"state": "cancel-requested", "workflow_id": w, "actor": actor}));
    let h = handle(&s.temporal, &w);
    let mut ended = false;
    for _ in 0..30 {
        match h.describe(WorkflowDescribeOptions::default()).await {
            Ok(d) if format!("{:?}", d.status()) != "Running" => {
                ended = true;
                break;
            }
            Ok(_) => {}
            Err(_) => {
                ended = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    if let Some(c) = s.store.blocking().task(id).await.ok().flatten().and_then(|t| t.close_state) {
        release(&s.decided, id);
        let reason = s.store.blocking().activities_of(id).await.ok().as_deref().and_then(task_reason);
        return Ok(json!({"id": id, "state": "closed", "close_state": c, "reason": reason}));
    }
    let t = s.store.blocking().task(id).await.ok().flatten().unwrap_or(t);
    let reason = format!("{said}{}", if ended { "" } else { " (workflow still winding down)" });
    let closed = close_after_cancel(&ctx, &t, &workspace, history, no_checks, actor, reason).await;
    release(&s.decided, id);
    match closed {
        Ok(c) => Ok(json!({"id": id, "state": "closed", "close_state": c.close_state, "reason": c.reason, "history": c.history_path, "history_error": c.history_error})),
        Err(e) => Err(ApiFault::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "close",
            format!("cancel sent, but closing the task failed: {e}; reconciliation will retry"),
        )),
    }
}
