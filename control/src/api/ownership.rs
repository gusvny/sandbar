use super::*;



#[derive(Debug, Clone)]
pub(crate) struct OwnerChange {
    pub(crate) task: TaskRow,
    pub(crate) actor: String,
    pub(crate) from: Option<String>,
    pub(crate) to: Option<String>,
    pub(crate) line: String,
    pub(crate) why: Option<String>,
}

impl OwnerChange {
    pub(crate) fn record(&self) -> Value {
        let mut record = json!({"actor": self.actor, "from": self.from, "to": self.to, "line": self.line});
        if let Some(why) = &self.why {
            record["why"] = json!(why);
        }
        record
    }
}

fn owner_change_line(from: Option<&str>, to: Option<&str>) -> String {
    match (from, to) {
        (None, Some(bot)) => format!("{bot} took this task"),
        (Some(old), Some(bot)) => format!("{bot} took this task from {old}"),
        (Some(old), None) => format!("you took this back from {old}"),
        (None, None) => "the task has no owner".to_owned(),
    }
}

pub(crate) fn owner_change_plan(store: &Store, loaded: &LoadedProject, id: &str, actor: &str, to: Option<String>) -> Result<Option<OwnerChange>, ApiFault> {
    let Some(t) = store.task(id).ok().flatten() else {
        return Err(ApiFault::new(StatusCode::NOT_FOUND, "task-not-found", format!("task {id:?} does not exist")));
    };
    if actor != "host" {
        let owned = match t.owner.as_deref() {
            Some(o) => format!("task {id} is owned by bot {o}"),
            None => format!("task {id} is owned by nobody"),
        };
        return Err(ApiFault::new(
            StatusCode::FORBIDDEN,
            "owner-needs-a-person",
            format!("{owned}; only a person hands a task to a bot or takes it back, so {actor} may not change it"),
        ));
    }
    owner_change(store, loaded, &t, actor, to, None)
}

pub(crate) fn hand_back_plan(store: &Store, loaded: &LoadedProject, id: &str, bot: &str, why: &str) -> Result<Option<OwnerChange>, ApiFault> {
    let t = store.task(id).ok().flatten().ok_or_else(|| ApiFault::new(StatusCode::NOT_FOUND, "task-not-found", format!("task {id:?} does not exist")))?;
    if let Some(fault) = authority_refusal(bot, t.owner.as_deref(), t.workflow == crate::types::MERGE_WORKFLOW_NAME, &t.id, "hand_over") {
        return Err(fault);
    }
    let why = why.trim();
    if why.is_empty() {
        return Err(ApiFault::new(StatusCode::BAD_REQUEST, "task-refused", format!("hand_over needs a line of why: the person who takes task {id} back reads it where the task waits")));
    }
    owner_change(store, loaded, &t, bot, None, Some(why))
}

pub(crate) fn merge_ticket_branch(t: &TaskRow) -> String {
    merge_branches(t).0.or_else(|| t.owner.as_deref().map(str::trim).filter(|o| !o.is_empty()).map(crate::types::bot_branch)).unwrap_or_else(|| "<branch>".to_owned())
}

fn owner_change(store: &Store, loaded: &LoadedProject, t: &TaskRow, actor: &str, to: Option<String>, why: Option<&str>) -> Result<Option<OwnerChange>, ApiFault> {
    let id = t.id.as_str();
    if let Some(close) = &t.close_state {
        return Err(ApiFault::new(
            StatusCode::CONFLICT,
            "task-closed",
            format!("task {id} is closed ({close}); the owner of a closed task does not change — reopening is a separate operation: `sandbar task reopen {id}` opens a new task carrying this one's subject"),
        ));
    }
    if t.workflow == crate::types::MERGE_WORKFLOW_NAME && to.is_some() {
        return Err(ApiFault::new(
            StatusCode::CONFLICT,
            "merge-ticket-owner-is-its-branch",
            format!("task {id} is a merge ticket for {}; a bot keeps the merge ticket for its own branch and gives it only to a person, so it is not handed to a bot — open a ticket for another branch with `sandbar merge new --project {} --owner <bot>`", merge_ticket_branch(t), t.project),
        ));
    }
    if let Some(name) = to.as_deref() {
        match store.bot_by_name(&t.project, name) {
            Ok(Some(bot)) if bot.kind == "bot" => {}
            Ok(_) => return Err(ApiFault::new(StatusCode::NOT_FOUND, "bot-not-found", format!("bot {name:?} does not exist in project {:?}; a task is handed only to a bot of its own project", t.project))),
            Err(e) => return Err(ApiFault::new(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string())),
        }
        if loaded.project.workflows.get(&t.workflow).is_some_and(|w| w.definition == "builtin.land-only") {
            return Err(ApiFault::new(
                StatusCode::FORBIDDEN,
                "bot-lands-on-its-branch",
                format!("workflow {:?} is land-only: a standing land-only task is not handed to a bot — it lands where it was opened, a person's on the project's declared branch and bot {name}'s own on bot/{name}; open the task as the bot if that is what you want", t.workflow),
            ));
        }
    }
    if t.owner == to {
        return Ok(None);
    }
    let line = match why {
        Some(why) if actor != "host" => format!("{actor} gave this task back: {why}"),
        _ => owner_change_line(t.owner.as_deref(), to.as_deref()),
    };
    Ok(Some(OwnerChange { from: t.owner.clone(), to, line, why: why.map(str::to_owned), actor: actor.to_owned(), task: t.clone() }))
}

pub(crate) fn apply_owner_change(store: &Store, ch: &OwnerChange) -> anyhow::Result<i64> {
    store.assign_owner(&ch.task.id, ch.to.as_deref(), &ch.record())
}

pub(crate) fn hand_over_takes_the_slot(store: &Store, workspace: &Path, ch: &OwnerChange, max: i64) -> anyhow::Result<Option<crate::types::RoundSlotOut>> {
    store.close_round_slots(&ch.task.id, "released")?;
    let Some(bot) = ch.to.as_deref().map(str::trim).filter(|b| !b.is_empty()) else { return Ok(None) };
    if workspace.as_os_str().is_empty() {
        return Ok(None);
    }
    let Some(slot) = store.hand_over_round_slot(&ch.task.id, &ch.task.project, bot, max)? else { return Ok(None) };
    if !slot.started {
        let run_dir = workspace.join(".sandbar/runs").join(&ch.task.id).join("run");
        write_stop_marker(&run_dir)?;
    }
    Ok(Some(slot))
}

pub(super) async fn announce_owner_change(store: &Store, data_dir: &Path, ch: &OwnerChange) -> Vec<String> {
    let mut told: Vec<(String, String)> = Vec::new();
    if let Some(new) = &ch.to {
        let text = match &ch.from {
            Some(old) if old != new => format!("handed to you by {}; it was {old}'s before", ch.actor),
            _ => format!("handed to you by {}", ch.actor),
        };
        told.push((new.clone(), text));
    }
    if let Some(old) = &ch.from {
        if ch.to.as_deref() != Some(old.as_str()) {
            let text = match &ch.to {
                Some(new) => format!("handed to {new} by {}; it is not yours any more", ch.actor),
                None => format!("taken back by {}; it is not yours any more", ch.actor),
            };
            told.push((old.clone(), text));
        }
    }
    let mut errors = Vec::new();
    for (name, text) in told {
        let row = match store.blocking().bot_by_name(&ch.task.project, &name).await {
            Ok(Some(row)) => row,
            Ok(None) => {
                errors.push(format!("bot {name:?} is no longer in project {:?}", ch.task.project));
                continue;
            }
            Err(e) => {
                errors.push(format!("bot {name:?}: {e}"));
                continue;
            }
        };
        let notice = crate::sessions::ownership_notice(&ch.task.id, &text);
        if let Err(e) = crate::sessions::append_notice(store, data_dir, &crate::agent_runtime::SessionInfo::from(&row), &notice).await {
            errors.push(format!("bot {name:?}: {e}"));
        }
    }
    errors
}

pub(super) fn owner_asked(body: &Value) -> Result<Option<String>, &'static str> {
    match body.get("owner") {
        None => Err("PATCH /v1/tasks/{id} changes the owner: {\"owner\": \"<bot name>\"} hands the task to that bot, {\"owner\": null} takes it back to the person"),
        Some(Value::Null) => Ok(None),
        Some(Value::String(name)) if !name.trim().is_empty() => Ok(Some(name.trim().to_owned())),
        Some(_) => Err("owner must be a bot's name, or null for a person's own task"),
    }
}

pub(super) async fn patch_task(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    if body.get("jira").is_some() {
        let jira_opt = match body.get("jira") {
            Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => crate::pr_tracking::validate_jira(s),
            _ => Err("jira must be a Jira key string such as PROJ-123, or \"\" to clear".to_owned()),
        };
        let jira_clean = match jira_opt {
            Ok(v) => v,
            Err(message) => return err(StatusCode::BAD_REQUEST, "task-refused", message),
        };
        if s.store.task(&id).ok().flatten().is_none() {
            return err(StatusCode::NOT_FOUND, "task-not-found", format!("task {id:?} does not exist"));
        }
        if let Err(e) = crate::pr_tracking::apply_task_jira_change(&s.store, &id, jira_clean) {
            return err(StatusCode::INTERNAL_SERVER_ERROR, "task-refused", format!("{e:#}"));
        }
        s.events.push(&id, "task", json!({"state": "jira", "jira": body["jira"]}));
        if body.get("owner").is_none() {
            let Some(after) = s.store.task(&id).ok().flatten() else {
                return err(StatusCode::NOT_FOUND, "task-not-found", format!("task {id:?} does not exist"));
            };
            let mut v = task_view(&s, &after, None, None, None, &mut Projects::default(), false).await.view;
            v["changed"] = json!(true);
            return (StatusCode::OK, Json(v)).into_response();
        }
    }
    let actor = actor_from_headers(&headers);
    let to = match owner_asked(&body) {
        Ok(to) => to,
        Err(message) => return err(StatusCode::BAD_REQUEST, "task-refused", message),
    };
    let Some(t) = s.store.blocking().task(&id).await.ok().flatten() else {
        return err(StatusCode::NOT_FOUND, "task-not-found", format!("task {id:?} does not exist"));
    };
    let Some(p) = s.store.blocking().project(&t.project).await.ok().flatten() else {
        return err(StatusCode::NOT_FOUND, "project-not-found", format!("project {:?} is not registered", t.project));
    };
    let loaded = match project::load_workspace(Path::new(&p.workspace)) {
        Ok(l) => l,
        Err(r) => return err(StatusCode::BAD_REQUEST, "project-refused", r.to_string()),
    };
    let (plan_store, plan_loaded, plan_id, plan_actor, plan_to) = (s.store.clone(), loaded.clone(), id.clone(), actor.clone(), to.clone());
    let change = match plan_store.blocking().run(move |store| owner_change_plan(store, &plan_loaded, &plan_id, &plan_actor, plan_to)).await {
        Ok(r) => r,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    };
    let change = match change {
        Ok(c) => c,
        Err(e) => return e.response(),
    };
    let Some(ch) = change else {
        let mut v = task_view(&s, &t, None, None, None, &mut Projects::default(), false).await.view;
        v["changed"] = json!(false);
        v["owner_change"] = Value::Null;
        return (StatusCode::OK, Json(v)).into_response();
    };
    let record = ch.record();
    let (apply_store, apply_ch) = (s.store.clone(), ch.clone());
    let act = match apply_store.blocking().run(move |store| apply_owner_change(store, &apply_ch)).await {
        Ok(r) => r,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    };
    let act = match act {
        Ok(a) => a,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    };
    let notice_errors = announce_owner_change(&s.store, &s.data_dir, &ch).await;
    s.events.push(&id, "task", json!({"state": "owner", "owner": ch.to, "from": ch.from, "actor": ch.actor, "activity_id": act}));
    let max = crate::subscriptions::BotConfig::from_project(&loaded.project).max_running_tasks;
    let (slot_store, slot_ws, slot_ch) = (s.store.clone(), PathBuf::from(&loaded.workspace), ch.clone());
    let slot = match slot_store.blocking().run(move |store| hand_over_takes_the_slot(store, &slot_ws, &slot_ch, max)).await {
        Ok(Ok(slot)) => slot,
        Ok(Err(e)) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", format!("task {id} changed owner but its round could not be given a slot: {e}")),
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    };
    let Some(after) = s.store.blocking().task(&id).await.ok().flatten() else {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "store", format!("task {id} vanished after the owner change"));
    };
    let mut v = task_view(&s, &after, None, None, None, &mut Projects::default(), false).await.view;
    v["changed"] = json!(true);
    let mut change = record;
    change["activity_id"] = json!(act);
    if let Some(slot) = &slot {
        change["slot"] = json!({"started": slot.started, "running": slot.running, "max": slot.max, "reason": slot.reason, "place": slot.place});
        if !slot.started {
            v["slot"] = json!({"waiting": true, "reason": slot.reason, "running": slot.running, "max": slot.max, "place": slot.place});
        }
    }
    v["owner_change"] = change;
    if !notice_errors.is_empty() {
        v["session_notice_errors"] = json!(notice_errors);
    }
    (StatusCode::OK, Json(v)).into_response()
}
