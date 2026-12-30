use super::*;

#[derive(Clone, Default, PartialEq)]
pub struct FakeQueue {
    pub revision: u64,
    pub next_id: u64,
    pub rows: Vec<Value>,
}

impl FakeQueue {
    fn bump(&mut self) {
        self.revision += 1;
    }

    fn view(&self) -> Value {
        json!({ "queue": self.rows, "revision": self.revision })
    }

    fn gone(&self, id: &str, qid: u64) -> Answer {
        let mut body = self.view();
        body["error"] = json!("queue-row-missing");
        body["message"] = json!(format!("session {id} no longer holds message {qid}: it was sent or discarded"));
        (404, "application/json", body.to_string())
    }

    fn take(&mut self, id: &str, qid: u64, steering: bool, said: &mut dyn FnMut(String)) -> Answer {
        let Some(at) = self.rows.iter().position(|r| r.get("id").and_then(Value::as_u64) == Some(qid)) else {
            return self.gone(id, qid);
        };
        let row = self.rows.remove(at);
        self.bump();
        said(row.get("text").and_then(Value::as_str).unwrap_or("").to_owned());
        if steering {
            return (202, "application/json", json!({ "id": id, "status": "steered", "held": qid }).to_string());
        }
        (200, "text/event-stream", "event: text\ndata: \"pong\"\n\nevent: done\ndata: {\"status\":\"done\",\"turns\":1}\n\n".into())
    }
}

fn text_of(body: &str) -> String {
    serde_json::from_str::<Value>(body).unwrap_or(Value::Null).get("text").and_then(Value::as_str).unwrap_or("").trim().to_owned()
}

pub(super) fn view(state: &State, id: &str) -> Value {
    state.queues.get(id).cloned().unwrap_or_default().view()
}

pub(super) fn answer(state: &mut State, req: &Request, said: &mut dyn FnMut(String)) -> Option<Answer> {
    let path = req.path.split_once('?').map(|(p, _)| p).unwrap_or(req.path.as_str());
    let seg: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    if seg.len() < 4 || seg[0] != "v1" || seg[1] != "sessions" || seg[3] != "queue" {
        return None;
    }
    let id = seg[2];
    let json_out = |q: &FakeQueue| (200, "application/json", q.view().to_string());
    match (req.method.as_str(), &seg[4..]) {
        ("GET", []) => Some(json_out(&state.queues.get(id).cloned().unwrap_or_default())),
        ("POST", []) => {
            let text = text_of(&req.body);
            let attachments: Vec<String> = serde_json::from_str::<Value>(&req.body).unwrap_or(Value::Null).get("attachments").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
            let q = state.queues.entry(id.to_owned()).or_default();
            q.next_id += 1;
            q.rows.push(json!({ "id": q.next_id, "text": text, "attachments": attachments, "queued_at": now() }));
            q.bump();
            Some(json_out(q))
        }
        ("PATCH", []) => {
            let order: Vec<u64> = serde_json::from_str::<Value>(&req.body).unwrap_or(Value::Null).get("order").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).collect()).unwrap_or_default();
            let q = state.queues.entry(id.to_owned()).or_default();
            if order.len() != q.rows.len() || order.iter().any(|id| !q.rows.iter().any(|r| r.get("id").and_then(Value::as_u64) == Some(*id))) {
                return Some((400, "application/json", json!({ "error": "queue-refused", "message": "order must name every message the session holds, once each" }).to_string()));
            }
            let rows = std::mem::take(&mut q.rows);
            q.rows = order.iter().map(|id| rows.iter().find(|r| r.get("id").and_then(Value::as_u64) == Some(*id)).cloned().unwrap_or(Value::Null)).collect();
            q.bump();
            Some(json_out(q))
        }
        ("DELETE", []) => {
            let q = state.queues.entry(id.to_owned()).or_default();
            q.rows.clear();
            q.bump();
            Some(json_out(q))
        }
        ("PATCH", [qid]) => {
            let qid = qid.parse::<u64>().unwrap_or(0);
            let text = text_of(&req.body);
            let q = state.queues.entry(id.to_owned()).or_default();
            let Some(row) = q.rows.iter_mut().find(|r| r.get("id").and_then(Value::as_u64) == Some(qid)) else {
                return Some(q.gone(id, qid));
            };
            row["text"] = json!(text);
            q.bump();
            Some(json_out(q))
        }
        ("DELETE", [qid]) => {
            let qid = qid.parse::<u64>().unwrap_or(0);
            let q = state.queues.entry(id.to_owned()).or_default();
            let before = q.rows.len();
            q.rows.retain(|r| r.get("id").and_then(Value::as_u64) != Some(qid));
            if q.rows.len() == before {
                return Some(q.gone(id, qid));
            }
            q.bump();
            Some(json_out(q))
        }
        ("POST", [qid, "send"]) => {
            let qid = qid.parse::<u64>().unwrap_or(0);
            if let Some((code, message)) = state.refusing.get(id) {
                return Some((409, "application/json", json!({ "error": code, "message": message }).to_string()));
            }
            let steering = state.steering.contains(id);
            let q = state.queues.entry(id.to_owned()).or_default();
            Some(q.take(id, qid, steering, said))
        }
        _ => None,
    }
}
