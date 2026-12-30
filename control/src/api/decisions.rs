use super::*;



async fn wait_closed(s: &Arc<ApiState>, id: &str, secs: u64) -> Option<String> {
    for _ in 0..secs * 2 {
        let c = s.store.blocking().task(id).await.ok().flatten().and_then(|t| t.close_state);
        if c.is_some() {
            return c;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    None
}

pub(super) fn decision_precheck(t: Option<TaskRow>, id: &str, _who: &str) -> Result<(TaskRow, String), ApiFault> {
    let Some(t) = t else {
        return Err(ApiFault::new(StatusCode::NOT_FOUND, "task-not-found", format!("task {id:?} does not exist")));
    };
    if let Some(c) = &t.close_state {
        return Err(ApiFault::new(StatusCode::CONFLICT, "task-closed", format!("task {id} is already closed ({c})")));
    }
    let Some(w) = t.workflow_id.clone() else {
        return Err(ApiFault::new(StatusCode::CONFLICT, "task-not-started", format!("task {id} has no workflow yet")));
    };
    Ok((t, w))
}

pub(super) fn not_waiting_refusal(id: &str, who: &str, state: &str, required: bool) -> ApiFault {
    let why = if !required { "its workflow does not ask for approval".to_owned() } else { format!("the task is {state}, not waiting for approval") };
    ApiFault::new(StatusCode::CONFLICT, "task-not-waiting-for-approval", format!("cannot {who} task {id}: {why}"))
}

pub(crate) fn decision_refusal(id: &str, who: &str, waiting_for: Option<WaitKind>) -> Option<ApiFault> {
    match (who, waiting_for) {
        ("approve", Some(WaitKind::Round)) => Some(ApiFault::new(StatusCode::CONFLICT, "task-not-reviewed", NOT_REVIEWED)),
        ("approve", Some(WaitKind::Rework)) => Some(ApiFault::new(StatusCode::CONFLICT, "review-still-blocking", REVIEW_STILL_BLOCKING)),
        ("approve", Some(WaitKind::Rebase)) => Some(ApiFault::new(StatusCode::CONFLICT, "landing-rebase-conflict", format!("cannot approve task {id}: {REBASE_CONFLICT_NOT_APPROVAL}"))),
        ("continue", Some(WaitKind::Approval)) => Some(ApiFault::new(StatusCode::CONFLICT, "task-not-stopped", format!("cannot continue task {id}: {NOT_STOPPED_AT_APPROVAL}"))),
        ("continue", None) => Some(ApiFault::new(StatusCode::CONFLICT, "task-not-stopped", format!("cannot continue task {id}: the task waits, but its run does not say a round stopped; approve or reject it"))),
        _ => None,
    }
}

pub(crate) fn bot_sign_refusal(store: &Store, id: &str, bot: &str) -> Result<(), ApiFault> {
    let t = open_task_or_refusal(store, id)?;
    authorized_task(store, id, bot, "approve")?;
    if crate::activities::landing_branches(&t).is_empty() {
        return Err(ApiFault::new(
            StatusCode::FORBIDDEN,
            "landing-needs-a-person",
            format!("cannot approve task {id}: it lands nowhere, so there is no landing for {bot} to sign"),
        ));
    }
    let acts = store.activities_of(id).map_err(|e| ApiFault::new(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()))?;
    if open_wait(&acts).is_none() {
        return Err(ApiFault::new(
            StatusCode::CONFLICT,
            "task-not-waiting-for-approval",
            format!("cannot approve task {id}: the task is not waiting. The control plane signs a bot's task at its gate by itself, so a bot signs only at a wait it did not sign (a landing that failed and waits again)"),
        ));
    }
    let red = red_items(&acts);
    if !red.is_empty() {
        return Err(ApiFault::new(StatusCode::CONFLICT, "verification-still-red", format!("cannot approve task {id}: {CHECKS_STILL_RED}: {}", red.join(", "))));
    }
    match decision_refusal(id, "approve", waiting_for(&acts, None)) {
        Some(fault) => Err(fault),
        None => Ok(()),
    }
}

pub(crate) fn continue_refusal(store: &Store, id: &str, who: &str, run_says: Option<WaitKind>) -> Result<(), ApiFault> {
    let t = open_task_or_refusal(store, id)?;
    authorized_task(store, id, who, "continue")?;
    let acts = store.activities_of(id).map_err(|e| ApiFault::new(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()))?;
    let the_wait = waiting_for(&acts, run_says);
    if the_wait.is_none() {
        return Err(nothing_to_continue(&acts, id));
    }
    match continue_refused_at(&t, id, the_wait) {
        Some(fault) => Err(fault),
        None => Ok(()),
    }
}

fn continue_refused_at(t: &TaskRow, id: &str, the_wait: Option<WaitKind>) -> Option<ApiFault> {
    match decision_refusal(id, "continue", the_wait) {
        Some(fault) if t.workflow == crate::types::MERGE_WORKFLOW_NAME && the_wait == Some(WaitKind::Approval) => {
            Some(ApiFault::new(StatusCode::CONFLICT, fault.code, format!("cannot continue merge ticket {id}: {MERGE_TICKET_WAITS_FOR_APPROVAL}")))
        }
        other => other,
    }
}

fn nothing_to_continue(acts: &[crate::store::ActivityRow], id: &str) -> ApiFault {
    let Some(open) = acts.iter().rev().find(|a| a.status.is_none()) else {
        return ApiFault::new(StatusCode::CONFLICT, "task-not-stopped", format!("cannot continue task {id}: nothing is waiting to be continued; no round of the task has stopped at a wait"));
    };
    let round = open.round.map(|r| format!("round {r}: ")).unwrap_or_default();
    let what = match open.kind.as_str() {
        "agent" | "review" => format!("a round of the task is already running ({round}{})", open.kind),
        kind if kind.starts_with("verify:") => format!("its verification {kind} is running"),
        kind => format!("its {kind} step is under way"),
    };
    ApiFault::new(StatusCode::CONFLICT, "task-not-waiting-for-approval", format!("cannot continue task {id}: {what}, so there is nothing to continue"))
}

pub(super) fn red_items(acts: &[crate::store::ActivityRow]) -> Vec<String> {
    let mut latest: Vec<(String, Option<String>)> = Vec::new();
    for a in acts.iter().filter(|a| a.kind.starts_with("verify:")) {
        let item = a.kind.trim_start_matches("verify:").to_owned();
        match latest.iter_mut().find(|(i, _)| *i == item) {
            Some(e) => e.1 = a.status.clone(),
            None => latest.push((item, a.status.clone())),
        }
    }
    latest.into_iter().filter(|(_, s)| s.as_deref() != Some("green")).map(|(i, s)| format!("{i} ({})", s.unwrap_or_else(|| "no verdict".to_owned()))).collect()
}

async fn decide_gate(s: &Arc<ApiState>, id: &str, who: &str) -> Result<(TaskRow, String), ApiFault> {
    let (t, w) = decision_precheck(s.store.blocking().task(id).await.ok().flatten(), id, who)?;
    let (state, wf_state) = derive_state(s, &t).await;
    if state != "awaiting_ruling" {
        let view = approval_view(s, &t, &state, wf_state.as_ref()).await;
        return Err(not_waiting_refusal(id, who, &state, view.required));
    }
    let acts = s.store.blocking().activities_of(&id).await.unwrap_or_default();
    let the_wait = waiting_for(&acts, said_by_run(wf_state.as_ref()));
    if let Some(r) = if who == "continue" { continue_refused_at(&t, id, the_wait) } else { decision_refusal(id, who, the_wait) } {
        return Err(r);
    }
    if let Err(e) = claim(&s.decided, id, who) {
        return Err(ApiFault::new(StatusCode::CONFLICT, "task-already-decided", e));
    }
    Ok((t, w))
}

async fn wait_decided(s: &Arc<ApiState>, id: &str) {
    for _ in 0..120 {
        let Some(t) = s.store.blocking().task(id).await.ok().flatten() else { return };
        if t.close_state.is_some() {
            return;
        }
        let (state, _) = derive_state(s, &t).await;
        if state != "awaiting_ruling" {
            return;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

async fn wait_landing_outcome(s: &Arc<ApiState>, id: &str, secs: u64) -> Option<String> {
    for _ in 0..secs * 2 {
        let Some(t) = s.store.blocking().task(id).await.ok().flatten() else { return None };
        if let Some(c) = t.close_state {
            return Some(c);
        }
        let (state, _) = derive_state(s, &t).await;
        if state == "awaiting_ruling" {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    None
}

async fn send_decision(s: &Arc<ApiState>, id: &str, wf: &str, d: Decision) -> Result<(), ApiFault> {
    let payload = temporalio_common::data_converters::RawValue::from_value(&d, &temporalio_common::data_converters::PayloadConverter::default());
    if let Err(e) = handle(&s.temporal, wf).signal(UntypedSignal::new(crate::types::SIGNAL_DECIDE), payload, temporalio_client::WorkflowSignalOptions::default()).await {
        release(&s.decided, id);
        return Err(ApiFault::new(StatusCode::INTERNAL_SERVER_ERROR, "temporal", format!("cannot send the decision to workflow {wf}: {e}")));
    }
    Ok(())
}

pub(crate) async fn approve_as(s: &Arc<ApiState>, id: &str, actor: &str) -> Result<Value, ApiFault> {
    let (check_id, check_actor) = (id.to_owned(), actor.to_owned());
    on_store_fault(&s.store, move |store| authorized_task(store, &check_id, &check_actor, "approve")).await?;
    let (_, w) = decide_gate(s, id, "approve").await?;
    send_decision(s, id, &w, Decision { decision: "approve".into(), reason: None, actor: Some(actor.to_owned()) }).await?;
    let waiter = s.clone();
    let waiting_id = id.to_owned();
    tokio::spawn(async move {
        wait_decided(&waiter, &waiting_id).await;
        let _ = wait_landing_outcome(&waiter, &waiting_id, 240).await;
        release(&waiter.decided, &waiting_id);
    });
    s.events.push(id, "approval", json!({"decision": "approve", "actor": actor, "state": "in-progress"}));
    let t = s.store.blocking().task(id).await.ok().flatten().ok_or_else(|| ApiFault::new(StatusCode::NOT_FOUND, "task-not-found", format!("task {id:?} does not exist")))?;
    let (state, wf_state) = derive_state(s, &t).await;
    let RowView { mut view, mut approval } = task_view(s, &t, Some(&state), None, wf_state.as_ref(), &mut Projects::default(), true).await;
    approval.decision = Some("approve".into());
    approval.actor = Some(actor.to_owned());
    view["approval"] = serde_json::to_value(approval).unwrap_or(Value::Null);
    Ok(view)
}

pub(super) async fn approve_task(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>, headers: HeaderMap) -> Response {
    let actor = actor_from_headers(&headers);
    match approve_as(&s, &id, &actor).await {
        Ok(view) => approval_in_progress(view),
        Err(e) => e.response(),
    }
}

pub(super) fn approval_in_progress(mut v: Value) -> Response {
    v["message"] = json!(APPROVAL_IN_PROGRESS);
    (StatusCode::ACCEPTED, Json(v)).into_response()
}

fn continue_in_progress(mut v: Value) -> Response {
    v["message"] = json!(CONTINUE_IN_PROGRESS);
    (StatusCode::ACCEPTED, Json(v)).into_response()
}

#[derive(Deserialize)]
pub(super) struct ContinueBody {
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    instruction: Option<String>,
}

pub(super) async fn continue_task(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>, headers: HeaderMap, body: Option<Json<ContinueBody>>) -> Response {
    let actor = actor_from_headers(&headers);
    let instruction = body.map(|Json(b)| b.instruction.or(b.reason)).flatten().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
    match continue_as_with(&s, &id, &actor, instruction).await {
        Ok(view) => continue_in_progress(view),
        Err(e) => e.response(),
    }
}

pub(crate) async fn continue_as(s: &Arc<ApiState>, id: &str, actor: &str) -> Result<Value, ApiFault> {
    continue_as_with(s, id, actor, None).await
}

pub(crate) async fn continue_as_with(s: &Arc<ApiState>, id: &str, actor: &str, instruction: Option<String>) -> Result<Value, ApiFault> {
    let (check_id, check_actor) = (id.to_owned(), actor.to_owned());
    on_store_fault(&s.store, move |store| authorized_task(store, &check_id, &check_actor, "continue")).await?;
    let (_, w) = decide_gate(s, id, "continue").await?;
    send_decision(s, id, &w, Decision { decision: "continue".into(), reason: instruction, actor: Some(actor.to_owned()) }).await?;
    wait_decided(s, id).await;
    release(&s.decided, id);
    s.events.push(id, "approval", json!({"decision": "continue", "actor": actor, "state": "in-progress"}));
    let Some(t) = s.store.blocking().task(id).await.ok().flatten() else { return Err(ApiFault::new(StatusCode::NOT_FOUND, "task-not-found", format!("task {id:?} does not exist"))) };
    let (state, wf_state) = derive_state(s, &t).await;
    let RowView { mut view, mut approval } = task_view(s, &t, Some(&state), None, wf_state.as_ref(), &mut Projects::default(), true).await;
    approval.decision = Some("continue".into());
    approval.actor = Some(actor.to_owned());
    view["approval"] = serde_json::to_value(approval).unwrap_or(Value::Null);
    Ok(view)
}

#[derive(Deserialize)]
pub(super) struct RejectBody {
    #[serde(default)]
    reason: String,
}

pub(super) async fn reject_task(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>, headers: HeaderMap, body: Option<Json<RejectBody>>) -> Response {
    let actor = actor_from_headers(&headers);
    let (check_id, check_actor) = (id.clone(), actor.clone());
    if let Some(e) = on_store_fault(&s.store, move |store| authorized_task(store, &check_id, &check_actor, "reject")).await.err().map(ApiFault::response) {
        return e;
    }
    let reason = body.map(|Json(b)| b.reason).map(|r| r.trim().to_owned()).unwrap_or_default();
    if reason.is_empty() {
        return err(StatusCode::BAD_REQUEST, "task-refused", "reject needs { \"reason\": \"…\" }: the reviewer's reason goes on the task and in the history");
    }
    let (t, w) = match decide_gate(&s, &id, "reject").await {
        Ok(x) => x,
        Err(r) => return r.response(),
    };
    if let Some(r) = send_decision(&s, &id, &w, Decision { decision: "reject".into(), reason: Some(reason.clone()), actor: Some(actor.to_owned()) }).await.err().map(ApiFault::response) {
        return r;
    }
    wait_decided(&s, &id).await;
    let closed = wait_closed(&s, &id, 120).await;
    release(&s.decided, &id);
    let _ = t;
    let Some(t) = s.store.blocking().task(&id).await.ok().flatten() else { return err(StatusCode::NOT_FOUND, "task-not-found", format!("task {id:?} does not exist")) };
    let (state, wf) = derive_state(&s, &t).await;
    let mut v = task_view(&s, &t, Some(&state), None, wf.as_ref(), &mut Projects::default(), false).await.view;
    v["rejected"] = json!(closed.is_some());
    v["reason"] = json!(reason);
    (StatusCode::OK, Json(v)).into_response()
}
