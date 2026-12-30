//! The command line as a client of the control plane's `/v1` API (loopback only, no proxy).
#![allow(unreachable_pub)]
use std::time::Duration;

use anyhow::{Context as _, bail};
use serde_json::{Value, json};

pub struct Api {
    pub base: String,
    http: reqwest::Client,
    http_patient: reqwest::Client,
}

impl Api {
    /// The control plane at the port `up` recorded (else `SANDBAR_API_PORT`, else 8790).
    pub fn new(port: u16) -> anyhow::Result<Api> {
        let agent = format!("sandbar-cli/{}", crate::version());
        let mk = |t: Option<Duration>| {
            reqwest::Client::builder()
                .no_proxy()
                .user_agent(agent.clone())
                .connect_timeout(Duration::from_secs(2))
                .timeout(t.unwrap_or(Duration::from_secs(40)))
                .build()
        };
        Ok(Api {
            base: format!("http://127.0.0.1:{port}"),
            http: mk(None).context("http client")?,
            http_patient: mk(Some(Duration::from_secs(60))).context("http client")?,
        })
    }

    pub async fn request(&self, method: reqwest::Method, path: &str, body: Option<&Value>, patient: bool) -> anyhow::Result<Value> {
        self.request_as(method, path, body, patient, None).await
    }

    /// A mutating call with `--as <actor>`: the claim travels in `X-Sandbar-Actor`. It is
    /// attribution, not authentication (261204-xLfa).
    pub async fn request_as(&self, method: reqwest::Method, path: &str, body: Option<&Value>, patient: bool, actor: Option<&str>) -> anyhow::Result<Value> {
        let mut r = if patient { self.http_patient.clone() } else { self.http.clone() }.request(method.clone(), format!("{}{path}", self.base));
        if let Some(a) = actor {
            r = r.header("x-sandbar-actor", a);
        }
        if let Some(b) = body {
            r = r.json(b);
        }
        let resp = r.send().await.with_context(|| format!("the control plane at {} does not answer (is `sandbar up` done?)", self.base))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if !status.is_success() {
            let code = v.get("error").and_then(Value::as_str).unwrap_or("error");
            let msg = v.get("message").and_then(Value::as_str).unwrap_or(text.as_str());
            bail!("{code}: {msg}");
        }
        Ok(v)
    }

    pub async fn get(&self, path: &str) -> anyhow::Result<Value> {
        self.request(reqwest::Method::GET, path, None, false).await
    }

    pub async fn post(&self, path: &str, body: Value) -> anyhow::Result<Value> {
        self.request(reqwest::Method::POST, path, Some(&body), false).await
    }

    pub async fn post_as(&self, path: &str, body: Value, actor: Option<&str>) -> anyhow::Result<Value> {
        self.request_as(reqwest::Method::POST, path, Some(&body), false, actor).await
    }

    /// A PATCH with `--as <actor>`: the owner change of `sandbar task assign` (261204-G4Os).
    pub async fn patch_as(&self, path: &str, body: Value, actor: Option<&str>) -> anyhow::Result<Value> {
        self.request_as(reqwest::Method::PATCH, path, Some(&body), false, actor).await
    }

    /// GET a text body (a diff). Errors come back as the usual `code: message`.
    pub async fn text(&self, path: &str) -> anyhow::Result<String> {
        let resp = self.http.get(format!("{}{path}", self.base)).send().await.with_context(|| format!("the control plane at {} does not answer (is `sandbar up` done?)", self.base))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            let code = v.get("error").and_then(Value::as_str).unwrap_or("error");
            let msg = v.get("message").and_then(Value::as_str).unwrap_or(text.as_str());
            bail!("{code}: {msg}");
        }
        Ok(text)
    }

    /// `GET /v1/status`; `None` when nothing answers (not an error).
    pub async fn status_or_none(&self) -> Option<Value> {
        self.get("/v1/status").await.ok()
    }

    pub async fn events(&self, since: u64) -> anyhow::Result<Value> {
        self.request(reqwest::Method::GET, &format!("/v1/events?since={since}"), None, true).await
    }
}

/// Readable key=value pairs from an event's `change` object.
pub fn change_pairs(change: &Value) -> String {
    match change.as_object() {
        Some(o) if !o.is_empty() => o.iter().map(|(k, v)| format!("{k}={}", compact(v))).collect::<Vec<_>>().join(" "),
        _ => String::new(),
    }
}

fn compact(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

pub fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

pub fn u(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(Value::as_u64).unwrap_or(0)
}

pub fn arr<'a>(v: &'a Value, key: &str) -> &'a Vec<Value> {
    static EMPTY: Vec<Value> = Vec::new();
    v.get(key).and_then(Value::as_array).unwrap_or(&EMPTY)
}

/// The array at the top level (a list endpoint) or under `key`.
pub fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    match v {
        Value::Array(a) if key.is_empty() => a,
        _ => arr(v, key),
    }
}

pub fn opt_obj<'a>(v: &'a Value, pointer: &str) -> Option<&'a Value> {
    v.pointer(pointer).filter(|x| x.is_object())
}

pub fn tags_of(v: &Value) -> String {
    arr(v, "tags").iter().filter_map(|t| t.as_str()).collect::<Vec<_>>().join(",")
}

/// Truncate a string to `n` chars for a table cell.
pub fn cut(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_owned()
    } else {
        let head: String = s.chars().take(n.saturating_sub(1)).collect();
        format!("{head}…")
    }
}

pub const TOKENS_UNKNOWN: &str = crate::gateway::USAGE_UNKNOWN;

pub fn tokens_cell(a: &Value) -> String {
    match a.get("tokens") {
        Some(t) if t.get("usage_source").and_then(Value::as_str) == Some("none") => TOKENS_UNKNOWN.to_owned(),
        Some(t) if t.is_object() => format!("{}/{}/{}", u(t, "input"), u(t, "output"), u(t, "cached")),
        _ => "-".to_owned(),
    }
}

pub fn json_arg(v: &Value) -> Value {
    json!(v)
}

impl Api {
    /// POST and read the answer as a server-sent event stream, calling `on_event` per
    /// `(event, data)` frame as it arrives (a session turn). A non-2xx answer is the usual
    /// `code: message` error.
    pub async fn sse(&self, path: &str, body: Value, mut on_event: impl FnMut(&str, &str)) -> anyhow::Result<()> {
        let mut r = self.http_patient.request(reqwest::Method::POST, format!("{}{path}", self.base)).json(&body);
        r = r.timeout(Duration::from_secs(16 * 60));
        let resp = r.send().await.with_context(|| format!("the control plane at {} does not answer (is `sandbar up` done?)", self.base))?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            let code = v.get("error").and_then(Value::as_str).unwrap_or("error");
            let msg = v.get("message").and_then(Value::as_str).unwrap_or(text.as_str());
            bail!("{code}: {msg}");
        }
        let mut stream = resp.bytes_stream();
        let mut buf: Vec<u8> = Vec::new();
        while let Some(chunk) = futures::StreamExt::next(&mut stream).await {
            buf.extend_from_slice(&chunk?);
            while let Some(pos) = find_frame_end(&buf) {
                let frame = String::from_utf8_lossy(&buf[..pos]).into_owned();
                buf.drain(..pos + 2);
                let mut event = "message";
                let mut data = String::new();
                for line in frame.lines() {
                    if let Some(e) = line.strip_prefix("event:") {
                        event = e.trim();
                    } else if let Some(d) = line.strip_prefix("data:") {
                        data.push_str(d.trim());
                    }
                }
                on_event(event, &data);
                if event == "done" {
                    return Ok(());
                }
            }
        }
        Ok(())
    }
}

/// The end of an SSE frame (a blank line), as the index of the byte after the frame.
fn find_frame_end(buf: &[u8]) -> Option<usize> {
    let mut i = 0;
    while i + 1 < buf.len() {
        if buf[i] == b'\n' && buf[i + 1] == b'\n' {
            return Some(i);
        }
        i += 1;
    }
    None
}
