use super::*;

pub(super) fn answer(state: &mut State, req: &Request) -> Option<Answer> {
    if req.method != "POST" {
        return None;
    }
    let id = req.path.strip_prefix("/v1/tasks/")?.strip_suffix("/front")?.to_owned();
    let place_of = |t: &Value| t.get("slot").and_then(|s| s.get("place")).and_then(Value::as_i64);
    let was = place_of(state.tasks.iter().find(|t| t.get("id").and_then(Value::as_str) == Some(id.as_str()))?)?;
    let mut passed: Vec<String> = Vec::new();
    for t in state.tasks.iter_mut() {
        let Some(place) = place_of(t) else { continue };
        let moved = t.get("id").and_then(Value::as_str) == Some(id.as_str());
        let now = if moved { 1 } else if place < was { place + 1 } else { place };
        if moved || now != place {
            let running = t["slot"]["running"].as_i64().unwrap_or(1);
            let max = t["slot"]["max"].as_i64().unwrap_or(1);
            let since = t["slot"]["since"].as_str().unwrap_or("").to_owned();
            let reason = format!("queued since {}: {running} running, at most {max} · {} in line", crate::strings::clock(&since), crate::strings::ordinal(now));
            if !moved {
                passed.push(t["id"].as_str().unwrap_or_default().to_owned());
            }
            t["slot"]["place"] = json!(now);
            t["slot"]["reason"] = json!(reason);
            t["reason"] = json!(reason);
            if moved {
                t["slot"]["fronted"] = json!({"by": "host", "at": "2026-12-08T20:20:00Z", "from": was});
            }
        }
    }
    let Some(moved) = state.tasks.iter().find(|t| t.get("id").and_then(Value::as_str) == Some(id.as_str())) else { return None };
    let mut view = moved.clone();
    view["front"] = json!({"activity_id": 7, "priority": 1, "place": 1, "passed": passed});
    Some((200, "application/json", view.to_string()))
}
