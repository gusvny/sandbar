use super::*;



pub(super) async fn list_projects(State(s): State<Arc<ApiState>>) -> Response {
    list_projects_response(&s.store).await
}

pub(super) async fn list_projects_response(store: &Store) -> Response {
    match store.blocking().projects().await {
        Ok(rows) => (StatusCode::OK, Json(rows)).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    }
}

#[derive(Deserialize)]
pub(super) struct PostProject {
    workspace: String,
}

pub(super) async fn post_project(State(s): State<Arc<ApiState>>, Json(b): Json<PostProject>) -> Response {
    let loaded = match project::load_workspace(Path::new(&b.workspace)) {
        Ok(l) => l,
        Err(r) => return err(StatusCode::BAD_REQUEST, "project-refused", r.to_string()),
    };
    let known = loaded.clone();
    let outcome = s.store.blocking().run(move |store| project::admit_registration(store, &known)).await;
    if let Err(f) = outcome.map_err(|e| ApiFault::new(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string())).and_then(|r| r.map_err(admit_fault)) {
        return f.response();
    }
    (StatusCode::OK, Json(project_view(&loaded))).into_response()
}

pub(super) fn admit_fault(r: project::Refusal) -> ApiFault {
    if r.check == "store" {
        ApiFault::new(StatusCode::INTERNAL_SERVER_ERROR, "store", r.reason)
    } else {
        ApiFault::new(StatusCode::BAD_REQUEST, "project-refused", r.to_string())
    }
}

pub(super) async fn admitted(s: &Arc<ApiState>, loaded: &LoadedProject) -> Result<(), ApiFault> {
    let known = loaded.clone();
    let outcome = s.store.blocking().run(move |store| project::admit(store, &known)).await;
    outcome.map_err(|e| ApiFault::new(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string())).and_then(|r| r.map_err(admit_fault))
}

pub(super) fn project_view(l: &LoadedProject) -> Value {
    json!({
        "id": l.name,
        "name": l.name,
        "workspace": l.workspace,
        "file": l.file,
        "repo": l.repo,
        "commit": l.commit,
        "branch": l.branch,
        "overrides": l.overrides,
        "session_role": l.project.sessions.as_ref().and_then(|s| s.role.clone()),
        "bot_role": crate::roles::bot_role_id(&l.project),
        "bot_role_source": match crate::roles::declared_bot_role(&l.project) {
            Some(_) => json!(l.file),
            None => json!("built-in"),
        },
        "roles": crate::roles::summaries(l),
        "project": l.project,
        "warnings": l.warnings(),
    })
}

pub(super) async fn get_project(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>) -> Response {
    let Some(p) = s.store.blocking().project(&id).await.ok().flatten() else {
        return err(StatusCode::NOT_FOUND, "project-not-found", format!("project {id:?} is not registered"));
    };
    match project::load_workspace(Path::new(&p.workspace)) {
        Ok(l) if l.name == id => match admitted(&s, &l).await {
            Ok(()) => (StatusCode::OK, Json(project_view(&l))).into_response(),
            Err(f) => f.response(),
        },
        Ok(l) => err(StatusCode::CONFLICT, "project-rename", format!("the workspace now declares project {:?}, not {id:?}", l.name)),
        Err(r) => err(StatusCode::BAD_REQUEST, "project-refused", format!("the project file can no longer be loaded: {r}")),
    }
}

#[derive(Deserialize, Default)]
pub(super) struct RemoveQuery {
    #[serde(default)]
    force: Option<String>,
}

pub(super) fn removal_refusal(id: &str, workspace: &str, open_ids: &[String], workspace_gone: Option<&str>) -> String {
    let listed = open_ids.join(", ");
    let because = match workspace_gone {
        Some(why) => format!(" and its workspace {workspace} can no longer be loaded ({why}), so they cannot close with history"),
        None => String::new(),
    };
    let way_out = if workspace_gone.is_some() {
        "pass ?force=true to close them as canceled without history and remove the project"
    } else {
        "close or cancel them first, or pass --force"
    };
    format!("project {id:?} has {} open task(s): {listed}{because}; {way_out}", open_ids.len())
}

pub(super) async fn delete_project(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>, Query(q): Query<RemoveQuery>) -> Response {
    let force = q.force.as_deref().is_some_and(|f| f == "true" || f == "1");
    let Some(p) = s.store.blocking().project(&id).await.ok().flatten() else {
        return err(StatusCode::NOT_FOUND, "project-not-found", format!("project {id:?} is not registered"));
    };
    let tasks = match s.store.blocking().tasks(Some(&id), None, 1000).await {
        Ok(t) => t,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    };
    let open: Vec<TaskRow> = tasks.iter().filter(|t| t.close_state.is_none()).cloned().collect();
    let workspace_gone = project::load_workspace(Path::new(&p.workspace)).err().map(|r| r.to_string());
    if !open.is_empty() && !force {
        let ids = open.iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        return err(StatusCode::CONFLICT, "project-has-open-tasks", removal_refusal(&id, &p.workspace, &ids, workspace_gone.as_deref()));
    }
    let mut canceled = Vec::new();
    let mut without_history = Vec::new();
    let mut failed = Vec::new();
    for t in &open {
        let w = t.workflow_id.clone().unwrap_or_default();
        if !w.is_empty() {
            let _ = s.temporal.get_workflow_handle::<Quickdev>(w.as_str()).cancel(WorkflowCancelOptions::default()).await;
        }
        let ctx = crate::activities::Ctx { store: s.store.clone(), events: s.events.clone(), gateway: s.gateway.clone(), gateway_proxy: s.gateway_proxy.clone(), data_dir: s.data_dir.clone() };
        let reason = format!("project {id} removed (--force)");
        let (history, no_checks, kept_none) = match history_for_task(&ctx, t).await {
            Ok((history, no_checks)) => (history, no_checks, false),
            Err(_) if workspace_gone.is_some() => (Value::Null, false, true),
            Err(e) => {
                failed.push(format!("{}: {e}", t.id));
                continue;
            }
        };
        let closed = crate::activities::perform_close(&ctx, close_input_of(t, "canceled", Some(reason.clone()), history, no_checks, None)).await;
        match closed {
            Ok(_) => {
                if kept_none {
                    without_history.push(t.id.clone());
                }
                canceled.push(t.id.clone())
            }
            Err(e) => failed.push(format!("{}: {e}", t.id)),
        }
    }
    if !failed.is_empty() {
        return err(StatusCode::CONFLICT, "project-cancel-failed", format!("project {id:?} not removed; these open tasks could not be canceled: {}", failed.join("; ")));
    }
    match s.store.blocking().delete_project(&id).await {
        Ok(true) => {
            let runs = Path::new(&p.workspace).join(".sandbar/runs");
            let processes_stopped = crate::cli::procs::stop_processes_under(&[runs.as_path()], Duration::from_secs(2));
            s.events.push(&id, "project", json!({"state": "removed", "canceled": canceled, "without_history": without_history, "processes_stopped": processes_stopped}));
            (StatusCode::OK, Json(json!({"id": id, "removed": true, "canceled": canceled, "without_history": without_history, "processes_stopped": processes_stopped}))).into_response()
        }
        Ok(false) => err(StatusCode::CONFLICT, "project-has-open-tasks", format!("project {id:?} gained an open task while it was being removed; nothing removed")),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    }
}
