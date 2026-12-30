//! The web tools: `web_fetch` reads one URL, `web_search` asks the gateway's search provider.
//!
//! Both are read-only and every permission gets them: they need no sandbox, no file and no
//! command. `web_fetch` is an ordinary HTTP GET through the proxy environment the serve
//! process already passes (`HTTPS_PROXY`, `HTTP_PROXY`, `NO_PROXY`); a loopback URL is called
//! directly, the way the sandbox environment already adds `127.0.0.1,localhost` to
//! `NO_PROXY`. HTML is reduced to readable plain text by `nanohtml2text` (a zero-dependency
//! parser: scripts, styles and titles are dropped, links become `text (url)`), JSON and
//! plain text pass through, and an image becomes image content when the round's model has
//! vision, else a one-line description of its content type and size.
//!
//! `web_search` never holds a provider key. It calls the gateway's `POST /v1/search` with the
//! round's token; the gateway holds the Tavily or Brave key in its configuration and makes
//! the provider call. A gateway with no search key answers `search is not configured`, which
//! this tool returns to the model as an ordinary answer instead of an error.
#![allow(unreachable_pub)]
use std::net::IpAddr;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use rpi_agent::{AgentError, AgentTool, AgentToolResult, TextContentOrImage, ToolResultPartial};
use rpi_ai::types::{ImageContent, ImageContentType, Schema, Tool};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::round_token::Bearer;

/// A fetch or a search gives up after this long.
pub const WEB_TIMEOUT: Duration = Duration::from_secs(20);
/// `web_fetch` returns at most this many characters when the caller does not say.
pub const DEFAULT_MAX_CHARS: usize = 20_000;
/// A non-200 fetch answers with the status and at most this many characters of the body.
const ERROR_CHARS: usize = 300;
/// Redirects followed before the fetch gives up.
const MAX_REDIRECTS: usize = 5;
/// `web_search` asks for this many results when the caller does not say.
const DEFAULT_RESULTS: usize = 5;
/// The most results one search may ask for.
const MAX_RESULTS: usize = 20;

/// Where `web_search` reaches the gateway, which token it presents, and whether
/// `web_fetch` may return an image as image content.
#[derive(Clone, Debug)]
pub struct WebAccess {
    /// The gateway proxy base URL (`http://127.0.0.1:8793`), the same one model requests use.
    pub gateway: String,
    /// The round's or session's token, also the one its model requests present.
    pub token: Bearer,
    /// The round's model accepts images. A session passes the catalogue's `vision` flag; a
    /// task or review round, whose model entry is built text-only, passes false.
    pub vision: bool,
}

impl WebAccess {
    pub fn new(gateway: impl Into<String>, token: impl Into<Bearer>, vision: bool) -> WebAccess {
        WebAccess { gateway: gateway.into(), token: token.into(), vision }
    }
}

/// The two web tools. They are read-only: every permission, the reviewer included, gets them.
pub fn web_tools(access: WebAccess) -> Vec<Arc<dyn AgentTool>> {
    vec![Arc::new(WebFetch::new(access.vision)), Arc::new(WebSearch::new(access.gateway, access.token))]
}

fn tool(name: &str, description: &str, parameters: Value) -> Tool {
    Tool {
        name: name.into(),
        description: description.into(),
        parameters: Schema::new(parameters),
        constrained_sampling: None,
    }
}

fn result(content: Vec<TextContentOrImage>, details: Value) -> AgentToolResult {
    AgentToolResult { content, details, usage: None, added_tool_names: Vec::new(), terminate: false }
}

fn text_result(text: impl Into<String>, details: Value) -> AgentToolResult {
    result(vec![TextContentOrImage::text(text)], details)
}

/// A client that follows one fetch's rules. The ordinary client reads the process's proxy
/// environment (reqwest's default); the local one bypasses it, as the sandbox environment's
/// `NO_PROXY` does for loopback.
fn http_client(no_proxy: bool) -> reqwest::Client {
    let builder = reqwest::Client::builder()
        .timeout(WEB_TIMEOUT)
        .redirect(reqwest::redirect::Policy::limited(MAX_REDIRECTS));
    let builder = if no_proxy { builder.no_proxy() } else { builder };
    builder.build().unwrap_or_else(|_| reqwest::Client::new())
}

fn is_loopback(url: &reqwest::Url) -> bool {
    match url.host_str() {
        Some("localhost") => true,
        Some(host) => host.trim_matches(['[', ']']).parse::<IpAddr>().map(|ip| ip.is_loopback()).unwrap_or(false),
        None => false,
    }
}

fn fetch_error(url: &str, e: reqwest::Error) -> AgentError {
    if e.is_timeout() {
        return AgentError::tool(format!("web_fetch: {url} timed out after {} s", WEB_TIMEOUT.as_secs()));
    }
    if e.is_redirect() {
        return AgentError::tool(format!("web_fetch: {url} redirects more than {MAX_REDIRECTS} times"));
    }
    AgentError::tool(format!("web_fetch: {url} failed: {e}"))
}

/// The first `max` characters of `s` (a character, not a byte: a page is not ASCII).
fn clip(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// Truncate a result to `max_chars` and say how much was not shown.
fn truncate_result(text: String, max_chars: usize) -> (String, usize) {
    let total = text.chars().count();
    if total <= max_chars {
        return (text, total);
    }
    (format!("{}\n\n[web_fetch: truncated to {max_chars} of {total} characters]", clip(&text, max_chars)), total)
}

fn mime_of(headers: &reqwest::header::HeaderMap) -> String {
    headers
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(';').next().unwrap_or(v).trim().to_ascii_lowercase())
        .unwrap_or_default()
}

fn is_html(mime: &str) -> bool {
    matches!(mime, "text/html" | "application/xhtml+xml")
}

fn is_image(mime: &str) -> bool {
    matches!(mime, "image/png" | "image/jpeg" | "image/gif" | "image/webp")
}

fn is_text(mime: &str) -> bool {
    mime.starts_with("text/") || mime == "application/json" || mime == "application/javascript" || mime.ends_with("+json")
}

/// Whether the bytes look like HTML when the server declared no usable type.
fn looks_like_html(bytes: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).trim_start().to_ascii_lowercase();
    head.starts_with("<!doctype html") || head.starts_with("<html")
}

fn describe(mime: &str, bytes: usize) -> String {
    let kind = if mime.is_empty() { "unknown content type" } else { mime };
    format!("{kind} ({bytes} bytes)")
}

#[derive(Deserialize)]
struct FetchArgs {
    url: String,
    #[serde(default)]
    max_chars: Option<usize>,
}

struct WebFetch {
    schema: Tool,
    vision: bool,
    http: OnceLock<reqwest::Client>,
    local: OnceLock<reqwest::Client>,
}

impl WebFetch {
    fn new(vision: bool) -> WebFetch {
        WebFetch {
            schema: tool(
                "web_fetch",
                "Fetch one URL and return what it holds as readable text. HTML is reduced to plain text; JSON and plain text are returned as they are; an image is returned as image content when this model accepts images, else as one line naming its content type and size. Follows up to 5 redirects, times out after 20 s, and answers a non-200 with the status and the first 300 characters. Use this to read a page on the web; curl is for local services.",
                json!({
                    "type": "object",
                    "properties": {
                        "url": {"type": "string", "description": "The http or https URL to fetch."},
                        "max_chars": {"type": ["integer", "null"], "minimum": 1, "description": "Return at most this many characters (default 20000; the answer names the total when it truncates)."}
                    },
                    "required": ["url"],
                    "additionalProperties": false
                }),
            ),
            vision,
            http: OnceLock::new(),
            local: OnceLock::new(),
        }
    }
}

#[async_trait]
impl AgentTool for WebFetch {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "web_fetch"
    }
    async fn execute(
        &self,
        _id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let args: FetchArgs = serde_json::from_value(params)
            .map_err(|e| AgentError::tool(format!("web_fetch arguments do not match the schema: {e}")))?;
        let url = reqwest::Url::parse(args.url.trim())
            .map_err(|e| AgentError::tool(format!("web_fetch: {:?} is not a URL: {e}", args.url)))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(AgentError::tool(format!("web_fetch: only http and https URLs are fetched (got {:?})", url.scheme())));
        }
        let max_chars = args.max_chars.unwrap_or(DEFAULT_MAX_CHARS).max(1);
        let client = if is_loopback(&url) { self.local.get_or_init(|| http_client(true)) } else { self.http.get_or_init(|| http_client(false)) };
        let response = client.get(url.clone()).send().await.map_err(|e| fetch_error(url.as_str(), e))?;
        let status = response.status();
        let final_url = response.url().to_string();
        let mime = mime_of(response.headers());
        let bytes = response.bytes().await.map_err(|e| fetch_error(url.as_str(), e))?;

        if status.as_u16() != 200 {
            let body = String::from_utf8_lossy(&bytes);
            let reason = status.canonical_reason().unwrap_or("");
            let text = format!("HTTP {} {reason}\n{}", status.as_u16(), clip(&body, ERROR_CHARS)).trim_end().to_owned();
            let details = json!({
                "url": final_url, "status": status.as_u16(), "content_type": mime, "bytes": bytes.len(),
                "truncated": false
            });
            return Ok(text_result(text, details));
        }

        if is_image(&mime) {
            let details = json!({"url": final_url, "status": 200, "content_type": mime, "bytes": bytes.len(), "image": true});
            if self.vision {
                let image = ImageContent {
                    kind: ImageContentType,
                    data: Arc::from(base64::engine::general_purpose::STANDARD.encode(&bytes)),
                    mime_type: mime,
                };
                return Ok(result(vec![TextContentOrImage::Image(image)], details));
            }
            return Ok(text_result(describe(&mime, bytes.len()), details));
        }

        let body = String::from_utf8_lossy(&bytes);
        if is_html(&mime) || (mime.is_empty() && looks_like_html(&bytes)) {
            let text = nanohtml2text::html2text(&body).trim().to_owned();
            let (text, total) = truncate_result(text, max_chars);
            let details = json!({
                "url": final_url, "status": 200, "content_type": if mime.is_empty() { "text/html" } else { mime.as_str() },
                "bytes": bytes.len(), "characters": total, "truncated": total > max_chars
            });
            return Ok(text_result(text, details));
        }
        if is_text(&mime) || mime.is_empty() {
            let (text, total) = truncate_result(body.into_owned(), max_chars);
            let details = json!({
                "url": final_url, "status": 200, "content_type": mime, "bytes": bytes.len(),
                "characters": total, "truncated": total > max_chars
            });
            return Ok(text_result(text, details));
        }
        // Anything else (a PDF, a video) is not readable text: say what it is, not its bytes.
        let details = json!({"url": final_url, "status": 200, "content_type": mime, "bytes": bytes.len()});
        Ok(text_result(describe(&mime, bytes.len()), details))
    }
}

#[derive(Deserialize)]
struct SearchArgs {
    query: String,
    #[serde(default)]
    max_results: Option<usize>,
}

struct WebSearch {
    schema: Tool,
    gateway: String,
    token: Bearer,
    http: OnceLock<reqwest::Client>,
}

impl WebSearch {
    fn new(gateway: String, token: Bearer) -> WebSearch {
        WebSearch {
            schema: tool(
                "web_search",
                "Search the web and return result titles, URLs and snippets. The gateway holds the search provider's key, so no key is needed here. Use it to find pages, then web_fetch one to read it; do not use curl to look something up on the web.",
                json!({
                    "type": "object",
                    "properties": {
                        "query": {"type": "string", "description": "The search query."},
                        "max_results": {"type": ["integer", "null"], "minimum": 1, "maximum": 20, "description": "How many results to ask for (default 5)."}
                    },
                    "required": ["query"],
                    "additionalProperties": false
                }),
            ),
            gateway: gateway.trim_end_matches('/').to_owned(),
            token,
            http: OnceLock::new(),
        }
    }
}

#[async_trait]
impl AgentTool for WebSearch {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "web_search"
    }
    async fn execute(
        &self,
        _id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let args: SearchArgs = serde_json::from_value(params)
            .map_err(|e| AgentError::tool(format!("web_search arguments do not match the schema: {e}")))?;
        let query = args.query.trim().to_owned();
        if query.is_empty() {
            return Err(AgentError::tool("web_search: the query must not be empty"));
        }
        if self.gateway.is_empty() {
            return Ok(text_result("search is not configured", json!({"configured": false})));
        }
        let max_results = args.max_results.unwrap_or(DEFAULT_RESULTS).clamp(1, MAX_RESULTS);
        let url = format!("{}/v1/search", self.gateway);
        let http = self.http.get_or_init(|| http_client(true));
        let token = self.token.presented().await;
        let response = http
            .post(&url)
            .bearer_auth(&token)
            .json(&json!({"query": query, "max_results": max_results}))
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    AgentError::tool(format!("web_search: the gateway at {url} timed out after {} s", WEB_TIMEOUT.as_secs()))
                } else {
                    AgentError::tool(format!("web_search: the gateway at {url} is not reachable: {e}"))
                }
            })?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if status == reqwest::StatusCode::SERVICE_UNAVAILABLE && body.contains("not configured") {
            return Ok(text_result("search is not configured", json!({"configured": false, "status": status.as_u16()})));
        }
        if !status.is_success() {
            return Err(AgentError::tool(format!("web_search: the gateway answered {status}: {}", clip(&body, ERROR_CHARS))));
        }
        let value: Value = serde_json::from_str(&body)
            .map_err(|e| AgentError::tool(format!("web_search: the gateway answer is not JSON: {e}")))?;
        let results: Vec<Value> = value.get("results").and_then(Value::as_array).cloned().unwrap_or_default();
        let mut text = String::new();
        for (i, hit) in results.iter().enumerate() {
            let field = |k: &str| hit.get(k).and_then(Value::as_str).unwrap_or("").trim();
            if i > 0 {
                text.push_str("\n\n");
            }
            text.push_str(&format!("{}. {}\n   {}\n   {}", i + 1, field("title"), field("url"), field("snippet")));
        }
        if results.is_empty() {
            text = format!("No results for {query:?}.");
        }
        let details = json!({
            "provider": value.get("provider").and_then(Value::as_str),
            "query": query,
            "results": results,
        });
        Ok(text_result(text, details))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_result_names_the_total_size_it_left_out() {
        let (text, total) = truncate_result("abcdefghij".into(), 4);
        assert_eq!(total, 10);
        assert!(text.starts_with("abcd\n\n[web_fetch: truncated to 4 of 10 characters]"), "{text}");
        let (text, total) = truncate_result("short".into(), 10);
        assert_eq!((text.as_str(), total), ("short", 5), "a result that fits is unchanged");
    }

    #[test]
    fn html_is_reduced_to_text_and_scripts_are_dropped() {
        let html = "<html><head><title>hidden</title><style>x{}</style></head><body><h1>Title</h1><p>Hello &amp; welcome.</p><script>bad()</script><a href=\"https://example.test\">here</a></body></html>";
        let text = nanohtml2text::html2text(html);
        assert!(text.contains("Title") && text.contains("Hello & welcome."), "{text}");
        assert!(text.contains("here (https://example.test)"), "{text}");
        assert!(!text.contains("bad()") && !text.contains("hidden") && !text.contains("x{}"), "{text}");
    }

    #[test]
    fn the_web_tools_are_the_two_read_only_tools_every_permission_gets() {
        let tools = web_tools(WebAccess::new("http://127.0.0.1:8793", "t", false));
        let labels: Vec<&str> = tools.iter().map(|t| t.label()).collect();
        assert_eq!(labels, vec!["web_fetch", "web_search"]);
        assert_eq!(tools[0].schema().parameters.as_value()["required"], json!(["url"]));
        assert_eq!(tools[1].schema().parameters.as_value()["required"], json!(["query"]));
    }
}
