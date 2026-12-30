use super::*;

pub(crate) fn info(s: &SessionRow) -> SessionInfo {
    SessionInfo { id: s.id.clone(), project: s.project.clone(), kind: s.kind.clone(), model: s.model.clone(), thinking: s.thinking.clone(), path: s.path.clone(), history: sandbar_agent::turn::session_history_policy(s.history_window, s.history_refresh), bot: (s.kind == "bot").then(|| s.bot_name.clone()).flatten() }
}

pub(crate) fn session(id: &str, project: &str, title: &str, ended: bool) -> SessionRow {
    SessionRow {
        id: id.into(), project: project.into(), role: "assistant".into(), title: title.into(),
        model: "deepseek-v4-flash".into(), thinking: "medium".into(), permission: "workspace-write".into(), created_at: "2026-12-01T00:00:00Z".into(),
        ended_at: ended.then(|| "2026-12-01T01:00:00Z".into()), agent_session: None,
        gateway_token_id: None, kind: "chat".into(), path: None, bot_name: None, bot_goal: None, api_token_hash: None,
    history_window: None,
    history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None,
    }
}

    pub(crate) fn msg(id: i64, role: &str, text: &str) -> SessionMessageRow {
        SessionMessageRow {
            meter: None,
            id, session_id: "s".into(), at: String::new(), role: role.into(), text: text.into(),
            source: None, model: None, status: None, usage: None, turns: None, context: None,
            history_cap: None, history_dropped: None, attachments: None, tool_calls: None, permission: None,
        }
    }


    #[derive(Clone)]
    pub(crate) struct FakeGateway {
        pub(crate) calls: Arc<AtomicUsize>,
        pub(crate) slow_calls: usize,
        pub(crate) slow_secs: u64,
        pub(crate) bodies: Arc<StdMutex<Vec<Value>>>,
        pub(crate) script: Option<Arc<Vec<String>>>,
        pub(crate) fails: Arc<Vec<(u16, String)>>,
    }

    pub(crate) async fn fake_issue() -> Json<Value> {
        Json(json!({
            "id": "tok-1", "token": "test-token", "task_id": "session:test",
            "project": "demo", "expires_at": 4_000_000_000u64
        }))
    }

    pub(crate) async fn fake_usage(AxumPath(_id): AxumPath<String>) -> Json<Value> {
        Json(json!({"prompt_tokens": 11, "completion_tokens": 7, "cache_read_tokens": 3, "requests": 2}))
    }

    pub(crate) async fn fake_revoke(AxumPath(_id): AxumPath<String>) -> &'static str {
        "revoked"
    }

    pub(crate) async fn fake_chat(State(st): State<FakeGateway>, headers: axum::http::HeaderMap, Json(body): Json<Value>) -> Response {
        if headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) != Some("Bearer test-token") {
            return (axum::http::StatusCode::UNAUTHORIZED, "bad token").into_response();
        }
        let n = st.calls.fetch_add(1, Ordering::SeqCst);
        st.bodies.lock().unwrap().push(body);
        if let Some((status, body)) = st.fails.get(n) {
            return (axum::http::StatusCode::from_u16(*status).unwrap(), body.clone()).into_response();
        }
        if n < st.slow_calls {
            tokio::time::sleep(Duration::from_secs(st.slow_secs)).await;
        }
        if let Some(script) = &st.script {
            let body = script.get(n).or_else(|| script.last()).cloned().unwrap_or_default();
            return ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response();
        }
        let body = if n == 0 {
            let text = json!({"id": "chat-1", "choices": [{"delta": {"content": "Reading the file."}, "finish_reason": null}]});
            let tool = json!({"choices": [{"delta": {"tool_calls": [{
                "index": 0, "id": "call-1",
                "function": {"name": "read", "arguments": "{\"path\":\"hello.txt\"}"}
            }]}, "finish_reason": "tool_calls"}]});
            format!("data: {text}\n\ndata: {tool}\n\ndata: [DONE]\n\n")
        } else {
            let text = json!({"id": "chat-2", "choices": [{"delta": {"content": "The file says hi."}, "finish_reason": "stop"}]});
            format!("data: {text}\n\ndata: [DONE]\n\n")
        };
        ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
    }

    pub(crate) async fn fake_gateway_recording(slow_calls: usize) -> (String, Arc<AtomicUsize>, Arc<StdMutex<Vec<Value>>>) {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let bodies = Arc::new(StdMutex::new(Vec::new()));
        let app = Router::new()
            .route("/admin/tokens", post(fake_issue))
            .route("/admin/tokens/{id}/usage", get(fake_usage))
            .route("/admin/tokens/{id}", delete(fake_revoke))
            .route("/v1/chat/completions", post(fake_chat))
            .with_state(FakeGateway { calls: calls.clone(), slow_calls, slow_secs: 30, bodies: bodies.clone(), script: None, fails: Arc::new(Vec::new()) });
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
        (format!("http://{addr}"), calls, bodies)
    }

    pub(crate) async fn scripted_gateway_recording(script: Vec<String>) -> (String, Arc<AtomicUsize>, Arc<StdMutex<Vec<Value>>>) {
        scripted_gateway_recording_with_slow(script, 0, 30).await
    }

    pub(crate) async fn scripted_gateway_recording_with_slow(script: Vec<String>, slow_calls: usize, slow_secs: u64) -> (String, Arc<AtomicUsize>, Arc<StdMutex<Vec<Value>>>) {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let bodies = Arc::new(StdMutex::new(Vec::new()));
        let app = Router::new()
            .route("/admin/tokens", post(fake_issue))
            .route("/admin/tokens/{id}/usage", get(fake_usage))
            .route("/admin/tokens/{id}", delete(fake_revoke))
            .route("/v1/chat/completions", post(fake_chat))
            .with_state(FakeGateway {
                calls: calls.clone(), slow_calls, slow_secs, bodies: bodies.clone(),
                script: Some(Arc::new(script)), fails: Arc::new(Vec::new()),
            });
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
        (format!("http://{addr}"), calls, bodies)
    }

    pub(crate) async fn scripted_gateway(script: Vec<String>) -> (String, Arc<AtomicUsize>) {
        let (url, calls, _) = scripted_gateway_recording(script).await;
        (url, calls)
    }

    pub(crate) type Density = Arc<dyn Fn(usize) -> f64 + Send + Sync>;

    pub(crate) async fn counting_gateway(script: Vec<&'static str>, density: f64) -> (String, Arc<AtomicUsize>, Arc<StdMutex<Vec<Value>>>) {
        counting_gateway_as(script, Arc::new(move |_| density)).await
    }

    pub(crate) async fn counting_gateway_as(script: Vec<&'static str>, density: Density) -> (String, Arc<AtomicUsize>, Arc<StdMutex<Vec<Value>>>) {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let bodies = Arc::new(StdMutex::new(Vec::new()));
        let app = Router::new()
            .route("/admin/tokens", post(fake_issue))
            .route("/admin/tokens/{id}/usage", get(fake_usage))
            .route("/admin/tokens/{id}", delete(fake_revoke))
            .route("/v1/chat/completions", post(counting_chat))
            .with_state(CountingGateway { calls: calls.clone(), bodies: bodies.clone(), script: Arc::new(script), density });
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
        (format!("http://{addr}"), calls, bodies)
    }

    #[derive(Clone)]
    pub(crate) struct CountingGateway {
        pub(crate) calls: Arc<AtomicUsize>,
        pub(crate) bodies: Arc<StdMutex<Vec<Value>>>,
        pub(crate) script: Arc<Vec<&'static str>>,
        pub(crate) density: Density,
    }

    pub(crate) fn counted_tokens(body: &Value, density: f64) -> usize {
        ((request_tokens(body) as f64) * density).ceil() as usize
    }

    pub(crate) async fn counting_chat(State(st): State<CountingGateway>, headers: axum::http::HeaderMap, Json(body): Json<Value>) -> Response {
        if headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) != Some("Bearer test-token") {
            return (axum::http::StatusCode::UNAUTHORIZED, "bad token").into_response();
        }
        let n = st.calls.fetch_add(1, Ordering::SeqCst);
        st.bodies.lock().unwrap().push(body.clone());
        let usage = json!({"prompt_tokens": counted_tokens(&body, (st.density)(n)), "completion_tokens": 7, "prompt_tokens_details": {"cached_tokens": 0}});
        let tool = st.script.get(n) == Some(&"tool");
        let delta = if tool {
            json!({"tool_calls": [{"index": 0, "id": "call-1", "function": {"name": "read", "arguments": "{\"path\":\"hello.txt\"}"}}]})
        } else {
            json!({"content": format!("answer {n}")})
        };
        let answer = json!({"id": "chat", "choices": [{"delta": delta, "finish_reason": if tool { "tool_calls" } else { "stop" }}], "usage": usage});
        let stream = format!("data: {answer}\n\ndata: [DONE]\n\n");
        ([(header::CONTENT_TYPE, "text/event-stream")], stream).into_response()
    }

    #[derive(Clone)]
    struct RealisticGateway {
        calls: Arc<AtomicUsize>,
        bodies: Arc<StdMutex<Vec<Value>>>,
        script: Arc<Vec<&'static str>>,
    }

    async fn realistic_chat(State(st): State<RealisticGateway>, headers: axum::http::HeaderMap, Json(body): Json<Value>) -> Response {
        if headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) != Some("Bearer test-token") {
            return (axum::http::StatusCode::UNAUTHORIZED, "bad token").into_response();
        }
        let n = st.calls.fetch_add(1, Ordering::SeqCst);
        st.bodies.lock().unwrap().push(body.clone());
        let text = body.get("messages").map(|m| m.to_string()).unwrap_or_default();
        let mut units = 0usize;
        for ch in text.chars() {
            if (ch as u32) >= 0x3000 { units += 120; } else { units += 63; }
        }
        let prompt_tokens = units / 100;
        let usage = json!({"prompt_tokens": prompt_tokens, "completion_tokens": 7, "prompt_tokens_details": {"cached_tokens": 0}});
        let tool = st.script.get(n) == Some(&"tool");
        let delta = if tool {
            json!({"tool_calls": [{"index": 0, "id": format!("call-{n}"), "function": {"name": "read", "arguments": "{\"path\":\"hello.txt\"}"}}]})
        } else {
            json!({"content": format!("answer {n}")})
        };
        let answer = json!({"id": "chat", "choices": [{"delta": delta, "finish_reason": if tool { "tool_calls" } else { "stop" }}], "usage": usage});
        let stream = format!("data: {answer}\n\ndata: [DONE]\n\n");
        ([(header::CONTENT_TYPE, "text/event-stream")], stream).into_response()
    }

    pub(crate) async fn realistic_gateway(script: Vec<&'static str>) -> (String, Arc<AtomicUsize>, Arc<StdMutex<Vec<Value>>>) {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let bodies = Arc::new(StdMutex::new(Vec::new()));
        let app = Router::new()
            .route("/admin/tokens", post(fake_issue))
            .route("/admin/tokens/{id}/usage", get(fake_usage))
            .route("/admin/tokens/{id}", delete(fake_revoke))
            .route("/v1/chat/completions", post(realistic_chat))
            .with_state(RealisticGateway { calls: calls.clone(), bodies: bodies.clone(), script: Arc::new(script) });
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
        (format!("http://{addr}"), calls, bodies)
    }

    pub(crate) fn sse_text(text: &str, finish_reason: &str) -> String {
        let frame = json!({"id": "chat", "choices": [{"delta": {"content": text}, "finish_reason": finish_reason}]});
        format!("data: {frame}\n\n")
    }

    pub(crate) async fn fake_gateway(slow: bool) -> (String, Arc<AtomicUsize>) {
        let (url, calls, _) = fake_gateway_recording(if slow { usize::MAX } else { 0 }).await;
        (url, calls)
    }

    pub(crate) async fn meter_entries(path: &Path) -> Vec<Value> {
        sandbar_agent::history::transcript_entries(path).await.unwrap().into_iter().filter_map(|entry| match entry {
            Entry::Custom(custom) if custom.custom_type == METER_ENTRY_TYPE => custom.data,
            _ => None,
        }).collect()
    }

    pub(crate) async fn fake_turn_setup(tag: &str) -> (std::path::PathBuf, Store, SessionRow, i64) {
        let ws = test_dir(tag);
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join("hello.txt"), "hi\n").unwrap();
        let store = Store::open(&ws.join("data")).unwrap();
        let mut s = session("251202-fak3", "demo", "Orca", false);
        let path = chat_transcript_path(&ws.join("data"), "demo", &s.id);
        create_transcript(&path, &s.id, &ws).await.unwrap();
        s.path = Some(path.to_string_lossy().into_owned());
        store.insert_session(&s).unwrap();
        (ws, store, s, 0)
    }

    pub(crate) fn can_kill_a_child_group() -> bool {
        static CAN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *CAN.get_or_init(|| {
            #[cfg(unix)]
            let mut child = {
                use std::os::unix::process::CommandExt;
                std::process::Command::new("/bin/bash").args(["-c", "sleep 5"]).process_group(0).spawn().expect("bash runs")
            };
            let killed = [-(child.id() as i32), child.id() as i32].into_iter().any(|pid| unsafe { libc::kill(pid, libc::SIGKILL) } == 0);
            if killed {
                let _ = child.wait();
            }
            killed
        })
    }

    pub(crate) struct HangTool {
        pub(crate) schema: Tool,
    }

    #[async_trait]
    impl rpi_agent::AgentTool for HangTool {
        fn schema(&self) -> &Tool {
            &self.schema
        }

        fn label(&self) -> &str {
            "hang"
        }

        async fn execute(
            &self,
            _tool_call_id: &str,
            _params: serde_json::Value,
            signal: CancellationToken,
            _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
        ) -> Result<AgentToolResult, AgentError> {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(30)) => {}
                _ = signal.cancelled() => return Err(AgentError::Abort),
            }
            Ok(AgentToolResult::text("returned too late"))
        }
    }

    pub(crate) fn hang_tool() -> Arc<dyn rpi_agent::AgentTool> {
        Arc::new(HangTool {
            schema: Tool {
                name: "hang".into(),
                description: "A tool that never returns on its own.".into(),
                parameters: Schema::new(json!({"type": "object", "properties": {}})),
                constrained_sampling: None,
            },
        })
    }

    pub(crate) fn fake_input(s: &SessionRow, ws: &Path, text: &str, context: &str) -> SessionTurnInput {
        SessionTurnInput {
            session: s.id.clone(), role: s.role.clone(), model: s.model.clone(), user_message_id: 0,
            text: text.into(), source: None, context: context.into(), attachments: vec![],
            workspace: ws.to_path_buf(), role_prompt: None,
            preamble: session_preamble(&ws.to_string_lossy()), permission: "read-only".into(), readonly_git: Vec::new(), vision: false, thinking: "medium".into(), bash_timeout_s: sandbar_agent::types::DEFAULT_SESSION_BASH_TIMEOUT_S, job_wait_s: sandbar_agent::types::DEFAULT_SESSION_JOB_WAIT_S, stall_s: sandbar_agent::types::DEFAULT_SESSION_STALL_S,
            history: sandbar_agent::history::HistoryPolicy::default(),
        }
    }

pub(crate) fn tool_text(result: &AgentToolResult) -> String {
    result.content.iter().filter_map(|c| match c { rpi_agent::types::TextContentOrImage::Text(t) => Some(t.text.clone()), _ => None }).collect::<Vec<_>>().join("\n")
}

pub(crate) fn shape(r: Result<AgentToolResult, AgentError>) -> (bool, String, Value) {
    fn strip(t: String) -> String {
        t.lines().map(|l| match l.find("Full output: ") { Some(i) => format!("{}Full output: <file>", &l[..i]), None => l.to_owned() }).collect::<Vec<_>>().join("\n")
    }
    fn details(mut v: Value) -> Value {
        if let Some(o) = v.as_object_mut() {
            o.remove("full_output_path");
        }
        v
    }
    match r {
        Ok(r) => (true, strip(tool_text(&r)), details(r.details)),
        Err(AgentError::StructuredTool(r)) => (false, strip(tool_text(&r)), details(r.details)),
        Err(e) => (false, strip(e.to_string()), Value::Null),
    }
}

pub(crate) fn sized_text(tokens: usize) -> String {
    "x".repeat(tokens * 4)
}

pub(crate) fn assistant_text(text: &str) -> rpi_agent::AgentMessage {
    let mut message = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "deepseek-v4-flash", 0);
    message.content = vec![Content::text(text)];
    message.stop_reason = StopReason::Stop;
    rpi_agent::AgentMessage::Assistant(Box::new(message))
}

pub(crate) async fn a_long_transcript(ws: &Path, s: &mut SessionRow, turns: usize, tokens_each: usize) -> PathBuf {
    let path = chat_transcript_path(&ws.join("data"), "demo", &s.id);
    create_transcript(&path, &s.id, ws).await.unwrap();
    let storage = JsonlSessionStorage::load(transcript_fs(ws), &path.to_string_lossy(), Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new())).await.unwrap();
    let session = HarnessSession::new(Arc::new(storage), None);
    for turn in 0..turns {
        let text = format!("turn {turn}: {}", sized_text(tokens_each / 2));
        session.append_message(rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text(text), turn as i64))).await.unwrap();
        session.append_message(assistant_text(&sized_text(tokens_each / 2))).await.unwrap();
    }
    s.path = Some(path.to_string_lossy().into_owned());
    path
}

pub(crate) fn request_tokens(body: &Value) -> usize {
    fn text_of(value: &Value) -> String {
        match value {
            Value::String(s) => s.clone(),
            Value::Array(items) => items.iter().map(text_of).collect::<Vec<_>>().join("\n"),
            Value::Object(map) => map.iter().filter(|(k, _)| *k != "id" && *k != "name" && *k != "tool_call_id" && *k != "role").map(|(_, v)| text_of(v)).collect::<Vec<_>>().join("\n"),
            _ => String::new(),
        }
    }
    body.get("messages").map(|m| text_of(m).chars().count().div_ceil(4)).unwrap_or(0)
}

pub(crate) async fn a_windowed_turn(ws: &Path, store: &Store, s: &SessionRow, url: &str, text: &str, policy: sandbar_agent::history::HistoryPolicy) -> TurnOutcome {
    let gateway = Gateway::with_proxy(url, url);
    let turns = RunningTurns::default();
    let _r = turns.claim(&s.id, "demo").await.unwrap();
    let mut input = fake_input(s, ws, text, "No uncommitted changes in app.");
    input.history = policy;
    let outcome = within_budget("the fake turn ends", run_turn(store, &gateway, &turns, &info(s), ws, &input, Vec::new(), |_| {})).await;
    turns.release(&s.id).await;
    outcome
}

#[derive(Clone)]
pub(crate) struct RawGateway {
    pub(crate) calls: Arc<AtomicUsize>,
    pub(crate) bodies: Arc<StdMutex<Vec<Vec<u8>>>>,
    pub(crate) script: Arc<Vec<String>>,
    pub(crate) limit: Option<usize>,
}

pub(crate) async fn raw_chat(State(st): State<RawGateway>, headers: axum::http::HeaderMap, body: axum::body::Bytes) -> Response {
    if headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) != Some("Bearer test-token") {
        return (axum::http::StatusCode::UNAUTHORIZED, "bad token").into_response();
    }
    let n = st.calls.fetch_add(1, Ordering::SeqCst);
    st.bodies.lock().unwrap().push(body.to_vec());
    if let Some(limit) = st.limit {
        let tokens = serde_json::from_slice::<Value>(&body).map(|body| request_tokens(&body)).unwrap_or(0);
        if tokens > limit {
            return (axum::http::StatusCode::BAD_REQUEST, format!("request of {tokens} tokens is over the {limit} hard limit")).into_response();
        }
    }
    let answer = st.script.get(n).or_else(|| st.script.last()).cloned().unwrap_or_default();
    ([(header::CONTENT_TYPE, "text/event-stream")], answer).into_response()
}

pub(crate) async fn raw_gateway(script: Vec<String>) -> (String, Arc<AtomicUsize>, Arc<StdMutex<Vec<Vec<u8>>>>) {
    raw_gateway_with_limit(script, None).await
}

pub(crate) async fn raw_gateway_with_limit(script: Vec<String>, limit: Option<usize>) -> (String, Arc<AtomicUsize>, Arc<StdMutex<Vec<Vec<u8>>>>) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let bodies = Arc::new(StdMutex::new(Vec::new()));
    let app = Router::new()
        .route("/admin/tokens", post(fake_issue))
        .route("/admin/tokens/{id}/usage", get(fake_usage))
        .route("/admin/tokens/{id}", delete(fake_revoke))
        .route("/v1/chat/completions", post(raw_chat))
        .with_state(RawGateway { calls: calls.clone(), bodies: bodies.clone(), script: Arc::new(script), limit });
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
    (format!("http://{addr}"), calls, bodies)
}
