use super::*;

static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
static UPLOADS: std::sync::Mutex<BTreeMap<(String, String), Value>> = std::sync::Mutex::new(BTreeMap::new());

pub(super) fn answer(req: &Request) -> Option<Answer> {
    let path = req.path.split_once('?').map(|(p, _)| p).unwrap_or(req.path.as_str());
    let seg: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    if seg.len() < 4 || seg[0] != "v1" || seg[1] != "sessions" || seg[3] != "attachments" {
        return None;
    }
    let session = seg[2].to_owned();
    match (req.method.as_str(), &seg[4..]) {
        ("POST", []) => {
            let body: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
            let id = format!("att-{}", NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
            let data = body.get("data").and_then(Value::as_str).unwrap_or("");
            let bytes = data.len() * 3 / 4;
            let stored = json!({ "id": id, "name": body["name"], "media_type": body["media_type"], "bytes": bytes, "data": data });
            let answer = json!({ "id": id.clone(), "name": body["name"], "media_type": body["media_type"], "bytes": bytes });
            UPLOADS.lock().unwrap().insert((session, id), stored);
            Some((200, "application/json", answer.to_string()))
        }
        ("GET", [attachment]) => match UPLOADS.lock().unwrap().get(&(session, attachment.to_string())) {
            Some(stored) => Some((200, "application/json", stored.to_string())),
            None => None,
        },
        _ => None,
    }
}
