#![allow(unreachable_pub)]
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use futures::StreamExt as _;
use serde_json::{Value, json};

use crate::cli::args::Args;
use crate::cli::client::cut;
use crate::cli::doctor::{Line, gateway, http};
use crate::cli::paths::Paths;
use crate::gateway::Gateway;
use crate::store::Store;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const TOKEN_TTL_S: u64 = 120;
const TOOL: &str = "ping";
const MAX_TOKENS: u64 = 256;

pub async fn run(a: Args) -> anyhow::Result<()> {
    a.check(&["model", "project"], &[])?;
    let p = Paths { home: Paths::detect() };
    let ports = p.try_ports()?;
    let gw = gateway(&p, &ports);
    let model = configured_model(&a, &p, &gw).await?;
    let lines = check(&gw, &model).await;
    for line in &lines {
        println!("{}", line.text());
    }
    if lines.iter().any(|l| !l.ok) {
        std::process::exit(1);
    }
    Ok(())
}

pub async fn configured_model(a: &Args, p: &Paths, gw: &Gateway) -> anyhow::Result<String> {
    if let Some(m) = a.value("model").map(str::trim).filter(|m| !m.is_empty()) {
        return Ok(m.to_owned());
    }
    if let Some(m) = project_model(p, a.value("project"))? {
        return Ok(m);
    }
    let catalog = gw.catalog().await.context("the model is not given (--model) and the gateway's models cannot be read; is `sandbar up` done?")?;
    catalog.first().map(|m| m.id.clone()).context("the model is not given (--model) and the gateway serves no model")
}

fn project_model(p: &Paths, project: Option<&str>) -> anyhow::Result<Option<String>> {
    let store = Store::open_read_only(&p.home)?;
    let row = match project {
        Some(id) => Some(store.project(id)?.with_context(|| format!("project {id:?} is not registered"))?),
        None => {
            let projects = store.projects()?;
            (projects.len() == 1).then(|| projects[0].clone())
        }
    };
    let Some(row) = row else { return Ok(None) };
    let loaded = crate::project::load_workspace(Path::new(&row.workspace)).map_err(|r| anyhow::anyhow!("project {:?}: {r}", row.id))?;
    let role = crate::roles::resolve_role(&loaded, crate::roles::TASK_ROLE).map_err(|m| anyhow::anyhow!("project {:?}: {m}", row.id))?;
    Ok(role.model)
}

pub async fn check(gw: &Gateway, model: &str) -> Vec<Line> {
    let issued = match gw.issue("check", "_check", TOKEN_TTL_S).await {
        Ok(issued) => issued,
        Err(e) => return vec![Line::failed("gateway", format!("a token cannot be issued for the check: {e:#}"))],
    };
    let lines = vec![reply_line(gw, model, &issued.token).await, tool_line(gw, model, &issued.token).await, stream_line(gw, model, &issued.token).await];
    if let Err(e) = gw.revoke(&issued.id).await {
        eprintln!("[check] the check's token {} could not be revoked: {e:#}", issued.id);
    }
    lines
}

fn elapsed(t0: Instant) -> String {
    format!("{} ms", t0.elapsed().as_millis())
}

async fn post(gw: &Gateway, token: &str, body: &Value) -> Result<reqwest::Response, String> {
    let url = format!("{}/v1/chat/completions", gw.proxy);
    let resp = http(REQUEST_TIMEOUT).post(&url).bearer_auth(token).json(body).send().await.map_err(|e| format!("{url} is not reachable: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(format!("{url} answered {status}: {}", cut(&text, 200)));
    }
    Ok(resp)
}

async fn post_json(gw: &Gateway, token: &str, body: &Value) -> Result<Value, String> {
    let resp = post(gw, token, body).await?;
    let text = resp.text().await.map_err(|e| format!("the answer cannot be read: {e}"))?;
    serde_json::from_str(&text).map_err(|_| format!("the answer is not JSON: {}", cut(&text, 200)))
}

fn finish_reason(v: &Value) -> &str {
    v.pointer("/choices/0/finish_reason").and_then(Value::as_str).unwrap_or("-")
}

pub async fn reply_line(gw: &Gateway, model: &str, token: &str) -> Line {
    let t0 = Instant::now();
    let body = json!({"model": model, "messages": [{"role": "user", "content": "Reply with one word: ok"}], "max_tokens": 1});
    let v = match post_json(gw, token, &body).await {
        Ok(v) => v,
        Err(e) => return Line::failed("reply", e),
    };
    if v.pointer("/choices/0").is_some_and(Value::is_object) {
        Line::ok("reply", format!("{model} answered in {} (finish_reason {})", elapsed(t0), finish_reason(&v)))
    } else {
        Line::failed("reply", format!("{model} answered in {} without a choice: {}", elapsed(t0), cut(&v.to_string(), 200)))
    }
}

pub async fn tool_line(gw: &Gateway, model: &str, token: &str) -> Line {
    let t0 = Instant::now();
    let body = json!({
        "model": model,
        "messages": [{"role": "user", "content": format!("Call the {TOOL} tool now.")}],
        "tools": [{"type": "function", "function": {"name": TOOL, "description": "Answers with pong; it takes no argument.", "parameters": {"type": "object", "properties": {}}}}],
        "tool_choice": "auto",
        "max_tokens": MAX_TOKENS,
    });
    let v = match post_json(gw, token, &body).await {
        Ok(v) => v,
        Err(e) => return Line::failed("tool call", e),
    };
    match v.pointer("/choices/0/message/tool_calls/0/function/name").and_then(Value::as_str) {
        Some(name) => Line::ok("tool call", format!("{model} called {name} in {}", elapsed(t0))),
        None => {
            let said = v.pointer("/choices/0/message/content").and_then(Value::as_str).unwrap_or_default();
            let said = if said.trim().is_empty() { String::new() } else { format!(" (said: {})", cut(said, 80)) };
            Line::failed("tool call", format!("{model} answered in {} without a tool call{said}", elapsed(t0)))
        }
    }
}

pub async fn stream_line(gw: &Gateway, model: &str, token: &str) -> Line {
    let t0 = Instant::now();
    let body = json!({"model": model, "messages": [{"role": "user", "content": "Count from one to three."}], "stream": true, "max_tokens": MAX_TOKENS});
    let resp = match post(gw, token, &body).await {
        Ok(resp) => resp,
        Err(e) => return Line::failed("stream", e),
    };
    match read_stream(resp).await {
        Err(e) => Line::failed("stream", format!("{model} streamed for {} before failing: {e}", elapsed(t0))),
        Ok(0) => Line::failed("stream", format!("{model} streamed no chunk in {}", elapsed(t0))),
        Ok(n) => Line::ok("stream", format!("{model} streamed {n} chunk(s) in {}", elapsed(t0))),
    }
}

async fn read_stream(resp: reqwest::Response) -> Result<usize, String> {
    let mut stream = resp.bytes_stream();
    let mut buf: Vec<u8> = Vec::new();
    let mut chunks = 0usize;
    loop {
        let Some(item) = stream.next().await else { break };
        buf.extend_from_slice(&item.map_err(|e| format!("the stream broke: {e}"))?);
        while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let line = String::from_utf8_lossy(&buf[..pos]).into_owned();
            buf.drain(..=pos);
            let Some(data) = line.trim().strip_prefix("data:") else { continue };
            let data = data.trim();
            if data == "[DONE]" {
                return Ok(chunks);
            }
            let Ok(v) = serde_json::from_str::<Value>(data) else { continue };
            if v.get("choices").and_then(Value::as_array).is_some_and(|c| !c.is_empty()) {
                chunks += 1;
            }
        }
    }
    Ok(chunks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::{Path as AxumPath, State};
    use axum::http::{HeaderMap, StatusCode, header};
    use axum::response::{IntoResponse, Response};
    use axum::routing::{delete, get, post};
    use axum::Json;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Provider {
        Answers,
        DropsToolCall,
        DropsStream,
        RefusesTokens,
    }

    #[derive(Clone)]
    struct Fake {
        provider: Provider,
        chat: Arc<AtomicUsize>,
        issued: Arc<AtomicUsize>,
        revoked: Arc<Mutex<Vec<String>>>,
        bearers: Arc<Mutex<Vec<String>>>,
        bodies: Arc<Mutex<Vec<Value>>>,
    }

    fn bearer(headers: &HeaderMap) -> Option<String> {
        headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ").map(str::to_owned))
    }

    async fn fg_issue(State(st): State<Fake>) -> (StatusCode, Json<Value>) {
        st.issued.fetch_add(1, Ordering::SeqCst);
        if st.provider == Provider::RefusesTokens {
            return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": {"message": "cannot issue token: database is locked", "type": "gateway_error"}})));
        }
        (StatusCode::CREATED, Json(json!({"id": "tok-check", "token": "sbt-check", "task_id": "check", "project": "_check", "expires_at": 4_000_000_000u64})))
    }

    async fn fg_revoke(State(st): State<Fake>, AxumPath(id): AxumPath<String>) -> Json<Value> {
        st.revoked.lock().unwrap().push(id.clone());
        Json(json!({"id": id, "revoked": true}))
    }

    async fn fg_models(State(_st): State<Fake>, headers: HeaderMap) -> (StatusCode, Json<Value>) {
        if bearer(&headers).as_deref() != Some("sbt-check") {
            return (StatusCode::UNAUTHORIZED, Json(json!({"error": {"message": "missing bearer token", "type": "gateway_error"}})));
        }
        (StatusCode::OK, Json(json!({"object": "list", "data": [{"id": "fake-first"}, {"id": "fake-second"}]})))
    }

    fn frame(delta: Value, finish: Option<&str>) -> String {
        format!("data: {}\n\n", json!({"id": "c1", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]}))
    }

    async fn fg_chat(State(st): State<Fake>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
        st.chat.fetch_add(1, Ordering::SeqCst);
        st.bearers.lock().unwrap().push(bearer(&headers).unwrap_or_default());
        st.bodies.lock().unwrap().push(body.clone());
        if bearer(&headers).as_deref() != Some("sbt-check") {
            return (StatusCode::UNAUTHORIZED, Json(json!({"error": {"message": "token is unknown, revoked or expired", "type": "gateway_error"}}))).into_response();
        }
        if body.get("stream").and_then(Value::as_bool) == Some(true) {
            if st.provider == Provider::DropsStream {
                return (StatusCode::OK, [(header::CONTENT_TYPE, "text/event-stream")], "data: [DONE]\n\n".to_owned()).into_response();
            }
            let sse = format!("{}{}{}data: [DONE]\n\n", frame(json!({"role": "assistant"}), None), frame(json!({"content": "one two three"}), None), frame(json!({}), Some("stop")));
            return (StatusCode::OK, [(header::CONTENT_TYPE, "text/event-stream")], sse).into_response();
        }
        if body.get("tools").is_some() {
            return if st.provider == Provider::DropsToolCall {
                Json(json!({"choices": [{"index": 0, "message": {"role": "assistant", "content": "I would rather not call anything."}, "finish_reason": "stop"}]})).into_response()
            } else {
                Json(json!({"choices": [{"index": 0, "message": {"role": "assistant", "content": null, "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "ping", "arguments": "{}"}}]}, "finish_reason": "tool_calls"}]})).into_response()
            };
        }
        Json(json!({"choices": [{"index": 0, "message": {"role": "assistant", "content": "ok"}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 5, "completion_tokens": 1, "total_tokens": 6}})).into_response()
    }

    async fn fake(provider: Provider) -> (Gateway, Fake) {
        let st = Fake {
            provider,
            chat: Arc::default(),
            issued: Arc::default(),
            revoked: Arc::default(),
            bearers: Arc::default(),
            bodies: Arc::default(),
        };
        let admin = axum::Router::new().route("/admin/tokens", post(fg_issue)).route("/admin/tokens/{id}", delete(fg_revoke)).with_state(st.clone());
        let proxy = axum::Router::new().route("/v1/models", get(fg_models)).route("/v1/chat/completions", post(fg_chat)).with_state(st.clone());
        let admin_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let admin_url = format!("http://{}", admin_listener.local_addr().unwrap());
        let proxy_url = format!("http://{}", proxy_listener.local_addr().unwrap());
        tokio::spawn(async move {
            axum::serve(admin_listener, admin).await.unwrap();
        });
        tokio::spawn(async move {
            axum::serve(proxy_listener, proxy).await.unwrap();
        });
        (Gateway::with_proxy(&admin_url, &proxy_url), st)
    }

    #[tokio::test]
    async fn a_provider_that_answers_all_three_prints_three_lines_and_exits_zero() {
        let (gw, st) = fake(Provider::Answers).await;
        let lines = check(&gw, "fake-model").await;
        assert_eq!(lines.len(), 3, "one line per request: {:?}", lines.iter().map(Line::text).collect::<Vec<_>>());
        assert!(lines.iter().all(|l| l.ok), "{:?}", lines.iter().map(Line::text).collect::<Vec<_>>());
        assert_eq!(lines.iter().map(|l| l.name).collect::<Vec<_>>(), vec!["reply", "tool call", "stream"]);
        assert!(lines.iter().all(|l| l.detail.contains(" ms")), "each line carries the latency: {:?}", lines.iter().map(Line::text).collect::<Vec<_>>());
        assert!(lines[0].detail.starts_with("fake-model answered in ") && lines[0].detail.ends_with("(finish_reason stop)"), "{}", lines[0].detail);
        assert!(lines[1].detail.starts_with("fake-model called ping in "), "{}", lines[1].detail);
        assert!(lines[2].detail.starts_with("fake-model streamed 3 chunk(s) in "), "{}", lines[2].detail);
        assert_eq!(st.chat.load(Ordering::SeqCst), 3, "exactly three requests reach the model");
        assert_eq!(st.issued.load(Ordering::SeqCst), 1);
        assert_eq!(*st.revoked.lock().unwrap(), vec!["tok-check".to_owned()], "the token is revoked after the three requests");
        assert!(st.bearers.lock().unwrap().iter().all(|b| b == "sbt-check"), "every request carries the token: {:?}", st.bearers.lock().unwrap());
        let bodies = st.bodies.lock().unwrap();
        assert!(bodies.iter().all(|b| b["model"] == "fake-model"), "every request names the model: {bodies:?}");
        assert_eq!(bodies[0]["max_tokens"], 1, "the first request asks for one token");
        assert_eq!(bodies[0]["stream"], Value::Null, "the first request is not streamed");
        assert!(bodies[1]["tools"][0]["function"]["name"] == "ping" && bodies[1]["tool_choice"] == "auto", "the second request offers the tool: {}", bodies[1]);
        assert_eq!(bodies[2]["stream"], true, "the third request is streamed");
    }

    #[tokio::test]
    async fn a_provider_that_drops_the_tool_call_names_that_line_and_the_check_fails() {
        let (gw, st) = fake(Provider::DropsToolCall).await;
        let lines = check(&gw, "fake-model").await;
        assert_eq!(lines.len(), 3);
        assert!(lines[0].ok && lines[2].ok, "{:?}", lines.iter().map(Line::text).collect::<Vec<_>>());
        assert!(!lines[1].ok, "the tool-call line is the failed one: {:?}", lines.iter().map(Line::text).collect::<Vec<_>>());
        assert_eq!(lines[1].name, "tool call");
        assert!(lines[1].detail.starts_with("fake-model answered in ") && lines[1].detail.contains("without a tool call (said: I would rather not call anything.)"), "{}", lines[1].detail);
        assert!(lines.iter().any(|l| !l.ok), "so the exit is non-zero");
        assert_eq!(st.chat.load(Ordering::SeqCst), 3, "all three requests are still made");
        assert_eq!(*st.revoked.lock().unwrap(), vec!["tok-check".to_owned()]);
    }

    #[tokio::test]
    async fn a_provider_that_drops_the_stream_fails_the_stream_line() {
        let (gw, _st) = fake(Provider::DropsStream).await;
        let lines = check(&gw, "fake-model").await;
        assert!(lines[0].ok && lines[1].ok);
        assert!(!lines[2].ok);
        assert_eq!(lines[2].name, "stream");
        assert!(lines[2].detail.contains("streamed no chunk in "), "{}", lines[2].detail);
    }

    #[tokio::test]
    async fn a_gateway_that_will_not_issue_a_token_fails_before_any_request_and_one_that_is_down_is_named() {
        let (gw, st) = fake(Provider::RefusesTokens).await;
        let lines = check(&gw, "fake-model").await;
        assert_eq!(lines.len(), 1, "{:?}", lines.iter().map(Line::text).collect::<Vec<_>>());
        assert!(!lines[0].ok);
        assert_eq!(lines[0].name, "gateway");
        assert!(lines[0].detail.contains("cannot issue token: database is locked"), "{}", lines[0].detail);
        assert_eq!(st.chat.load(Ordering::SeqCst), 0, "no request reaches a model without a token");
        let down = Gateway::with_proxy("http://127.0.0.1:1", "http://127.0.0.1:1");
        let lines = check(&down, "fake-model").await;
        assert_eq!(lines.len(), 1);
        assert!(lines[0].detail.contains("a token cannot be issued for the check"), "{}", lines[0].detail);
    }

    fn args(argv: &[&str]) -> Args {
        Args::parse(&argv.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap()
    }

    fn registered(tag: &str, projects: &[(&str, &str)]) -> (Paths, Vec<std::path::PathBuf>) {
        let d = crate::test_dir(tag);
        let home = d.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let store = Store::open(&home).unwrap();
        let mut dirs = Vec::new();
        for (id, model) in projects {
            let ws = d.join(id);
            let repo = ws.join("app");
            std::fs::create_dir_all(&repo).unwrap();
            let g = |a: &[&str]| crate::project::git(&repo, a).unwrap();
            g(&["init", "-q", "-b", "main"]);
            std::fs::write(
                repo.join("sandbar.project"),
                format!("version = 1\nname = \"{id}\"\n[[repositories]]\nid = \"app\"\nbranch = \"main\"\nmode = \"fast-forward\"\n[roles.developer]\nagent = \"pi\"\nmodel = \"{model}\"\npermission = \"workspace-write\"\n"),
            )
            .unwrap();
            std::fs::write(repo.join("f"), "one").unwrap();
            g(&["add", "-A"]);
            g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
            std::os::unix::fs::symlink("app/sandbar.project", ws.join("sandbar.project")).unwrap();
            store.upsert_project(id, &ws.to_string_lossy()).unwrap();
            dirs.push(ws);
        }
        (Paths { home }, dirs)
    }

    #[tokio::test]
    async fn the_model_is_the_flag_then_the_projects_task_role_then_the_gateways_first() {
        let down = Gateway::with_proxy("http://127.0.0.1:1", "http://127.0.0.1:1");
        let (p, _ws) = registered("check-model-flag", &[("demo", "glm-5.4")]);
        assert_eq!(configured_model(&args(&["--model", " deepseek-v4-pro "]), &p, &down).await.unwrap(), "deepseek-v4-pro", "the flag wins, trimmed, and nothing is asked");
        assert_eq!(configured_model(&args(&[]), &p, &down).await.unwrap(), "glm-5.4", "the one registered project's task role names the model, and nothing is asked");
        assert_eq!(configured_model(&args(&["--project", "demo"]), &p, &down).await.unwrap(), "glm-5.4");
        let e = configured_model(&args(&["--project", "nope"]), &p, &down).await.unwrap_err().to_string();
        assert!(e.contains("project \"nope\" is not registered"), "{e}");
        let _ = std::fs::remove_dir_all(p.home.parent().unwrap());

        let (p, _ws) = registered("check-model-two", &[("one", "m-one"), ("two", "m-two")]);
        let (gw, _st) = fake(Provider::Answers).await;
        assert_eq!(configured_model(&args(&[]), &p, &gw).await.unwrap(), "fake-first", "two projects and no choice: the gateway's first model");
        assert_eq!(configured_model(&args(&["--project", "two"]), &p, &gw).await.unwrap(), "m-two");
        let _ = std::fs::remove_dir_all(p.home.parent().unwrap());

        let d = crate::test_dir("check-model-none");
        let p = Paths { home: d.join("home") };
        let (gw, _st) = fake(Provider::Answers).await;
        assert_eq!(configured_model(&args(&[]), &p, &gw).await.unwrap(), "fake-first", "no project registered: the gateway's first model");
        let e = configured_model(&args(&[]), &p, &down).await.unwrap_err().to_string();
        assert!(e.contains("the gateway's models cannot be read"), "{e}");
        let _ = std::fs::remove_dir_all(d);
    }
}
