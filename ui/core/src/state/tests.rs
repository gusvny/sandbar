use super::*;
use crate::api::{Client, QueueView, QueuedReply};
use crate::strings;
use crate::testsupport::MockServer;
use serde_json::json;
use std::sync::Arc;

fn project(id: &str) -> Project {
    serde_json::from_value(project_json(id)).unwrap()
}

fn project_json(id: &str) -> Value {
    json!({"id": id, "name": id, "project": {"repositories": [{"id": "app"}], "roles": {"developer": {}}}})
}

fn knowledge(entries: Vec<KnowledgeEntry>, roots: Option<Vec<KnowledgeRoot>>) -> Result<KnowledgeListing, crate::api::ApiError> {
    Ok(KnowledgeListing { entries, roots })
}

fn task_json(id: &str, state: &str, close: Option<&str>, modified: &str) -> Value {
    json!({"id": id, "project": "p", "title": id, "state": state, "close_state": close, "modified_at": modified, "created_at": modified})
}

fn task(id: &str, state: &str, close: Option<&str>, modified: &str) -> Task {
    serde_json::from_value(task_json(id, state, close, modified)).unwrap()
}

fn today() -> String {
    chrono::Local::now().to_rfc3339()
}

fn wants_close(key: &str) -> Wants {
    Wants { project: Some("a".into()), session: None, task: Some("t1".into()), rail: None, say: None, draft: None, file: None, changed_only: false, menu: None, sheet: None, add_path: None, add_offer: None, rename: false, knowledge: None, paste: None, close: Some(key.into()) }
}

fn yesterday() -> String {
    (chrono::Local::now() - chrono::Duration::days(1)).to_rfc3339()
}


include!("tests_queue.rs");
include!("tests_sending.rs");
include!("tests_chat.rs");
include!("tests_context.rs");
include!("tests_pages.rs");
include!("tests_gateway.rs");
include!("tests_app.rs");
include!("tests_sent.rs");
include!("tests_settings.rs");
include!("tests_viewer.rs");
