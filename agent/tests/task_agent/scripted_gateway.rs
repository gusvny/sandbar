#[derive(Clone, Debug)]
struct ScriptedToken {
    id: String,
    token: String,
    task_id: String,
    project: String,
    bot: Option<String>,
    expires_at: i64,
}

#[derive(Clone)]
struct Scripted {
    calls: Arc<AtomicUsize>,
    script: Arc<Vec<String>>,
    events: Arc<StdMutex<Vec<String>>>,
    issued: Arc<StdMutex<Vec<ScriptedToken>>>,
    revoked: Arc<StdMutex<Vec<String>>>,
    bodies: Arc<StdMutex<Vec<Value>>>,
    at: Arc<StdMutex<Vec<std::time::Instant>>>,
    worktree: Option<PathBuf>,
    edit: Option<(Vec<(String, String)>, bool)>,
    note: Option<(Store, String)>,
    refusals: Arc<Vec<(u16, String)>>,
    catalogue: Option<Value>,
    responder: Option<Responder>,
    ttl_s: Option<i64>,
    delay: Option<(usize, Duration)>,
}

type Responder = Arc<dyn Fn(usize, &Value) -> Option<String> + Send + Sync>;

impl Scripted {
    fn new(script: Vec<String>) -> Scripted {
        Scripted {
            calls: Arc::new(AtomicUsize::new(0)),
            script: Arc::new(script),
            events: Arc::new(StdMutex::new(Vec::new())),
            issued: Arc::new(StdMutex::new(Vec::new())),
            revoked: Arc::new(StdMutex::new(Vec::new())),
            bodies: Arc::new(StdMutex::new(Vec::new())),
            at: Arc::new(StdMutex::new(Vec::new())),
            worktree: None,
            edit: None,
            note: None,
            refusals: Arc::new(Vec::new()),
            catalogue: None,
            responder: None,
            ttl_s: None,
            delay: None,
        }
    }

    fn id_for_token(&self, token: &str) -> Option<ScriptedToken> {
        self.issued.lock().unwrap().iter().find(|issued| issued.token == token).cloned()
    }
}

fn sse_text(text: &str) -> String {
    let frame = json!({"id": "chat", "choices": [{"delta": {"content": text}, "finish_reason": null}]});
    format!("data: {frame}\n\n")
}

fn sse_text_done(text: &str) -> String {
    let frame = json!({"id": "chat", "choices": [{"delta": {"content": text}, "finish_reason": "stop"}]});
    format!("data: {frame}\n\n")
}

fn sse_tool(id: &str, name: &str, args: Value) -> String {
    let frame = json!({"choices": [{"delta": {"tool_calls": [{
        "index": 0, "id": id,
        "function": {"name": name, "arguments": args.to_string()}
    }]}, "finish_reason": "tool_calls"}]});
    format!("data: {frame}\n\n")
}

fn sse_text_usage_tool(text: &str, prompt: u64, completion: u64, id: &str, name: &str, args: Value) -> String {
    let first = json!({"choices": [{"delta": {"content": text}, "finish_reason": null}]});
    let last = json!({
        "choices": [{"delta": {"tool_calls": [{
            "index": 0, "id": id,
            "function": {"name": name, "arguments": args.to_string()}
        }]}, "finish_reason": "tool_calls"}],
        "usage": {"prompt_tokens": prompt, "completion_tokens": completion, "total_tokens": prompt + completion},
    });
    format!("data: {first}\n\ndata: {last}\n\ndata: [DONE]\n\n")
}
fn sse_error(message: &str) -> String {
    format!("data: {}\n\n", json!({"error": {"message": message}}))
}

fn report_body(status: &str, summary: &str) -> String {
    sse_tool("report", "final_report", json!({
        "status": status,
        "summary": summary,
        "files_changed": [],
        "tests_run": [],
        "open_questions": [],
    })) + "data: [DONE]\n\n"
}

async fn scripted_issue(State(st): State<Scripted>, Json(body): Json<Value>) -> Json<Value> {
    let issued = {
        let mut all = st.issued.lock().unwrap();
        let n = all.len() + 1;
        let issued = ScriptedToken {
            id: format!("tok-{n}"),
            token: format!("test-token-{n}"),
            task_id: body["task_id"].as_str().unwrap_or("261202-steps").to_owned(),
            project: body["project"].as_str().unwrap_or("demo").to_owned(),
            bot: body["bot"].as_str().map(str::to_owned),
            expires_at: st.ttl_s.map(|ttl| chrono::Utc::now().timestamp() + ttl).unwrap_or(4_000_000_000),
        };
        all.push(issued.clone());
        issued
    };
    st.events.lock().unwrap().push(format!("issue:{}", issued.id));
    Json(json!({
        "id": issued.id, "token": issued.token, "task_id": issued.task_id, "project": issued.project,
        "expires_at": issued.expires_at
    }))
}

async fn scripted_list(State(st): State<Scripted>) -> Json<Value> {
    st.events.lock().unwrap().push("list".to_owned());
    let now = chrono::Utc::now().timestamp();
    let revoked = st.revoked.lock().unwrap().clone();
    let tokens: Vec<Value> = st.issued.lock().unwrap().iter().filter(|issued| !revoked.contains(&issued.id)).map(|issued| {
        json!({"id": issued.id, "task_id": issued.task_id, "project": issued.project, "expires_at": issued.expires_at, "state": if issued.expires_at > now { "live" } else { "expired" }})
    }).collect();
    Json(json!({"tokens": tokens}))
}

async fn scripted_usage(State(st): State<Scripted>, AxumPath(id): AxumPath<String>) -> Json<Value> {
    st.events.lock().unwrap().push(format!("usage:{id}"));
    Json(json!({
        "prompt_tokens": 100, "completion_tokens": 10, "cache_read_tokens": 40,
        "requests": st.calls.load(Ordering::SeqCst), "requests_without_usage": 0,
    }))
}

async fn scripted_models(State(st): State<Scripted>) -> Json<Value> {
    Json(st.catalogue.clone().unwrap_or_else(|| json!({"data": [{"id": "deepseek-v4-flash"}]})))
}

async fn scripted_revoke(State(st): State<Scripted>, AxumPath(id): AxumPath<String>) -> &'static str {
    st.events.lock().unwrap().push(format!("revoke:{id}"));
    st.revoked.lock().unwrap().push(id);
    "revoked"
}

async fn scripted_chat(State(st): State<Scripted>, headers: axum::http::HeaderMap, Json(body): Json<Value>) -> Response {
    let Some(token) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")) else {
        return (axum::http::StatusCode::UNAUTHORIZED, "bad token").into_response();
    };
    let Some(issued) = st.id_for_token(token) else {
        return (axum::http::StatusCode::UNAUTHORIZED, "bad token").into_response();
    };
    let id = issued.id;
    let refused = st.revoked.lock().unwrap().iter().any(|r| r == &id) || issued.expires_at <= chrono::Utc::now().timestamp();
    if refused {
        st.events.lock().unwrap().push(format!("chat:{id}:401"));
        return (axum::http::StatusCode::UNAUTHORIZED, [(header::CONTENT_TYPE, "application/json")], r#"{"error":{"message":"token is unknown, revoked or expired","type":"gateway_error"}}"#).into_response();
    };
    let n = st.calls.fetch_add(1, Ordering::SeqCst);
    st.events.lock().unwrap().push(format!("chat:{id}:{n}"));
    st.bodies.lock().unwrap().push(body);
    st.at.lock().unwrap().push(std::time::Instant::now());
    if let Some((at, delay)) = &st.delay {
        if *at == n {
            tokio::time::sleep(*delay).await;
        }
    }
    if let Some((status, message)) = st.refusals.get(n) {
        return (axum::http::StatusCode::from_u16(*status).unwrap(), message.clone()).into_response();
    }
    if n == 0 {
        if let Some(wt) = &st.worktree {
            let (writes, stage) = st.edit.clone().unwrap_or_else(|| (vec![("calc.py".to_owned(), "def add(a, b):\n    return a + b  # changed\n".to_owned())], false));
            for (path, text) in &writes {
                std::fs::write(wt.join(path), text).unwrap();
            }
            if stage {
                let first = writes.first().map(|(p, _)| p.as_str()).unwrap_or("calc.py");
                std::process::Command::new("git").args(["-C", &wt.to_string_lossy(), "add", first]).status().unwrap();
            }
        }
        if let Some((store, task)) = &st.note {
            store.append_note(task, "host", "A note written while the round ran.").unwrap();
        }
    }
    if let Some(responder) = &st.responder {
        if let Some(reply) = st.bodies.lock().unwrap().last().and_then(|sent| responder(n, sent)) {
            return ([(header::CONTENT_TYPE, "text/event-stream")], reply).into_response();
        }
    }
    let body = st.script.get(n).or_else(|| st.script.last()).cloned().unwrap_or_default();
    ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
}

async fn scripted_gateway_answering(script: Vec<String>, responder: Responder) -> (String, Scripted) {
    let mut st = Scripted::new(script);
    st.responder = Some(responder);
    serve_gateway(st).await
}

async fn scripted_gateway(script: Vec<String>) -> (String, Scripted) {
    scripted_gateway_with(script, None).await
}

async fn scripted_gateway_noting(script: Vec<String>, store: Store, task: &str) -> (String, Scripted) {
    let mut st = Scripted::new(script);
    st.note = Some((store, task.to_owned()));
    serve_gateway(st).await
}

async fn scripted_gateway_writing(script: Vec<String>, worktree: PathBuf) -> (String, Scripted) {
    scripted_gateway_with(script, Some(worktree)).await
}

async fn scripted_gateway_with(script: Vec<String>, worktree: Option<PathBuf>) -> (String, Scripted) {
    let mut st = Scripted::new(script);
    st.worktree = worktree;
    serve_gateway(st).await
}

async fn scripted_gateway_editing(script: Vec<String>, worktree: PathBuf, writes: &[(&str, &str)], stage: bool) -> (String, Scripted) {
    let mut st = Scripted::new(script);
    st.worktree = Some(worktree);
    st.edit = Some((writes.iter().map(|(p, t)| ((*p).to_owned(), (*t).to_owned())).collect(), stage));
    serve_gateway(st).await
}

async fn scripted_gateway_catalogue(script: Vec<String>, catalogue: Value) -> (String, Scripted) {
    let mut st = Scripted::new(script);
    st.catalogue = Some(catalogue);
    serve_gateway(st).await
}

async fn refusing_gateway(script: Vec<String>, refusals: Vec<(u16, String)>) -> (String, Scripted) {
    let mut st = Scripted::new(script);
    st.refusals = Arc::new(refusals);
    serve_gateway(st).await
}

async fn expiring_gateway(script: Vec<String>, ttl_s: i64, delay_at: usize, delay: Duration) -> (String, Scripted) {
    let mut st = Scripted::new(script);
    st.ttl_s = Some(ttl_s);
    st.delay = Some((delay_at, delay));
    serve_gateway(st).await
}

async fn serve_gateway(st: Scripted) -> (String, Scripted) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new()
        .route("/admin/tokens", post(scripted_issue).get(scripted_list))
        .route("/admin/tokens/{id}/usage", axum::routing::get(scripted_usage))
        .route("/admin/tokens/{id}", axum::routing::delete(scripted_revoke))
        .route("/v1/models", axum::routing::get(scripted_models))
        .route("/v1/chat/completions", post(scripted_chat))
        .with_state(st.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
    (format!("http://{addr}"), st)
}

async fn run_with_token(ctx: &Ctx<Store, Gateway>, input: &AgentIn, gateway: &Gateway) -> (RoundOut, Value) {
    let issued = gateway.issue(&input.task, &input.project, 60).await.unwrap();
    let out = run_round(ctx, input, &issued.token, 1, None).await.unwrap();
    let usage = gateway.usage(&issued.id).await.unwrap();
    gateway.revoke(&issued.id).await.unwrap();
    (out, usage)
}
