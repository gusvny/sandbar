use super::*;

impl Fake {
    pub fn goal_posts(&self) -> Vec<(String, Value)> {
        self.goals.lock().unwrap().clone()
    }
}

pub(super) fn set(state: &mut State, id: &str, goal: &str) {
    let goal = goal.trim();
    let value = if goal.is_empty() { Value::Null } else { json!(goal) };
    for s in state.sessions.iter_mut() {
        if s.get("id").and_then(Value::as_str) == Some(id) {
            s["bot_goal"] = value.clone();
        }
    }
    state.next_event += 1;
    let n = state.next_event;
    state.events.push(json!({"id": n, "at": now(), "task": id, "kind": "session", "change": {"state": "goal", "goal": value, "by": "host"}}));
}

pub(super) fn answer(state: &mut State, req: &Request) -> Option<Answer> {
    if req.method != "POST" {
        return None;
    }
    let name = req.path.strip_prefix("/v1/bots/")?.strip_suffix("/goal")?;
    let body: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
    let project = body.get("project").and_then(Value::as_str).map(str::trim).filter(|p| !p.is_empty());
    let goal = body.get("goal").and_then(Value::as_str).unwrap_or("");
    let found: Vec<&str> = state
        .sessions
        .iter()
        .filter(|s| s.get("kind").and_then(Value::as_str) == Some("bot") && s.get("bot_name").and_then(Value::as_str) == Some(name) && project.is_none_or(|p| s.get("project").and_then(Value::as_str) == Some(p)))
        .filter_map(|s| s.get("id").and_then(Value::as_str))
        .collect();
    let id = match found.as_slice() {
        [] => return Some((404, "application/json", json!({"error": "bot-not-found", "message": format!("bot {name:?} does not exist")}).to_string())),
        [one] => one.to_string(),
        many => return Some((409, "application/json", json!({"error": "bot-name-ambiguous", "message": format!("bot {name:?} exists in {} projects; name one with ?project=", many.len())}).to_string())),
    };
    set(state, &id, goal);
    let value = if goal.trim().is_empty() { Value::Null } else { json!(goal.trim()) };
    Some((200, "application/json", json!({"name": name, "session": id, "goal": value}).to_string()))
}
