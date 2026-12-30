//! The web tools' HTTP behaviour, against local servers: an ordinary HTTP server for
//! `web_fetch` (HTML reduction, JSON pass-through, a 404 with its status, truncation, an
//! image) and a fake gateway for `web_search` (results parsed, the not-configured answer).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use rpi_agent::{AgentError, AgentTool, AgentToolResult, TextContentOrImage};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use sandbar_agent::web::{DEFAULT_MAX_CHARS, WebAccess, web_tools};

async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

#[derive(Clone, Default)]
struct Provider;

async fn html() -> Response {
    let body = "<html><head><title>hidden</title><style>p{color:red}</style></head>\
        <body><h1>Hello</h1><p>World &amp; friends.</p>\
        <script>bad()</script><a href=\"https://example.test/docs\">the docs</a></body></html>";
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], body).into_response()
}

async fn json_body() -> Response {
    ([(header::CONTENT_TYPE, "application/json")], r#"{"ok":true,"items":[1,2]}"#).into_response()
}

async fn missing() -> Response {
    let body = format!("missing page {}", "x".repeat(600));
    (StatusCode::NOT_FOUND, body).into_response()
}

async fn big() -> Response {
    ([(header::CONTENT_TYPE, "text/plain")], "a".repeat(100)).into_response()
}

async fn redirect() -> Response {
    (StatusCode::FOUND, [(header::LOCATION, "/html")]).into_response()
}

async fn png() -> Response {
    ([(header::CONTENT_TYPE, "image/png")], vec![0x89u8, b'P', b'N', b'G', 1, 2, 3, 4]).into_response()
}

async fn fetch_server() -> String {
    let app = Router::new()
        .route("/html", get(html))
        .route("/json", get(json_body))
        .route("/missing", get(missing))
        .route("/big", get(big))
        .route("/redirect", get(redirect))
        .route("/image.png", get(png));
    serve(app).await
}

fn find(tools: &[Arc<dyn AgentTool>], name: &str) -> Arc<dyn AgentTool> {
    tools.iter().find(|t| t.label() == name).unwrap_or_else(|| panic!("no {name} tool")).clone()
}

fn access(gateway: &str, vision: bool) -> Vec<Arc<dyn AgentTool>> {
    web_tools(WebAccess::new(gateway, "test-token", vision))
}

async fn call(tool: &Arc<dyn AgentTool>, args: Value) -> Result<AgentToolResult, AgentError> {
    tool.execute("call-1", args, CancellationToken::new(), Arc::new(|_| {})).await
}

fn text(result: &AgentToolResult) -> String {
    result
        .content
        .iter()
        .filter_map(|c| match c {
            TextContentOrImage::Text(t) => Some(t.text.clone()),
            TextContentOrImage::Image(_) => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn html_is_reduced_to_readable_text() {
    let base = fetch_server().await;
    let tools = access("http://127.0.0.1:1", false);
    let fetch = find(&tools, "web_fetch");
    let out = call(&fetch, json!({"url": format!("{base}/html")})).await.unwrap();
    let body = text(&out);
    assert!(body.contains("Hello") && body.contains("World & friends."), "{body}");
    assert!(body.contains("the docs (https://example.test/docs)"), "{body}");
    assert!(!body.contains("bad()") && !body.contains("hidden") && !body.contains("color:red"), "{body}");
    assert!(!body.contains("<h1>"), "the tags are gone: {body}");
}

#[tokio::test]
async fn json_and_plain_text_pass_through() {
    let base = fetch_server().await;
    let tools = access("http://127.0.0.1:1", false);
    let fetch = find(&tools, "web_fetch");
    let out = call(&fetch, json!({"url": format!("{base}/json")})).await.unwrap();
    assert_eq!(text(&out), r#"{"ok":true,"items":[1,2]}"#);
    let out = call(&fetch, json!({"url": format!("{base}/big"), "max_chars": 200})).await.unwrap();
    assert_eq!(text(&out), "a".repeat(100), "a body under the limit is not marked truncated");
}

#[tokio::test]
async fn a_non_200_answers_with_its_status_and_the_first_300_characters() {
    let base = fetch_server().await;
    let tools = access("http://127.0.0.1:1", false);
    let fetch = find(&tools, "web_fetch");
    let out = call(&fetch, json!({"url": format!("{base}/missing")})).await.unwrap();
    let body = text(&out);
    assert!(body.starts_with("HTTP 404 Not Found\n"), "{body}");
    let shown = body.strip_prefix("HTTP 404 Not Found\n").unwrap().chars().count();
    assert_eq!(shown, 300, "only the first 300 characters of the body are shown");
    assert!(body.contains("missing page"), "{body}");
    assert_eq!(out.details["status"], 404);
}

#[tokio::test]
async fn a_long_result_is_truncated_and_names_the_total_size() {
    let base = fetch_server().await;
    let tools = access("http://127.0.0.1:1", false);
    let fetch = find(&tools, "web_fetch");
    let out = call(&fetch, json!({"url": format!("{base}/big"), "max_chars": 10})).await.unwrap();
    let body = text(&out);
    assert!(body.starts_with("aaaaaaaaaa\n\n"), "{body}");
    assert!(body.contains("[web_fetch: truncated to 10 of 100 characters]"), "{body}");
    assert_eq!(out.details["truncated"], true);
    assert_eq!(out.details["characters"], 100);
}

#[tokio::test]
async fn redirects_are_followed() {
    let base = fetch_server().await;
    let tools = access("http://127.0.0.1:1", false);
    let fetch = find(&tools, "web_fetch");
    let out = call(&fetch, json!({"url": format!("{base}/redirect")})).await.unwrap();
    assert!(text(&out).contains("Hello"));
    assert_eq!(out.details["url"], format!("{base}/html"), "the final URL is reported");
}

#[tokio::test]
async fn an_image_is_content_for_a_model_with_vision_and_a_description_without_it() {
    let base = fetch_server().await;
    let url = format!("{base}/image.png");

    let without = access("http://127.0.0.1:1", false);
    let out = call(&find(&without, "web_fetch"), json!({"url": url})).await.unwrap();
    assert_eq!(text(&out), "image/png (8 bytes)");
    assert!(matches!(out.content[0], TextContentOrImage::Text(_)));

    let with = access("http://127.0.0.1:1", true);
    let out = call(&find(&with, "web_fetch"), json!({"url": url})).await.unwrap();
    match &out.content[0] {
        TextContentOrImage::Image(image) => {
            assert_eq!(image.mime_type, "image/png");
            use base64::Engine as _;
            assert_eq!(base64::engine::general_purpose::STANDARD.decode(image.data.as_bytes()).unwrap(), vec![0x89u8, b'P', b'N', b'G', 1, 2, 3, 4]);
        }
        other => panic!("expected image content, got {other:?}"),
    }
}

#[tokio::test]
async fn the_default_limit_is_twenty_thousand_characters() {
    assert_eq!(DEFAULT_MAX_CHARS, 20_000);
}

async fn search_ok(State(_st): State<Provider>, headers: HeaderMap, Json(request): Json<Value>) -> Response {
    if headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) != Some("Bearer test-token") {
        return (StatusCode::UNAUTHORIZED, "bad token").into_response();
    }
    assert_eq!(request["query"], "rust");
    assert_eq!(request["max_results"], 2);
    Json(json!({"provider": "tavily", "query": "rust", "results": [
        {"title": "Rust", "url": "https://rust-lang.org", "snippet": "A language."},
        {"title": "Docs", "url": "https://docs.rs", "snippet": "The docs."}
    ]}))
    .into_response()
}

async fn search_missing_key(State(calls): State<Arc<AtomicUsize>>) -> Response {
    calls.fetch_add(1, Ordering::SeqCst);
    (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error": {"message": "search is not configured", "type": "gateway_error"}}))).into_response()
}

#[tokio::test]
async fn web_search_parses_the_gateways_results() {
    let app = Router::new().route("/v1/search", post(search_ok)).with_state(Provider::default());
    let gateway = serve(app).await;
    let tools = access(&gateway, false);
    let search = find(&tools, "web_search");
    let out = call(&search, json!({"query": "rust", "max_results": 2})).await.unwrap();
    let body = text(&out);
    assert!(body.contains("1. Rust") && body.contains("https://rust-lang.org") && body.contains("A language."), "{body}");
    assert!(body.contains("2. Docs") && body.contains("https://docs.rs") && body.contains("The docs."), "{body}");
    assert_eq!(out.details["provider"], "tavily");
    assert_eq!(out.details["results"][1]["url"], "https://docs.rs");
}

#[tokio::test]
async fn web_search_answers_that_search_is_not_configured_instead_of_failing() {
    let calls = Arc::new(AtomicUsize::new(0));
    let app = Router::new().route("/v1/search", post(search_missing_key)).with_state(calls.clone());
    let gateway = serve(app).await;
    let tools = access(&gateway, false);
    let out = call(&find(&tools, "web_search"), json!({"query": "rust"})).await.unwrap();
    assert_eq!(text(&out), "search is not configured");
    assert_eq!(calls.load(Ordering::SeqCst), 1, "the gateway was asked once; the tool did not retry elsewhere");
}
