use super::*;
use std::collections::BTreeSet;

#[derive(Clone, Default)]
pub struct Sent {
    pub files: BTreeMap<String, Vec<Value>>,
    pub pictures: BTreeMap<(String, String, String), String>,
    pub binaries: BTreeSet<(String, String, String)>,
    pub streams: BTreeMap<String, String>,
}

impl Fake {
    pub fn set_sent_files(&self, session: &str, files: Vec<Value>) {
        self.state.lock().unwrap().sent.files.insert(session.to_owned(), files.clone());
        let mut state = self.state.lock().unwrap();
        if let Some(row) = state.sessions.iter_mut().find(|s| s.get("id").and_then(Value::as_str) == Some(session)) {
            let mine: Vec<Value> = files.iter().map(|f| { let mut row = f.clone(); if let Some(o) = row.as_object_mut() { o.remove("data"); } row }).collect();
            let theirs = row.get("attachments").cloned().unwrap_or_else(|| Value::Array(Vec::new()));
            let mut all = theirs.as_array().cloned().unwrap_or_default();
            all.extend(mine);
            row["attachments"] = Value::Array(all);
        }
    }

    pub fn set_stream(&self, session: &str, body: String) {
        self.state.lock().unwrap().sent.streams.insert(session.to_owned(), body);
    }

    pub fn set_file_picture(&self, project: &str, repo: &str, path: &str, png_base64: &str) {
        self.state.lock().unwrap().sent.pictures.insert((project.to_owned(), repo.to_owned(), path.to_owned()), png_base64.to_owned());
    }

    pub fn set_doc(&self, project: &str, repo: &str, path: &str, text: &str) {
        self.state.lock().unwrap().docs.insert((project.to_owned(), repo.to_owned(), path.to_owned()), text.to_owned());
    }

    pub fn set_binary(&self, project: &str, repo: &str, path: &str) {
        self.state.lock().unwrap().sent.binaries.insert((project.to_owned(), repo.to_owned(), path.to_owned()));
    }
}

pub(super) fn answer(state: &State, req: &Request) -> Option<(u16, &'static str, String)> {
    let path = req.path.split_once('?').map(|(p, _)| p).unwrap_or(req.path.as_str());
    let seg: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let query = req.path.split_once('?').map(|(_, q)| q).unwrap_or("");
    let param = |name: &str| query_param(query, name);
    Some(match (req.method.as_str(), &seg[..]) {
        ("GET", ["v1", "sessions", id, "attachments", attachment]) => match state.sent.files.get(*id).and_then(|files| files.iter().find(|f| f.get("id").and_then(Value::as_str) == Some(*attachment))) {
            Some(stored) => (200, "application/json", stored.to_string()),
            None => (404, "application/json", json!({ "error": "attachment-not-found", "message": format!("attachment {attachment:?} is not in session {id:?}") }).to_string()),
        },
        ("GET", ["v1", "projects", id, "picture"]) => {
            let (project, repo, file) = (id.to_string(), param("repo").unwrap_or_default(), param("path").unwrap_or_default());
            match state.sent.pictures.get(&(project, repo.clone(), file.clone())) {
                Some(data) => (200, "application/json", json!({ "id": file, "name": file.rsplit('/').next().unwrap_or(&file), "media_type": "image/png", "bytes": data.len() * 3 / 4, "data": data }).to_string()),
                None => (415, "application/json", json!({ "error": "file-not-a-picture", "message": "not a picture" }).to_string()),
            }
        }
        ("GET", ["v1", "projects", id, "file"]) if state.sent.binaries.contains(&(id.to_string(), param("repo").unwrap_or_default(), param("path").unwrap_or_default())) => {
            (415, "application/json", json!({ "error": "file-binary", "message": "looks like a binary file (NUL bytes); sandbar serves text only", "kind": "binary", "size": 4096 }).to_string())
        }
        ("POST", ["v1", "sessions", id, "messages"]) if !state.refusing.contains_key(*id) && !state.steering.contains(*id) => match state.sent.streams.get(*id) {
            Some(body) => (200, "text/event-stream", body.clone()),
            None => return None,
        },
        _ => return None,
    })
}
