use super::*;

use futures::StreamExt as _;

async fn queue_of(r: Response) -> (StatusCode, Value) {
    let status = r.status();
    (status, response_json(r).await)
}

fn body<T: serde::de::DeserializeOwned>(v: Value) -> Json<T> {
    Json(serde_json::from_value(v).unwrap())
}

async fn the_queue(state: &Arc<ApiState>, id: &str) -> Value {
    let r = get_queue(State(state.clone()), AxumPath(id.to_owned())).await;
    assert_eq!(r.status(), StatusCode::OK);
    response_json(r).await
}

fn chat_sessions(f: &RoundFixture, ids: &[&str]) {
    for id in ids {
        let row: crate::store::SessionRow = serde_json::from_value(json!({
            "id": id, "project": "demo", "role": "developer", "title": id, "model": "deepseek-v4-flash",
            "thinking": "medium", "permission": "workspace-write", "kind": "chat", "created_at": crate::store::now(),
            "ended_at": null, "agent_session": null, "gateway_token_id": null, "path": null,
            "bot_name": null, "bot_goal": null, "api_token_hash": null, "history_window": null, "history_refresh": null,
        })).unwrap();
        f.store.insert_session(&row).unwrap();
    }
}

fn texts(view: &Value) -> Vec<String> {
    view["queue"].as_array().unwrap().iter().map(|q| q["text"].as_str().unwrap().to_owned()).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_holds_its_queued_messages_and_its_view_carries_them() {
    let f = round_fixture("api-session-queue-hold");
    let id = "261213-q001";
    a_chat_session(&f, id);
    let state = a_quiet_api_state(&f.d, f.store.clone()).await;

    let (status, view) = queue_of(post_queue(State(state.clone()), AxumPath(id.to_owned()), body(json!({"text": "  go left  "}))).await).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(texts(&view), vec!["go left".to_owned()], "the row is trimmed and held: {view}");
    assert_eq!((view["queue"][0]["id"].clone(), view["revision"].clone()), (json!(1), json!(1)));
    assert!(view["queue"][0]["queued_at"].as_str().is_some_and(|t| !t.is_empty()), "the row says when it was queued: {view}");
    let (status, view) = queue_of(post_queue(State(state.clone()), AxumPath(id.to_owned()), body(json!({"text": "and this"}))).await).await;
    assert_eq!((status, view["revision"].clone()), (StatusCode::OK, json!(2)), "every change counts");
    assert_eq!(view["queue"][1]["id"], json!(2), "ids count up");

    let shown = response_json(get_session(State(state.clone()), AxumPath(id.to_owned()), Query(SessionPageQuery::default())).await).await;
    assert_eq!(texts(&shown), vec!["go left".to_owned(), "and this".to_owned()], "GET /v1/sessions/:id carries the session's queue: {shown}");
    assert_eq!(shown["queue_revision"], json!(2));
    assert_eq!(texts(&the_queue(&state, id).await), vec!["go left".to_owned(), "and this".to_owned()]);

    let (status, view) = queue_of(patch_queued(State(state.clone()), AxumPath((id.to_owned(), 1)), body(json!({"text": "go right"}))).await).await;
    assert_eq!((status, texts(&view)), (StatusCode::OK, vec!["go right".to_owned(), "and this".to_owned()]));
    let (status, view) = queue_of(patch_queue(State(state.clone()), AxumPath(id.to_owned()), body(json!({"order": [2, 1]}))).await).await;
    assert_eq!((status, texts(&view)), (StatusCode::OK, vec!["and this".to_owned(), "go right".to_owned()]));
    let (status, view) = queue_of(delete_queued(State(state.clone()), AxumPath((id.to_owned(), 2))).await).await;
    assert_eq!((status, texts(&view)), (StatusCode::OK, vec!["go right".to_owned()]));
    let (status, view) = queue_of(delete_queue(State(state.clone()), AxumPath(id.to_owned())).await).await;
    assert_eq!((status, texts(&view)), (StatusCode::OK, vec![]), "the person discarded the rest");
    assert!(texts(&the_queue(&state, id).await).is_empty());
    let _ = std::fs::remove_dir_all(&f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queue_change_is_refused_by_name_and_says_what_became_of_the_row() {
    let f = round_fixture("api-session-queue-refusals");
    let (id, other, ended) = ("261213-q002", "261213-q003", "261213-q004");
    chat_sessions(&f, &[id, other, ended]);
    f.store.end_session(ended).unwrap();
    let state = a_quiet_api_state(&f.d, f.store.clone()).await;

    let (status, view) = queue_of(post_queue(State(state.clone()), AxumPath(id.to_owned()), body(json!({"text": "   "}))).await).await;
    assert_eq!((status, view["error"].clone()), (StatusCode::BAD_REQUEST, json!("queue-refused")));
    let (status, view) = queue_of(post_queue(State(state.clone()), AxumPath("261213-n0pe".into()), body(json!({"text": "go left"}))).await).await;
    assert_eq!((status, view["error"].clone()), (StatusCode::NOT_FOUND, json!("session-not-found")));
    let (status, view) = queue_of(post_queue(State(state.clone()), AxumPath(ended.to_owned()), body(json!({"text": "go left"}))).await).await;
    assert_eq!((status, view["error"].clone()), (StatusCode::CONFLICT, json!("session-ended")), "an ended session takes nothing new");
    let (status, view) = queue_of(post_queue(State(state.clone()), AxumPath(id.to_owned()), body(json!({"text": "look", "attachments": ["elsewhere-1"]}))).await).await;
    assert_eq!((status, view["error"].clone()), (StatusCode::BAD_REQUEST, json!("attachment-refused")), "an image of another session is not held");

    post_queue(State(state.clone()), AxumPath(id.to_owned()), body(json!({"text": "one"}))).await;
    post_queue(State(state.clone()), AxumPath(id.to_owned()), body(json!({"text": "two"}))).await;
    let (status, view) = queue_of(patch_queued(State(state.clone()), AxumPath((id.to_owned(), 1)), body(json!({"text": "  "}))).await).await;
    assert_eq!((status, view["error"].clone()), (StatusCode::BAD_REQUEST, json!("queue-refused")));
    let (status, view) = queue_of(patch_queued(State(state.clone()), AxumPath((id.to_owned(), 9)), body(json!({"text": "nowhere"}))).await).await;
    assert_eq!((status, view["error"].clone()), (StatusCode::NOT_FOUND, json!("queue-row-missing")));
    assert_eq!(texts(&view), vec!["one".to_owned(), "two".to_owned()], "the refusal carries the session's queue, so a window can take it as it is: {view}");
    let (status, view) = queue_of(patch_queue(State(state.clone()), AxumPath(id.to_owned()), body(json!({"order": [1]}))).await).await;
    assert_eq!((status, view["error"].clone()), (StatusCode::BAD_REQUEST, json!("queue-refused")), "an order must name every held row");
    let (status, view) = queue_of(delete_queued(State(state.clone()), AxumPath((id.to_owned(), 9))).await).await;
    assert_eq!((status, view["error"].clone()), (StatusCode::NOT_FOUND, json!("queue-row-missing")));
    let (status, view) = queue_of(delete_queued(State(state.clone()), AxumPath((id.to_owned(), 2))).await).await;
    assert_eq!((status, texts(&view)), (StatusCode::OK, vec!["one".to_owned()]), "the person takes a row back");
    let (status, view) = queue_of(post_queued_send(State(state.clone()), AxumPath((id.to_owned(), 2))).await).await;
    assert_eq!((status, view["error"].clone()), (StatusCode::NOT_FOUND, json!("queue-row-missing")), "a row nobody holds cannot be posted");
    let (status, view) = queue_of(post_queued_send(State(state.clone()), AxumPath((ended.to_owned(), 1))).await).await;
    assert_eq!((status, view["error"].clone()), (StatusCode::CONFLICT, json!("session-ended")));
    assert_eq!(texts(&the_queue(&state, id).await), vec!["one".to_owned()], "a refused send leaves the row held");
    let _ = std::fs::remove_dir_all(&f.d);
}

async fn a_stepping_gateway(gate: Arc<tokio::sync::Semaphore>, calls: Arc<std::sync::atomic::AtomicUsize>) -> String {
    use axum::http::header::{AUTHORIZATION, CONTENT_TYPE};
    use axum::response::{IntoResponse, Response};
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use std::sync::atomic::Ordering;

    async fn issue() -> Json<Value> {
        Json(json!({"id": "tok-1", "token": "test-token", "task_id": "session:x", "project": "demo", "expires_at": 4_000_000_000u64}))
    }
    async fn usage(AxumPath(_id): AxumPath<String>) -> Json<Value> {
        Json(json!({"prompt_tokens": 11, "completion_tokens": 7, "cache_read_tokens": 3, "requests": 2}))
    }
    async fn revoke(AxumPath(_id): AxumPath<String>) -> &'static str {
        "revoked"
    }
    async fn chat(State((gate, calls)): State<(Arc<tokio::sync::Semaphore>, Arc<std::sync::atomic::AtomicUsize>)>, headers: axum::http::HeaderMap, Json(_body): Json<Value>) -> Response {
        if headers.get(AUTHORIZATION).and_then(|v| v.to_str().ok()) != Some("Bearer test-token") {
            return (axum::http::StatusCode::UNAUTHORIZED, "bad token").into_response();
        }
        if calls.fetch_add(1, Ordering::SeqCst) == 0 {
            let _ = tokio::time::timeout(Duration::from_secs(60), gate.acquire()).await;
            let text = json!({"id": "chat-1", "choices": [{"delta": {"content": "Looking."}, "finish_reason": null}]});
            let tool = json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call-1", "function": {"name": "read", "arguments": "{\"path\":\"hello.txt\"}"}}]}, "finish_reason": "tool_calls"}]});
            return ([(CONTENT_TYPE, "text/event-stream")], format!("data: {text}\n\ndata: {tool}\n\ndata: [DONE]\n\n")).into_response();
        }
        let text = json!({"id": "chat-2", "choices": [{"delta": {"content": "Done looking."}, "finish_reason": "stop"}]});
        ([(CONTENT_TYPE, "text/event-stream")], format!("data: {text}\n\ndata: [DONE]\n\n")).into_response()
    }
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new()
        .route("/admin/tokens", post(issue))
        .route("/admin/tokens/{id}/usage", get(usage))
        .route("/admin/tokens/{id}", axum::routing::delete(revoke))
        .route("/v1/chat/completions", post(chat))
        .with_state((gate, calls));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

async fn read_out(r: Response) -> String {
    assert_eq!(r.status(), StatusCode::OK, "the message opened a turn");
    let mut stream = r.into_body().into_data_stream();
    let mut out = Vec::new();
    while let Some(frame) = tokio::time::timeout(Duration::from_secs(60), stream.next()).await.expect("the turn ended within a minute") {
        out.extend_from_slice(&frame.expect("a readable frame"));
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_running_turn_takes_the_head_of_a_session_queue_and_the_rest_waits_for_the_next_turn() {
    let f = round_fixture("api-session-queue-turn");
    let id = "261213-q005";
    a_chat_session(&f, id);
    f.store.set_session_permission(id, "read-only").unwrap();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let url = a_stepping_gateway(gate.clone(), calls.clone()).await;
    let no_temporal = temporalio_client::callback_based::CallbackBasedGrpcService {
        callback: Arc::new(|_req| {
            Box::pin(async {
                Err(temporalio_client::tonic::Status::unimplemented(
                    "Method temporal.api.workflowservice.v1.WorkflowService/GetSystemInfo is unimplemented",
                ))
            })
        }),
    };
    let connection = temporalio_client::Connection::connect(
        temporalio_client::ConnectionOptions::new(url::Url::parse("http://127.0.0.1:1").unwrap())
            .service_override(no_temporal)
            .dns_load_balancing(None)
            .build(),
    )
    .await
    .unwrap();
    let state = Arc::new(ApiState {
        store: f.store.clone(),
        events: EventLog::new(),
        temporal: temporalio_client::Client::new(connection, temporalio_client::ClientOptions::new("default").build()).unwrap(),
        gateway_ok: Default::default(),
        version: crate::version(),
        build: "test",
        gateway_proxy: String::new(),
        decided: Default::default(),
        running: Default::default(),
        gateway: crate::gateway::Gateway::with_proxy(&url, &url),
        data_dir: f.d.join("home"),
        work_cache: Default::default(),
        guide: sandbar_agent::guide::Guide::at(f.d.join("no-guide")),
    });
    let first = tokio::spawn({
        let state = state.clone();
        async move { read_out(post_message(State(state), AxumPath(id.to_owned()), Json(PostMessage { text: "start".into(), attachments: Vec::new() })).await).await }
    });
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while calls.load(std::sync::atomic::Ordering::SeqCst) == 0 {
        assert!(tokio::time::Instant::now() < deadline, "the turn reached its first model call");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(state.running.get(id).await.is_some(), "a turn runs");
    for text in ["first", "second"] {
        let (status, view) = queue_of(post_queue(State(state.clone()), AxumPath(id.to_owned()), body(json!({ "text": text }))).await).await;
        assert_eq!(status, StatusCode::OK, "{view}");
    }
    assert_eq!(texts(&the_queue(&state, id).await), vec!["first".to_owned(), "second".to_owned()]);

    let r = post_queued_send(State(state.clone()), AxumPath((id.to_owned(), 1))).await;
    assert_eq!(r.status(), StatusCode::ACCEPTED, "the running turn took the head");
    assert_eq!(response_json(r).await["status"], json!("steered"));
    gate.add_permits(1);
    assert_eq!(texts(&the_queue(&state, id).await), vec!["second".to_owned()], "the head left the queue: the transcript holds it now");
    let (status, view) = queue_of(post_queued_send(State(state.clone()), AxumPath((id.to_owned(), 1))).await).await;
    assert_eq!((status, view["error"].clone()), (StatusCode::NOT_FOUND, json!("queue-row-missing")), "a posted row cannot be posted twice");

    let stream = first.await.unwrap();
    assert!(stream.contains("event: steered\ndata: {\"text\":\"first\"}"), "the stream says the loop took the person's message:\n{stream}");
    assert!(stream.contains("event: done"), "{stream}");
    assert!(state.running.get(id).await.is_none(), "the turn released its session");

    let shown = response_json(get_session(State(state.clone()), AxumPath(id.to_owned()), Query(SessionPageQuery::default())).await).await;
    assert_eq!(shown["busy"], json!(false));
    assert_eq!(texts(&shown), vec!["second".to_owned()], "a window opened after the turn finds the second message still waiting: {shown}");
    let row = f.store.session(id).unwrap().unwrap();
    let after_first = crate::sessions::session_messages_read(&f.store, &row).await.unwrap();
    assert_eq!(after_first.iter().filter(|m| m.role == "user").map(|m| m.text.as_str()).collect::<Vec<_>>(), vec!["start", "first"], "{after_first:?}");
    assert_eq!(after_first.iter().find(|m| m.text == "first").unwrap().status.as_deref(), Some("steered"));

    let stream = read_out(post_queued_send(State(state.clone()), AxumPath((id.to_owned(), 2))).await).await;
    assert!(stream.contains("event: done"), "the second message opened a turn of its own:\n{stream}");
    assert!(state.running.get(id).await.is_none(), "the turn released its session");
    let shown = response_json(get_session(State(state.clone()), AxumPath(id.to_owned()), Query(SessionPageQuery::default())).await).await;
    assert!(texts(&shown).is_empty(), "nothing waits: {shown}");
    let row = f.store.session(id).unwrap().unwrap();
    let rows = crate::sessions::session_messages_read(&f.store, &row).await.unwrap();
    let said: Vec<&str> = rows.iter().filter(|m| m.role == "user").map(|m| m.text.as_str()).collect();
    assert_eq!(said, vec!["start", "first", "second"], "each message stands in the transcript exactly once: {rows:?}");
    assert_eq!(said.iter().filter(|t| **t == "second").count(), 1);
    let _ = std::fs::remove_dir_all(&f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_queued_while_a_turn_runs_is_still_held_after_the_control_plane_forgets_it() {
    let f = round_fixture("api-session-queue-outlives");
    let id = "261213-q006";
    a_chat_session(&f, id);
    let state = a_quiet_api_state(&f.d, f.store.clone()).await;
    post_queue(State(state.clone()), AxumPath(id.to_owned()), body(json!({"text": "kept for the person"}))).await;
    drop(state);
    let again = a_quiet_api_state(&f.d, f.store.clone()).await;
    assert_eq!(texts(&the_queue(&again, id).await), vec!["kept for the person".to_owned()], "the hold is the session's, in its own directory: no window and no process holds it");
    let path = crate::session_queue::queue_path(&f.d.join("home"), id);
    assert!(path.is_file(), "{}", path.display());
    let _ = std::fs::remove_dir_all(&f.d);
}
