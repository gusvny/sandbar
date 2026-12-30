use super::*;



pub(super) fn reopen_plan(store: &Store, id: &str, actor: &str) -> Result<(TaskRow, NewTask), ApiFault> {
    let Some(t) = store.task(id).ok().flatten() else {
        return Err(ApiFault::new(StatusCode::NOT_FOUND, "task-not-found", format!("task {id:?} does not exist")));
    };
    if let Some(fault) = authority_refusal(actor, t.owner.as_deref(), t.workflow == crate::types::MERGE_WORKFLOW_NAME, &t.id, "reopen") {
        return Err(fault);
    }
    if t.close_state.is_none() {
        return Err(ApiFault::new(
            StatusCode::CONFLICT,
            "task-open",
            format!("task {id} is open; reopen is for a closed task — continue it (POST /v1/tasks/{{id}}/continue) or reject it"),
        ));
    }
    if t.workflow == crate::types::MERGE_WORKFLOW_NAME {
        return Err(ApiFault::new(
            StatusCode::CONFLICT,
            "merge-ticket-reopened-by-merge-new",
            format!("task {id} is a merge ticket; a new one is opened with `sandbar merge new --project {} --owner {}`", t.project, crate::types::bot_name_of_branch(&merge_ticket_branch(&t)).unwrap_or("<bot>")),
        ));
    }
    let (created_by, owner) = if actor == "host" { ("host".to_owned(), None) } else { (actor.to_owned(), Some(actor.to_owned())) };
    let strings = |v: &Value| v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect::<Vec<_>>()).unwrap_or_default();
    let new = NewTask { jira: None,
        project: t.project.clone(),
        title: t.title.clone(),
        desc: t.desc.clone(),
        spec_files: strings(&t.spec_files),
        tags: strings(&t.tags),
        model_overrides: t.model_overrides.clone(),
        workflow: Some(t.workflow.clone()),
        repos: Vec::new(),
        created_by,
        owner,
    };
    Ok((t, new))
}

pub(super) fn record_reopen(store: &Store, id: &str, actor: &str, new_id: &str, from_close_state: Option<&str>) -> anyhow::Result<()> {
    let act = store.start_activity(id, "reopen", None)?;
    store.finish_activity(act, 0.0, "reopened", None, None)?;
    store.set_activity_result(act, &json!({"actor": actor, "reopened_as": new_id, "from_close_state": from_close_state}))
}

pub(super) async fn reopen_task(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>, headers: HeaderMap) -> Response {
    let actor = actor_from_headers(&headers);
    let (plan_id, plan_actor) = (id.clone(), actor.clone());
    let (from, new) = match on_store_fault(&s.store, move |store| reopen_plan(store, &plan_id, &plan_actor)).await {
        Ok(x) => x,
        Err(e) => return e.response(),
    };
    let created = match create_task(&s, new).await {
        Ok(v) => v,
        Err(e) => return e.response(),
    };
    let new_id = created["id"].as_str().unwrap_or("").to_owned();
    let (rec_id, rec_actor, rec_new, rec_close) = (id.clone(), actor.clone(), new_id.clone(), from.close_state.clone());
    if let Err(e) = on_store_anyhow(&s.store, move |store| record_reopen(store, &rec_id, &rec_actor, &rec_new, rec_close.as_deref())).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string());
    }
    s.events.push(&id, "task", json!({"state": "reopened", "reopened_as": new_id, "actor": actor}));
    let mut v = created;
    v["reopened_from"] = json!(id);
    v["actor"] = json!(actor);
    (StatusCode::OK, Json(v)).into_response()
}
