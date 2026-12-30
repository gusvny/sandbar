use super::*;

pub(crate) async fn front_task(AxumPath(id): AxumPath<String>, headers: HeaderMap, State(s): State<Arc<ApiState>>) -> Response {
    match front_as(&s, &id, &actor_from_headers(&headers)).await {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(f) => f.response(),
    }
}

pub(crate) async fn front_as(s: &Arc<ApiState>, id: &str, actor: &str) -> Result<Value, ApiFault> {
    let (check_id, check_actor) = (id.to_owned(), actor.to_owned());
    let t = on_store_fault(&s.store, move |store| authorized_task(store, &check_id, &check_actor, "move to the front of")).await?;
    if let Some(c) = &t.close_state {
        api_fail!(StatusCode::CONFLICT, "task-closed", format!("task {id} is closed ({c}): a closed task is not in a queue"));
    }
    let (move_id, move_actor, project) = (id.to_owned(), actor.to_owned(), t.project.clone());
    let moved = on_store_fault(&s.store, move |store| {
        let max = crate::subscriptions::configs_for(store).get(&project).map(|c| c.max_running_tasks).unwrap_or_default();
        store.move_to_front(&move_id, &move_actor, max).map_err(|e| ApiFault::new(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()))
    })
    .await?;
    let Some(moved) = moved else {
        let (state, _) = derive_state(s, &t).await;
        let where_it_is = if state == "queued" {
            "waits for its landing branch's merge ticket, not for a free round: there is no line to move it to the front of".to_owned()
        } else {
            format!("is {state}, not waiting in a queue: only a queued task can be moved to the front")
        };
        api_fail!(StatusCode::CONFLICT, "task-not-queued", format!("task {id} {where_it_is}"));
    };
    for (i, passed) in moved.passed.iter().enumerate() {
        s.events.push(passed, "task", json!({"state": "queued", "place": i + 2, "passed_by": id}));
    }
    s.events.push(id, "task", json!({"state": "queued", "front": true, "actor": actor, "activity_id": moved.activity, "passed": moved.passed.len()}));
    let mut v = task_view(s, &t, None, None, None, &mut Projects::default(), false).await.view;
    v["front"] = json!({"activity_id": moved.activity, "priority": moved.priority, "place": moved.place, "passed": moved.passed});
    Ok(v)
}
