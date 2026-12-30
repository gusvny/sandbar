use super::*;

#[derive(Deserialize)]
pub(super) struct PostQueue {
    text: String,
    #[serde(default)]
    attachments: Vec<String>,
}

#[derive(Deserialize)]
pub(super) struct EditQueue {
    text: String,
}

#[derive(Deserialize)]
pub(super) struct OrderQueue {
    order: Vec<u64>,
}

pub(crate) struct HeldSend {
    pub sent: bool,
}

pub(super) async fn with_queue(s: &Arc<ApiState>, id: &str, v: &mut Value) {
    let queue = crate::session_queue::read(&s.data_dir, id).await;
    v["queue"] = json!(queue.rows);
    v["queue_revision"] = json!(queue.revision);
}

fn answered(queue: &crate::session_queue::HeldQueue) -> Response {
    Json(queue.view()).into_response()
}

async fn fault(s: &Arc<ApiState>, id: &str, qid: u64, fault: crate::session_queue::QueueFault) -> Response {
    use crate::session_queue::QueueFault as Q;
    match fault {
        Q::RowMissing => {
            let queue = crate::session_queue::read(&s.data_dir, id).await;
            let message = format!("session {id} no longer holds message {qid}: it was sent or discarded");
            (StatusCode::NOT_FOUND, Json(json!({ "error": "queue-row-missing", "message": message, "queue": queue.rows, "revision": queue.revision }))).into_response()
        }
        Q::NotAnOrder => err(StatusCode::BAD_REQUEST, "queue-refused", "order must name every message the session holds, once each"),
        Q::Store(m) => err(StatusCode::INTERNAL_SERVER_ERROR, "session-queue", m),
    }
}

pub(super) async fn get_queue(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>) -> Response {
    if let Err(e) = load_session(&s, &id).await {
        return e;
    }
    answered(&crate::session_queue::read(&s.data_dir, &id).await)
}

pub(super) async fn post_queue(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>, Json(b): Json<PostQueue>) -> Response {
    let text = b.text.trim().to_owned();
    if text.is_empty() {
        return err(StatusCode::BAD_REQUEST, "queue-refused", "text is required");
    }
    let session = match load_session(&s, &id).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    if session.ended_at.is_some() {
        return err(StatusCode::CONFLICT, "session-ended", format!("session {id} has ended; open a new one to queue a message"));
    }
    if !b.attachments.is_empty() {
        let (store, sid, ids) = (s.store.clone(), id.clone(), b.attachments.clone());
        let rows = match store
            .blocking()
            .run(move |store| crate::attachments::check_message_attachments(store, &sid, &ids))
            .await
        {
            Ok(Ok(rows)) => rows,
            Ok(Err(m)) => return err(StatusCode::BAD_REQUEST, "attachment-refused", m),
            Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
        };
        if !rows.is_empty() && !session.model.trim().is_empty() {
            let catalog = s.gateway.catalog().await.unwrap_or_default();
            if let Some(m) = crate::attachments::vision_refusal(&session.model, &catalog) {
                return err(StatusCode::BAD_REQUEST, "model-cannot-see-images", m);
            }
        }
    }
    match crate::session_queue::hold(&s.data_dir, &id, text, b.attachments).await {
        Ok(queue) => answered(&queue),
        Err(m) => err(StatusCode::INTERNAL_SERVER_ERROR, "session-queue", m),
    }
}

pub(super) async fn patch_queue(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>, Json(b): Json<OrderQueue>) -> Response {
    if let Err(e) = load_session(&s, &id).await {
        return e;
    }
    let order = b.order;
    match crate::session_queue::change(&s.data_dir, &id, move |queue| crate::session_queue::order(queue, &order)).await {
        Ok(queue) => answered(&queue),
        Err(f) => fault(&s, &id, 0, f).await,
    }
}

pub(super) async fn patch_queued(State(s): State<Arc<ApiState>>, AxumPath((id, qid)): AxumPath<(String, u64)>, Json(b): Json<EditQueue>) -> Response {
    let session = match load_session(&s, &id).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    let text = b.text.trim().to_owned();
    if text.is_empty() {
        return err(StatusCode::BAD_REQUEST, "queue-refused", "text is required; delete the message to take it back");
    }
    if session.ended_at.is_some() {
        return err(StatusCode::CONFLICT, "session-ended", format!("session {id} has ended; its queued messages cannot change"));
    }
    match crate::session_queue::change(&s.data_dir, &id, move |queue| crate::session_queue::edit(queue, qid, text)).await {
        Ok(queue) => answered(&queue),
        Err(f) => fault(&s, &id, qid, f).await,
    }
}

pub(super) async fn delete_queued(State(s): State<Arc<ApiState>>, AxumPath((id, qid)): AxumPath<(String, u64)>) -> Response {
    if let Err(e) = load_session(&s, &id).await {
        return e;
    }
    match crate::session_queue::change(&s.data_dir, &id, move |queue| crate::session_queue::delete(queue, qid)).await {
        Ok(queue) => answered(&queue),
        Err(f) => fault(&s, &id, qid, f).await,
    }
}

pub(super) async fn delete_queue(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>) -> Response {
    if let Err(e) = load_session(&s, &id).await {
        return e;
    }
    match crate::session_queue::change(&s.data_dir, &id, crate::session_queue::discard).await {
        Ok(queue) => answered(&queue),
        Err(f) => fault(&s, &id, 0, f).await,
    }
}

pub(super) async fn post_queued_send(State(s): State<Arc<ApiState>>, AxumPath((id, qid)): AxumPath<(String, u64)>) -> Response {
    let session = match load_session(&s, &id).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    if session.ended_at.is_some() {
        return err(StatusCode::CONFLICT, "session-ended", format!("session {id} has ended; open a new one to continue the conversation"));
    }
    let row = match crate::session_queue::claim(&s.data_dir, &id, qid).await {
        Err(m) => return err(StatusCode::INTERNAL_SERVER_ERROR, "session-queue", m),
        Ok(crate::session_queue::Claimed::Taken) => {
            return (StatusCode::ACCEPTED, Json(json!({ "id": id, "status": "steered", "held": qid }))).into_response();
        }
        Ok(crate::session_queue::Claimed::Missing) => return fault(&s, &id, qid, crate::session_queue::QueueFault::RowMissing).await,
        Ok(crate::session_queue::Claimed::Row(row)) => row,
    };
    let mut held = HeldSend { sent: false };
    let reply = super::sessions::post_message_inner(
        s.clone(),
        id.clone(),
        super::sessions::PostMessage { text: row.text.clone(), attachments: row.attachments.clone() },
        Some(&mut held),
    )
    .await;
    crate::session_queue::release(&s.data_dir, &id, &row, held.sent).await;
    reply
}
