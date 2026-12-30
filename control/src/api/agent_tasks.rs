use super::*;



#[derive(Deserialize)]
pub(super) struct AgentPostTask {
    title: String,
    #[serde(default)]
    desc: String,
    #[serde(default)]
    workflow: Option<String>,
    #[serde(default)]
    repos: Vec<String>,
}

pub(crate) fn session_task_identity(session: &crate::store::SessionRow) -> (String, Option<String>) {
    if session.kind == "bot" {
        let name = session.bot_name.clone().or_else(|| Some(session.title.clone())).unwrap_or_default();
        (name.clone(), Some(name))
    } else {
        (format!("session:{}", session.id), None)
    }
}

pub(crate) fn bot_name_refusal(store: &Store, project: &str, name: &str) -> Option<ApiFault> {
    match store.bot_by_name(project, name) {
        Ok(Some(_)) => Some(ApiFault::new(StatusCode::CONFLICT, "bot-name-taken", format!("a bot named {name:?} already exists in project {project:?}"))),
        Ok(None) => None,
        Err(e) => Some(ApiFault::new(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string())),
    }
}

pub(crate) async fn open_task_as_session(s: &Arc<ApiState>, session: &crate::store::SessionRow, title: &str, description: &str, workflow: Option<&str>, repos: Vec<String>) -> Result<Value, ApiFault> {
    open_task_as_session_jira(s, session, title, description, workflow, repos, None).await
}

pub(crate) async fn open_task_as_session_jira(s: &Arc<ApiState>, session: &crate::store::SessionRow, title: &str, description: &str, workflow: Option<&str>, repos: Vec<String>, jira: Option<String>) -> Result<Value, ApiFault> {
    let (created_by, owner) = session_task_identity(session);
    create_task(s, NewTask { jira,
        project: session.project.clone(),
        title: title.to_owned(),
        desc: description.to_owned(),
        spec_files: Vec::new(),
        tags: Vec::new(),
        model_overrides: Value::Null,
        workflow: workflow.map(str::to_owned),
        repos,
        created_by,
        owner,
    }).await
}

pub(super) async fn agent_post_task(State(s): State<Arc<ApiState>>, Extension(session): Extension<crate::store::SessionRow>, Json(b): Json<AgentPostTask>) -> Response {
    match open_task_as_session(&s, &session, &b.title, &b.desc, b.workflow.as_deref(), b.repos).await {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => e.response(),
    }
}

#[derive(Deserialize, Default)]
pub(super) struct AgentListQuery {
    #[serde(default)]
    limit: Option<usize>,
}

fn task_detail_of(wf: Option<&Value>) -> Option<String> {
    wf.and_then(|w| w.get("detail")).and_then(Value::as_str).map(str::trim).filter(|d| !d.is_empty()).map(str::to_owned)
}

pub(crate) fn land_wait_step(acts: &[crate::store::ActivityRow]) -> Option<String> {
    let last = acts.last()?;
    if last.kind != "land" || last.status.is_some() {
        return None;
    }
    last.reason.clone().filter(|r| !r.trim().is_empty())
}

pub(super) fn task_detail(wf: Option<&Value>, acts: &[crate::store::ActivityRow]) -> Option<String> {
    land_wait_step(acts).or_else(|| task_detail_of(wf))
}

fn task_resuming_of(wf: Option<&Value>) -> Option<Value> {
    wf.and_then(|w| w.get("resuming")).filter(|r| !r.is_null()).cloned()
}

pub(super) fn session_task_row(t: &TaskRow, state: &str, wf: Option<&Value>, acts: &[crate::store::ActivityRow]) -> Value {
    let mut row = json!({"id": t.id, "title": t.title, "state": state, "created_by": t.created_by, "owner": t.owner, "reason": task_reason(acts), "waiting_for": wait_kind_of(acts, wf)});
    if let Some(d) = task_detail(wf, acts) {
        row["detail"] = json!(d);
    }
    if let Some(r) = task_resuming_of(wf) {
        row["resuming"] = r;
    }
    row
}

fn wait_kind_of(acts: &[crate::store::ActivityRow], wf: Option<&Value>) -> Value {
    json!(waiting_for(acts, said_by_run(wf)).map(WaitKind::as_str))
}

pub(super) fn session_task_view(t: &TaskRow, state: &str, wf: Option<&Value>, acts: &[crate::store::ActivityRow]) -> Value {
    let mut view = json!({"id": t.id, "state": state, "close_state": t.close_state, "reason": task_reason(acts), "waiting_for": wait_kind_of(acts, wf)});
    if let Some(d) = task_detail(wf, acts) {
        view["detail"] = json!(d);
    }
    if let Some(r) = task_resuming_of(wf) {
        view["resuming"] = r;
    }
    view
}

pub(crate) async fn list_tasks_as_session(s: &Arc<ApiState>, session: &crate::store::SessionRow, limit: usize) -> Result<Value, ApiFault> {
    let rows = s.store.blocking().open_tasks_of(&session.project, limit).await.map_err(|e| ApiFault::new(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()))?;
    let ids: Vec<String> = rows.iter().map(|t| t.id.clone()).collect();
    let mut acts_by_task = s.store.blocking().activities_of_tasks(&ids).await.map_err(|e| ApiFault::new(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()))?;
    let mut out = Vec::new();
    for t in rows {
        let acts = acts_by_task.remove(&t.id).unwrap_or_default();
        let (state, wf) = derive_state_acts(s, &t, Some(&acts)).await;
        out.push(session_task_row(&t, &state, wf.as_ref(), &acts));
    }
    Ok(json!(out))
}

pub(super) async fn agent_list_tasks(State(s): State<Arc<ApiState>>, Extension(session): Extension<crate::store::SessionRow>, Query(q): Query<AgentListQuery>) -> Response {
    match list_tasks_as_session(&s, &session, q.limit.unwrap_or(100)).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.response(),
    }
}

pub(crate) fn task_reason(acts: &[crate::store::ActivityRow]) -> Option<String> {
    if let Some(close) = acts.iter().rev().find(|a| a.kind == "close") {
        return close.result.as_ref().and_then(|v| v.get("reason")).and_then(Value::as_str).filter(|r| !r.trim().is_empty()).map(str::to_owned);
    }
    open_wait(acts)?;
    let wait = wait_reason(acts);
    match handed_back_line(acts) {
        Some(line) => Some(match wait {
            Some(rest) => format!("{line}\n{rest}"),
            None => line,
        }),
        None => wait,
    }
}

fn wait_reason(acts: &[crate::store::ActivityRow]) -> Option<String> {
    let at = open_wait(acts)?;
    let start = acts[..at].iter().rposition(|a| a.kind == "approval").map_or(0, |p| p + 1);
    let wait = acts[at].reason.clone().filter(|r| !r.trim().is_empty());
    let Some(row) = acts[start..at].iter().rev().find(|a| matches!(a.kind.as_str(), "agent" | "review" | "land" | "rebase")) else {
        return wait;
    };
    let status = row.status.as_deref();
    match row.kind.as_str() {
        "agent" if status != Some("done") => {
            let words = round_words(row).or(wait)?;
            Some(if status == Some("failed") { crate::types::round_did_not_finish(&words) } else { words })
        }
        "review" if status != Some("done") => {
            let words = round_words(row).or(wait)?;
            Some(crate::types::review_did_not_finish(&words))
        }
        "land" if !matches!(status, Some("green" | "landed" | "already-landed")) => row_words(row).or(wait),
        "rebase" if matches!(status, Some("conflict" | "error" | "unresolved")) => row_words(row).or(wait),
        _ => wait,
    }
}

pub(crate) fn handed_back_line(acts: &[crate::store::ActivityRow]) -> Option<String> {
    let r = acts.iter().rev().find(|a| a.kind == "owner")?.result.as_ref()?;
    let actor = r.get("actor").and_then(Value::as_str)?;
    let mine = actor != "host" && r.get("from").and_then(Value::as_str) == Some(actor) && matches!(r.get("to"), None | Some(Value::Null));
    (mine && r.get("why").and_then(Value::as_str).is_some_and(|w| !w.trim().is_empty()))
        .then(|| r.get("line").and_then(Value::as_str).filter(|l| !l.trim().is_empty()).map(str::to_owned))
        .flatten()
}

fn round_words(row: &crate::store::ActivityRow) -> Option<String> {
    let result = row.result.as_ref();
    let report = result.and_then(|r| r.get("report")).filter(|r| r.is_object());
    if let Some(report) = report {
        let words = crate::types::report_words_with_questions(report);
        if !words.trim().is_empty() {
            return Some(words);
        }
    }
    row.reason.clone().filter(|r| !r.trim().is_empty()).or_else(|| {
        result.and_then(|r| ["reason", "error", "summary"].iter().find_map(|k| r.get(*k).and_then(Value::as_str).map(str::trim).filter(|w| !w.is_empty()).map(str::to_owned)))
    })
}

fn row_words(row: &crate::store::ActivityRow) -> Option<String> {
    row.reason.clone().filter(|r| !r.trim().is_empty()).or_else(|| round_words(row))
}

pub(crate) async fn show_task_as_session(s: &Arc<ApiState>, session: &crate::store::SessionRow, id: &str) -> Result<Value, ApiFault> {
    let Some(t) = s.store.blocking().task(id).await.ok().flatten().filter(|t| t.project == session.project) else {
        return Err(ApiFault::new(StatusCode::NOT_FOUND, "task-not-found", format!("task {id:?} does not exist in project {:?}", session.project)));
    };
    let (state, wf) = derive_state(s, &t).await;
    let acts = s.store.blocking().activities_of(id).await.unwrap_or_default();
    Ok(session_task_view(&t, &state, wf.as_ref(), &acts))
}

pub(super) async fn agent_get_task(State(s): State<Arc<ApiState>>, Extension(session): Extension<crate::store::SessionRow>, AxumPath(id): AxumPath<String>) -> Response {
    match show_task_as_session(&s, &session, &id).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.response(),
    }
}

pub(super) async fn agent_unknown_endpoint(Extension(_session): Extension<crate::store::SessionRow>) -> Response {
    err(StatusCode::FORBIDDEN, "session-token-refused", "a session token may only use GET and POST /v1/agent/tasks; it never approves, rejects, cancels or stops a task: a bot signs and cancels a task it owns through `bot_action` in its own session, and a person decides the rest")
}
