use super::*;

use futures::StreamExt as _;
use std::sync::atomic::Ordering;

async fn a_measuring_gateway(gate: Arc<tokio::sync::Semaphore>, calls: Arc<std::sync::atomic::AtomicUsize>) -> String {
    use axum::http::header::{AUTHORIZATION, CONTENT_TYPE};
    use axum::response::{IntoResponse, Response};
    use axum::routing::{get, post};
    use axum::{Json, Router};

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
        let n = calls.fetch_add(1, Ordering::SeqCst);
        let _ = tokio::time::timeout(Duration::from_secs(60), gate.acquire()).await;
        let counted = |prompt_tokens: i64, cached_tokens: i64| {
            json!({"id": "chat", "choices": [], "usage": {"prompt_tokens": prompt_tokens, "completion_tokens": 5, "prompt_tokens_details": {"cached_tokens": cached_tokens}}})
        };
        let body = if n == 0 {
            let text = json!({"id": "chat-1", "choices": [{"delta": {"content": "Looking."}, "finish_reason": null}]});
            let tool = json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call-1", "function": {"name": "read", "arguments": "{\"path\":\"hello.txt\"}"}}]}, "finish_reason": "tool_calls"}]});
            format!("data: {text}\n\ndata: {tool}\n\ndata: {}\n\ndata: [DONE]\n\n", counted(60_183, 18_300))
        } else {
            let text = json!({"id": "chat-2", "choices": [{"delta": {"content": "Done looking."}, "finish_reason": "stop"}]});
            format!("data: {text}\n\ndata: {}\n\ndata: [DONE]\n\n", counted(60_400, 18_400))
        };
        ([(CONTENT_TYPE, "text/event-stream")], body).into_response()
    }
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new()
        .route("/admin/tokens", post(issue))
        .route("/admin/tokens/{id}/usage", get(usage))
        .route("/admin/tokens/{id}", axum::routing::delete(revoke))
        .route("/v1/chat/completions", post(chat))
        .with_state((gate, calls));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
    format!("http://{addr}")
}

async fn the_view(state: &Arc<ApiState>, id: &str) -> Value {
    response_json(get_session(State(state.clone()), AxumPath(id.to_owned()), Query(SessionPageQuery::default())).await).await
}

fn contexts_of(stream: &str) -> Vec<Value> {
    stream
        .split("\n\n")
        .filter(|frame| frame.starts_with("event: context\n"))
        .map(|frame| serde_json::from_str(frame.strip_prefix("event: context\ndata: ").unwrap()).unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_running_turn_streams_its_context_after_each_model_call_and_the_view_agrees_once_it_ends() {
    let f = round_fixture("api-session-context-stream");
    let id = "261221-gUL0";
    let data_dir = f.d.join("home");
    let workspace = f.repo.parent().unwrap();
    std::fs::write(workspace.join("hello.txt"), "hi\n").unwrap();
    let path = write_a_transcript(&data_dir, workspace, id, 2, "HTTP 502", false).await;
    a_chat_session_at(&f, id, &path);
    f.store.set_session_permission(id, "read-only").unwrap();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let url = a_measuring_gateway(gate.clone(), calls.clone()).await;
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
        data_dir: data_dir.clone(),
        work_cache: Default::default(),
        guide: sandbar_agent::guide::Guide::at(f.d.join("no-guide")),
    });

    let before = the_view(&state, id).await;
    assert_eq!((before["context"]["used_tokens"].clone(), before["context"]["turns"].clone()), (json!(0), json!(3)), "the earlier turns measured nothing, so the view has no figure to show: {before}");

    let posted = tokio::time::timeout(
        Duration::from_secs(20),
        post_message(State(state.clone()), AxumPath(id.to_owned()), Json(PostMessage { text: "look".into(), attachments: Vec::new() })),
    )
    .await
    .expect("the message opened a turn");
    assert_eq!(posted.status(), StatusCode::OK);
    let mut stream = posted.into_body().into_data_stream();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while calls.load(Ordering::SeqCst) == 0 {
        assert!(tokio::time::Instant::now() < deadline, "the turn reached its first model call: {}", the_view(&state, id).await);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let running = the_view(&state, id).await;
    assert_eq!((running["busy"].clone(), running["context"]["used_tokens"].clone()), (json!(true), json!(0)), "while the first model call runs the view still cannot say: {running}");

    gate.add_permits(1);
    let mut out = Vec::new();
    while !String::from_utf8_lossy(&out).contains("event: context\n") {
        match tokio::time::timeout(Duration::from_secs(60), stream.next()).await.expect("a frame within a minute") {
            Some(frame) => out.extend_from_slice(&frame.expect("a readable frame")),
            None => panic!("the stream ended before the turn's first model call said what it read: {}", String::from_utf8_lossy(&out)),
        }
    }
    assert!(state.running.get(id).await.is_some(), "the turn still runs: its second model call waits on the gateway");
    assert_eq!(
        contexts_of(&String::from_utf8_lossy(&out)),
        vec![json!({"used_tokens": 60_183, "window_tokens": 1_000_000, "turns": 4, "summarised_tokens": 0})],
        "the first model call's figure reaches the window while the turn runs, counted as the conversation's fourth model call"
    );

    gate.add_permits(1);
    while let Some(frame) = tokio::time::timeout(Duration::from_secs(60), stream.next()).await.expect("the turn ended within a minute") {
        out.extend_from_slice(&frame.expect("a readable frame"));
    }
    let stream = String::from_utf8_lossy(&out).into_owned();
    assert!(stream.contains("event: done\n"), "{stream}");
    assert_eq!(
        contexts_of(&stream),
        vec![
            json!({"used_tokens": 60_183, "window_tokens": 1_000_000, "turns": 4, "summarised_tokens": 0}),
            json!({"used_tokens": 60_400, "window_tokens": 1_000_000, "turns": 5, "summarised_tokens": 0}),
        ],
        "one figure after each of the turn's two model calls: {stream}"
    );
    let done = stream
        .split("\n\n")
        .find(|frame| frame.starts_with("event: done\n"))
        .map(|frame| serde_json::from_str::<Value>(frame.strip_prefix("event: done\ndata: ").unwrap()).unwrap())
        .expect("the done frame");
    assert_eq!(done["context"], json!({"used_tokens": 60_400, "window_tokens": 1_000_000, "turns": 5, "summarised_tokens": 0}), "the done payload carries the figure the stream ended on: {done}");
    let after = the_view(&state, id).await;
    assert_eq!(after["context"], done["context"], "and so does the view once the turn has ended: {after}");
    assert_eq!(after["busy"], json!(false));
    assert!(state.running.get(id).await.is_none(), "the turn released its session");
    let _ = std::fs::remove_dir_all(&f.d);
}
