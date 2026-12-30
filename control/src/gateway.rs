#![allow(unreachable_pub)]
use anyhow::{Context as _, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sandbar_agent::TokenStanding;

use crate::store::Store;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Issued {
    pub id: String,
    pub token: String,
    pub task_id: String,
    pub project: String,
    /// Unix seconds, as the gateway reports it.
    pub expires_at: i64,
}

/// One entry of `GET /admin/tokens`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Listed {
    pub id: String,
    pub task_id: String,
    pub project: String,
    #[serde(default)]
    pub state: Option<String>,
    pub expires_at: i64,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TokenSweep {
    pub revoked: Vec<String>,
    pub foreign: Vec<String>,
    pub refused: Vec<String>,
}

/// One model `GET /v1/models` serves. `vision` comes from the gateway's configured
/// `vision_models` list; an absent field is `false`. `context_window` is the model's
/// context window when the catalogue carries it; an absent field leaves the control
/// plane's own default in place. `max_output_tokens` is the output-token limit its
/// provider declares in the gateway's configuration; an absent (or null) field means the
/// provider declares none. `thinking_format` and `reasoning_efforts` are the wire shape
/// its provider declares for thinking (`deepseek`, `zai`, `openai`) and the provider's
/// thinking-level -> wire-value map (null when it declares none).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    #[serde(default)]
    pub vision: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_efforts: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exhausted_until: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exhausted_reset_at: Option<String>,
}

impl ModelInfo {
    /// The context window the catalogue names, or the control plane's default today.
    pub fn window_tokens(&self) -> u64 {
        self.context_window.unwrap_or(DEFAULT_CONTEXT_WINDOW)
    }
}

/// The model entry's defaults moved with the agent runtime's model entry
/// (`sandbar_agent::model`); they are re-exported here because the catalogue reader and its
/// tests are in this module.
pub use sandbar_agent::model::{DEFAULT_CONTEXT_WINDOW, DEFAULT_MAX_OUTPUT_TOKENS};
pub use sandbar_agent::usage::{GATEWAY_USAGE_MISSING, USAGE_SOURCE_GATEWAY, USAGE_SOURCE_NONE};
pub const USAGE_UNKNOWN: &str = "unknown";

/// The context window of `model_id`: the catalogue's value when it carries one, else the
/// control plane's default (a model the gateway does not list today).
pub fn model_window_tokens(catalog: &[ModelInfo], model_id: &str) -> u64 {
    catalog.iter().find(|m| m.id == model_id).map(ModelInfo::window_tokens).unwrap_or(DEFAULT_CONTEXT_WINDOW)
}

/// The output-token limit of `model_id`: the limit its provider declares in the gateway's
/// catalogue when it carries one, else the control plane's default (384000). This is the
/// request's `max_tokens`, not the model's context window: the window and the session view's
/// figures stay what they were.
pub fn model_max_output_tokens(catalog: &[ModelInfo], model_id: &str) -> u64 {
    catalog
        .iter()
        .find(|m| m.id == model_id)
        .and_then(|m| m.max_output_tokens)
        .unwrap_or(DEFAULT_MAX_OUTPUT_TOKENS)
}

/// Everything the model entry needs from the catalogue for `model_id`: the output-token
/// limit, the provider's thinking format and its thinking-level map. A model the catalogue
/// does not list keeps the defaults.
pub fn model_settings(catalog: &[ModelInfo], model_id: &str) -> sandbar_agent::services::ModelSettings {
    let entry = catalog.iter().find(|m| m.id == model_id);
    sandbar_agent::services::ModelSettings {
        max_output_tokens: entry.and_then(|m| m.max_output_tokens).unwrap_or(DEFAULT_MAX_OUTPUT_TOKENS),
        context_window: entry.and_then(|m| m.context_window).unwrap_or(DEFAULT_CONTEXT_WINDOW),
        thinking_format: entry.and_then(|m| m.thinking_format.clone()),
        reasoning_efforts: entry.and_then(|m| m.reasoning_efforts.clone()).unwrap_or_default(),
    }
}

/// The admin API's answer to "who are you": the state directory this gateway was started
/// with, its pid and its start time (Unix seconds), and the state of its configuration file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    pub state_dir: String,
    pub pid: u32,
    pub started_at: i64,
    /// `reloaded 12 s ago`, or `stale: <error>` while the file on disk does not load and the
    /// gateway keeps serving the configuration it read earlier. A gateway built before the
    /// file was reloadable does not report it, so the field is optional.
    #[serde(default)]
    pub config: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthReport {
    pub sources: Vec<SourceHealth>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceHealth {
    pub source: String,
    pub routes: Vec<RouteHealth>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteHealth {
    pub route: String,
    pub state: String,
    pub marked_until: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelHealth {
    pub state: &'static str,
    pub routes: Vec<RouteHealth>,
}

pub const ROUTE_HEALTHY: &str = "healthy";

pub const MODEL_HEALTHY: &str = "healthy";
pub const MODEL_DEGRADED: &str = "degraded";
pub const MODEL_MARKED: &str = "marked";

pub fn routes_of(model_id: &str, report: &HealthReport) -> Vec<RouteHealth> {
    if let Some((provider, _)) = model_id.split_once('/') {
        if let Some(source) = report.sources.iter().find(|s| s.source == provider) {
            return source.routes.iter().filter(|r| r.route == model_id).cloned().collect();
        }
    }
    report
        .sources
        .iter()
        .flat_map(|source| {
            let route = format!("{}/{}", source.source, model_id);
            source.routes.iter().filter(move |r| r.route == route).cloned()
        })
        .collect()
}

pub fn model_health(model_id: &str, report: &HealthReport) -> Option<ModelHealth> {
    let routes = routes_of(model_id, report);
    if routes.is_empty() {
        return None;
    }
    let healthy = routes.iter().filter(|r| r.state == ROUTE_HEALTHY).count();
    let state = if healthy == routes.len() {
        MODEL_HEALTHY
    } else if healthy == 0 {
        MODEL_MARKED
    } else {
        MODEL_DEGRADED
    };
    Some(ModelHealth { state, routes })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub status: u16,
    pub content_type: Option<reqwest::header::HeaderValue>,
    pub body: Vec<u8>,
}

#[derive(Debug)]
pub enum ReportUnanswered {
    Unreachable(anyhow::Error),
    ServerError { status: u16, body: String },
}

impl ReportUnanswered {
    pub fn cause(&self) -> String {
        match self {
            ReportUnanswered::Unreachable(e) => format!("{e:#}"),
            ReportUnanswered::ServerError { status, body } => format!("answered {status}: {body}"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Gateway {
    pub admin: String,
    /// The proxy's `/v1` base on the host (what serves `GET /v1/models`).
    pub proxy: String,
    /// The control plane's data directory, sent as the token owner on issue and revoke.
    owner: Option<String>,
    http: reqwest::Client,
}

impl Gateway {
    pub fn new(admin: &str) -> Gateway {
        // Without a separate proxy URL, assume both APIs share a base (tests and
        // single-listener callers); `serve` passes the real proxy URL to `with_proxy`.
        Gateway::with_proxy(admin, admin)
    }

    pub fn with_proxy(admin: &str, proxy: &str) -> Gateway {
        let http = reqwest::Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_secs(15))
            .build()
            .expect("reqwest client");
        Gateway {
            admin: admin.trim_end_matches('/').to_owned(),
            proxy: proxy.trim_end_matches('/').to_owned(),
            owner: None,
            http,
        }
    }

    /// Name this control plane's data directory in every token it issues or revokes, so a
    /// gateway also used by another control plane can refuse a cross-plane revoke.
    pub fn with_owner(mut self, owner: &Path) -> Gateway {
        self.owner = Some(owner.to_string_lossy().into_owned());
        self
    }

    async fn call(&self, req: reqwest::RequestBuilder) -> anyhow::Result<reqwest::Response> {
        req.send().await.with_context(|| format!("gateway admin API at {} is not reachable", self.admin))
    }

    /// The output-token limit to give `model_id`'s model entry: the limit its provider
    /// declares in `GET /v1/models` when the catalogue carries one, else the control
    /// plane's default (384000, what every model entry gets without a declared limit). A
    /// catalogue that cannot be read leaves the default: the limit is a safety clamp, never
    /// a reason to refuse a turn. `token` is the turn's own gateway token, so reading the
    /// catalogue costs one request and issues nothing.
    pub async fn max_output_tokens(&self, model_id: &str, token: &str) -> u64 {
        match self.catalog_with_token(token).await {
            Ok(catalog) => model_max_output_tokens(&catalog, model_id),
            Err(_) => DEFAULT_MAX_OUTPUT_TOKENS,
        }
    }

    /// The model entry's settings (output limit, thinking format, effort map) from
    /// `GET /v1/models`. A catalogue that cannot be read leaves the defaults: reading it
    /// shapes a request, never refuses a turn.
    pub async fn model_settings(&self, model_id: &str, token: &str) -> sandbar_agent::services::ModelSettings {
        match self.catalog_with_token(token).await {
            Ok(catalog) => model_settings(&catalog, model_id),
            Err(_) => sandbar_agent::services::ModelSettings::default(),
        }
    }

    /// The models the gateway serves, read with a token the caller already holds.
    pub async fn catalog_with_token(&self, token: &str) -> anyhow::Result<Vec<ModelInfo>> {
        let url = format!("{}/v1/models", self.proxy);
        let r = self
            .http
            .get(&url)
            .bearer_auth(token)
            .send()
            .await
            .with_context(|| format!("gateway proxy at {url} is not reachable"))?;
        let status = r.status();
        if !status.is_success() {
            bail!("gateway GET /v1/models answered {status}: {}", r.text().await.unwrap_or_default());
        }
        model_catalog(r).await
    }

    pub async fn healthy(&self) -> bool {
        // A token lookup for an impossible id answers 404 when the gateway is up.
        matches!(
            self.http.get(format!("{}/admin/tokens/__probe__/usage", self.admin)).send().await,
            Ok(r) if r.status().as_u16() != 0
        )
    }

    /// Ask the gateway which data directory it was started with. `serve` compares this with
    /// its own before it starts, so a control plane never points at a foreign gateway.
    pub async fn identity(&self) -> anyhow::Result<Identity> {
        let r = self.call(self.http.get(format!("{}/admin/identity", self.admin))).await?;
        let status = r.status();
        if !status.is_success() {
            bail!("gateway GET /admin/identity answered {status}: {}", r.text().await.unwrap_or_default());
        }
        Ok(r.json::<Identity>().await.context("gateway identity is not the expected JSON")?)
    }

    /// The models the gateway serves, in its configured order, with whether each accepts
    /// images. `GET /v1/models` requires a token today, so the catalogue read issues a
    /// short-lived one through the admin API and revokes it afterwards. A gateway that
    /// answers without a token works too.
    pub async fn catalog(&self) -> anyhow::Result<Vec<ModelInfo>> {
        let url = format!("{}/v1/models", self.proxy);
        if let Ok(r) = self.http.get(&url).send().await {
            if r.status().is_success() {
                return model_catalog(r).await;
            }
        }
        let issued = self.issue("models:catalog", "_catalog", 60).await.with_context(|| {
            format!("cannot ask the gateway for its models at {url} (admin API {})", self.admin)
        })?;
        let r = self.http.get(&url).bearer_auth(&issued.token).send().await;
        let result = match r {
            Ok(r) => {
                let status = r.status();
                if status.is_success() {
                    model_catalog(r).await
                } else {
                    bail!("gateway GET /v1/models answered {status}: {}", r.text().await.unwrap_or_default())
                }
            }
            Err(e) => Err(anyhow::Error::new(e).context(format!("gateway proxy at {url} is not reachable"))),
        };
        let _ = self.revoke(&issued.id).await;
        result
    }

    /// The model ids the gateway serves, in its configured order.
    pub async fn models(&self) -> anyhow::Result<Vec<String>> {
        Ok(self.catalog().await?.into_iter().map(|m| m.id).collect())
    }

    pub async fn issue(&self, task_id: &str, project: &str, ttl_s: u64) -> anyhow::Result<Issued> {
        self.issue_for(task_id, project, ttl_s, None).await
    }

    pub async fn issue_for(&self, task_id: &str, project: &str, ttl_s: u64, bot: Option<&str>) -> anyhow::Result<Issued> {
        let mut body = serde_json::json!({"task_id": task_id, "project": project, "ttl_s": ttl_s});
        if let Some(owner) = &self.owner {
            body["owner"] = serde_json::json!(owner);
        }
        if let Some(bot) = bot.map(str::trim).filter(|bot| !bot.is_empty()) {
            body["bot"] = serde_json::json!(bot);
        }
        let r = self.call(self.http.post(format!("{}/admin/tokens", self.admin)).json(&body)).await?;
        let status = r.status();
        if !status.is_success() {
            bail!("gateway POST /admin/tokens answered {status}: {}", r.text().await.unwrap_or_default());
        }
        Ok(r.json::<Issued>().await.context("gateway token answer is not the expected JSON")?)
    }

    /// Every live token the gateway knows: id, task_id, project, state, expires_at.
    /// Never the token itself.
    pub async fn list_tokens(&self) -> anyhow::Result<Vec<Listed>> {
        let r = self.call(self.http.get(format!("{}/admin/tokens", self.admin))).await?;
        let status = r.status();
        if !status.is_success() {
            bail!("gateway GET /admin/tokens answered {status}: {}", r.text().await.unwrap_or_default());
        }
        let v: Value = r.json().await.context("gateway token list is not the expected JSON")?;
        Ok(serde_json::from_value(v["tokens"].clone()).context("gateway token list has no `tokens` array")?)
    }

    pub async fn token_standing(&self, id: &str) -> anyhow::Result<TokenStanding> {
        let listed = self.list_tokens().await?;
        Ok(listed
            .iter()
            .find(|token| token.id == id)
            .map(|token| if token.state.as_deref() == Some("expired") { TokenStanding::Expired } else { TokenStanding::Live })
            .unwrap_or(TokenStanding::Revoked))
    }

    pub fn recorded_token_ids(tokens: &Value) -> Vec<String> {
        let mut ids: Vec<String> = tokens
            .get("token_ids")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .chain(tokens.get("token_id").and_then(Value::as_str))
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }

    /// Revoke every live gateway token that this control plane issued and no longer needs:
    /// a task token whose task is closed, a session token whose session ended, or a token
    /// whose id an agent/review row or a session row/message recorded for a closed task or
    /// an ended session. A token this control plane cannot prove is its own is left alone
    /// and logged: one gateway admin port can serve two control planes (the dev instance
    /// and a stray handcheck build pointed at the same gateway), and revoking "every token
    /// I do not know" killed the other plane's running agents with `401 token is unknown,
    /// revoked or expired` (task 261202-1Cj3). The cost: a token that outlives a lost
    /// control-plane database is now retired by its TTL, not by reconcile. Returns the ids
    /// revoked.
    pub async fn revoke_unknown_tokens(&self, store: &Store) -> anyhow::Result<TokenSweep> {
        let open: std::collections::BTreeSet<String> = store.open_tasks()?.into_iter().map(|t| t.id).collect();
        let recorded = store.recorded_gateway_token_ids()?;
        let mut sweep = TokenSweep::default();
        for t in self.list_tokens().await? {
            let session = match t.task_id.strip_prefix("session:") {
                Some(id) => store.session(id)?,
                None => None,
            };
            if open.contains(&t.task_id) || session.as_ref().is_some_and(|s| s.ended_at.is_none()) {
                continue;
            }
            let ours = recorded.iter().any(|r| r == &t.id) || session.is_some() || store.task(&t.task_id).ok().flatten().is_some();
            let named = format!("{} (task {})", t.id, t.task_id);
            if ours {
                match self.revoke(&t.id).await {
                    Ok(_) => sweep.revoked.push(named),
                    Err(e) => eprintln!("[reconcile] token {} of task {} could not be revoked: {e}", t.id, t.task_id),
                }
            } else if t.state.as_deref() == Some("expired") {
                match self.revoke_expired(&t.id).await {
                    Ok(true) => sweep.revoked.push(named),
                    Ok(false) => sweep.refused.push(named),
                    Err(e) => eprintln!("[reconcile] expired token {} of task {} could not be revoked: {e}", t.id, t.task_id),
                }
            } else {
                sweep.foreign.push(named);
            }
        }
        Ok(sweep)
    }

    pub async fn usage(&self, id: &str) -> anyhow::Result<Value> {
        let r = self.call(self.http.get(format!("{}/admin/tokens/{id}/usage", self.admin))).await?;
        let status = r.status();
        if !status.is_success() {
            bail!("gateway GET /admin/tokens/{id}/usage answered {status}: {}", r.text().await.unwrap_or_default());
        }
        Ok(r.json().await?)
    }

    pub async fn report(&self, report: &str, query: Option<&str>) -> Result<Report, ReportUnanswered> {
        let target = format!("/admin/reports/{report}{}", query.map(|q| format!("?{q}")).unwrap_or_default());
        let r = self.call(self.http.get(format!("{}{target}", self.admin))).await.map_err(ReportUnanswered::Unreachable)?;
        let status = r.status().as_u16();
        let content_type = r.headers().get(reqwest::header::CONTENT_TYPE).cloned();
        let body = r.bytes().await.with_context(|| format!("gateway GET {target} did not deliver its body")).map_err(ReportUnanswered::Unreachable)?;
        if (500..600).contains(&status) {
            return Err(ReportUnanswered::ServerError { status, body: String::from_utf8_lossy(&body).into_owned() });
        }
        Ok(Report { status, content_type, body: body.to_vec() })
    }

    pub async fn usage_rows(&self, task_id: &str) -> anyhow::Result<Vec<crate::usage::UsageRow>> {
        let target = format!("/admin/usage/rows?task={task_id}");
        let r = self.call(self.http.get(format!("{}{target}", self.admin))).await?;
        let status = r.status();
        let body = r.text().await.with_context(|| format!("gateway GET {target} did not deliver its body"))?;
        if status != reqwest::StatusCode::OK {
            bail!("gateway GET {target} answered {status}: {}", body.chars().take(200).collect::<String>());
        }
        serde_json::from_str(&body).with_context(|| format!("gateway GET {target} answered a body that is not a list of usage rows"))
    }

    /// Revoke; an unknown or already-revoked token is reported, not treated as a failure.
    /// The owner header lets the gateway refuse a revoke of another plane's token.
    pub async fn revoke(&self, id: &str) -> anyhow::Result<&'static str> {
        Ok(match self.revoke_status(id).await? {
            200 => "revoked",
            404 => "already revoked or unknown",
            s => bail!("gateway DELETE /admin/tokens/{id} answered {s}"),
        })
    }

    pub async fn revoke_expired(&self, id: &str) -> anyhow::Result<bool> {
        match self.revoke_status(id).await? {
            200 => Ok(true),
            403 | 404 => Ok(false),
            s => bail!("gateway DELETE /admin/tokens/{id} answered {s}"),
        }
    }

    async fn revoke_status(&self, id: &str) -> anyhow::Result<u16> {
        let mut req = self.http.delete(format!("{}/admin/tokens/{id}", self.admin));
        if let Some(owner) = &self.owner {
            req = req.header("owner", owner);
        }
        Ok(self.call(req).await?.status().as_u16())
    }
}

/// Refuse a gateway whose state directory is not under this control plane's data directory.
/// `foreign_ok` (SANDBAR_GATEWAY_FOREIGN=ok) deliberately allows a shared gateway.
pub fn ensure_own_gateway(identity: &Identity, data_dir: &Path, port: u16, foreign_ok: bool) -> anyhow::Result<()> {
    if foreign_ok {
        return Ok(());
    }
    let own = canonical(data_dir);
    let gateway = canonical(Path::new(&identity.state_dir));
    if gateway.starts_with(&own) {
        return Ok(());
    }
    bail!("the gateway on port {port} belongs to data directory {}; start this instance's own gateway with `sandbar up`", identity.state_dir)
}

/// Whether a deliberately shared gateway is allowed (SANDBAR_GATEWAY_FOREIGN=ok).
pub fn foreign_gateway_allowed() -> bool {
    std::env::var("SANDBAR_GATEWAY_FOREIGN").is_ok_and(|v| v.trim() == "ok")
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

async fn model_catalog(r: reqwest::Response) -> anyhow::Result<Vec<ModelInfo>> {
    let v: Value = r.json().await.context("gateway /v1/models answer is not the expected JSON")?;
    model_catalog_from_value(&v)
}

pub fn model_catalog_from_value(v: &Value) -> anyhow::Result<Vec<ModelInfo>> {
    let data = v.get("data").and_then(Value::as_array).context("gateway /v1/models answer has no `data` array")?;
    Ok(data
        .iter()
        .filter_map(|m| {
            let id = m.get("id").and_then(Value::as_str)?.to_owned();
            Some(ModelInfo {
                id,
                vision: m.get("vision").and_then(Value::as_bool).unwrap_or(false),
                context_window: m.get("context_window").and_then(Value::as_u64),
                max_output_tokens: m.get("max_output_tokens").and_then(Value::as_u64),
                thinking_format: m.get("thinking_format").and_then(Value::as_str).map(str::to_owned),
                reasoning_efforts: m.get("reasoning_efforts").and_then(Value::as_object).map(|o| {
                    o.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_owned()))).collect()
                }),
                exhausted_until: m.get("exhausted_until").and_then(Value::as_i64),
                exhausted_reset_at: m.get("exhausted_reset_at").and_then(Value::as_str).map(str::to_owned),
            })
        })
        .collect())
}

pub fn model_ids_from_value(v: &Value) -> anyhow::Result<Vec<String>> {
    Ok(model_catalog_from_value(v)?.into_iter().map(|m| m.id).collect())
}

/// Map the gateway's usage object to the model's `tokens` shape `{input, output, cached}`.
pub fn tokens_from_usage(u: &Value) -> Value {
    serde_json::json!({
        "input": u.get("prompt_tokens").and_then(Value::as_u64).unwrap_or(0),
        "output": u.get("completion_tokens").and_then(Value::as_u64).unwrap_or(0),
        "cached": u.get("cache_read_tokens").and_then(Value::as_u64).unwrap_or(0),
        "requests": u.get("requests").and_then(Value::as_u64).unwrap_or(0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;
    use axum::response::IntoResponse;

    #[test]
    fn the_gateway_model_list_keeps_the_configured_order_and_reads_vision() {
        let v = serde_json::json!({"object": "list", "data": [
            {"id": "deepseek-flash", "object": "model", "owned_by": "deepseek", "vision": true},
            {"id": "deepseek-v4-flash", "object": "model", "owned_by": "deepseek", "vision": true},
            {"id": "deepseek-v4-pro", "object": "model", "owned_by": "deepseek"},
            {"id": "deepseek-reasoner", "object": "model", "owned_by": "deepseek", "vision": false}
        ]});
        assert_eq!(model_ids_from_value(&v).unwrap(), vec!["deepseek-flash", "deepseek-v4-flash", "deepseek-v4-pro", "deepseek-reasoner"]);
        let catalog = model_catalog_from_value(&v).unwrap();
        assert_eq!(catalog[0], ModelInfo { id: "deepseek-flash".into(), vision: true, context_window: None, max_output_tokens: None, thinking_format: None, reasoning_efforts: None, exhausted_until: None, exhausted_reset_at: None });
        assert_eq!(catalog[2], ModelInfo { id: "deepseek-v4-pro".into(), vision: false, context_window: None, max_output_tokens: None, thinking_format: None, reasoning_efforts: None, exhausted_until: None, exhausted_reset_at: None }, "an absent vision field is false");
        assert_eq!(catalog[3], ModelInfo { id: "deepseek-reasoner".into(), vision: false, context_window: None, max_output_tokens: None, thinking_format: None, reasoning_efforts: None, exhausted_until: None, exhausted_reset_at: None });
        assert!(model_ids_from_value(&serde_json::json!({"data": "no"})).is_err());
    }

    #[test]
    fn a_catalogue_entry_may_carry_the_models_context_window() {
        let v = serde_json::json!({"data": [
            {"id": "stated", "context_window": 200000},
            {"id": "unstated"}
        ]});
        let catalog = model_catalog_from_value(&v).unwrap();
        assert_eq!(catalog[0].context_window, Some(200_000));
        assert_eq!(catalog[0].window_tokens(), 200_000, "the catalogue's value is used");
        assert_eq!(catalog[1].context_window, None);
        assert_eq!(catalog[1].window_tokens(), DEFAULT_CONTEXT_WINDOW, "without a value the control plane's default stands");
        assert_eq!(model_window_tokens(&catalog, "stated"), 200_000);
        assert_eq!(model_window_tokens(&catalog, "unstated"), DEFAULT_CONTEXT_WINDOW);
        assert_eq!(model_window_tokens(&catalog, "unknown"), DEFAULT_CONTEXT_WINDOW);
        assert_eq!(DEFAULT_CONTEXT_WINDOW, 1_000_000, "today's window");
    }

    #[test]
    fn a_catalogue_entry_carries_the_limit_its_provider_declares_and_null_when_it_declares_none() {
        let v = serde_json::json!({"object": "list", "data": [
            {"id": "glm-5.3-flash", "object": "model", "owned_by": "zai-coding-cn", "vision": false, "max_output_tokens": 131072},
            {"id": "glm-5.4", "object": "model", "owned_by": "zai-coding-cn", "vision": true, "max_output_tokens": 131072},
            {"id": "deepseek-v4-pro", "object": "model", "owned_by": "deepseek", "vision": false, "max_output_tokens": null}
        ]});
        let catalog = model_catalog_from_value(&v).unwrap();
        assert_eq!(catalog[0].max_output_tokens, Some(131_072), "the declared limit is read from the catalogue");
        assert_eq!(model_max_output_tokens(&catalog, "glm-5.3-flash"), 131_072);
        assert_eq!(model_max_output_tokens(&catalog, "glm-5.4"), 131_072);
        assert_eq!(catalog[2].max_output_tokens, None, "null means the provider declares no limit");
        assert_eq!(model_max_output_tokens(&catalog, "deepseek-v4-pro"), DEFAULT_MAX_OUTPUT_TOKENS, "without a limit the 384000 default stands");
        assert_eq!(model_max_output_tokens(&catalog, "not-in-the-catalogue"), DEFAULT_MAX_OUTPUT_TOKENS);
        assert_eq!(DEFAULT_MAX_OUTPUT_TOKENS, 384_000, "today's value");
        // The limit is not the context window: the view's figures do not move with it.
        assert_eq!(model_window_tokens(&catalog, "glm-5.3-flash"), DEFAULT_CONTEXT_WINDOW);
    }

    #[tokio::test]
    async fn the_output_limit_is_read_from_the_gateways_model_list_with_the_turns_own_token() {
        async fn models(headers: HeaderMap) -> Result<Json<Value>, axum::http::StatusCode> {
            let sent = headers.get(axum::http::header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or_default();
            if sent != "Bearer sbt-turn" {
                return Err(axum::http::StatusCode::UNAUTHORIZED);
            }
            Ok(Json(serde_json::json!({"object": "list", "data": [
                {"id": "glm-5.3-flash", "object": "model", "owned_by": "zai-coding-cn", "max_output_tokens": 131072},
                {"id": "deepseek-v4-pro", "object": "model", "owned_by": "deepseek", "max_output_tokens": null}
            ]})))
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let app = axum::Router::new().route("/v1/models", axum::routing::get(models));
            axum::serve(listener, app).await.unwrap();
        });
        let url = format!("http://{addr}");
        let gw = Gateway::with_proxy(&url, &url);
        assert_eq!(gw.max_output_tokens("glm-5.3-flash", "sbt-turn").await, 131_072, "the declared limit is read with the turn's token");
        assert_eq!(gw.max_output_tokens("deepseek-v4-pro", "sbt-turn").await, DEFAULT_MAX_OUTPUT_TOKENS, "a null limit is the default");
        assert_eq!(gw.max_output_tokens("not-served", "sbt-turn").await, DEFAULT_MAX_OUTPUT_TOKENS);
        // A catalogue that cannot be read leaves the default: the limit is a clamp, never a refused turn.
        let gone = Gateway::with_proxy("http://127.0.0.1:1", "http://127.0.0.1:1");
        assert_eq!(gone.max_output_tokens("glm-5.3-flash", "sbt-turn").await, DEFAULT_MAX_OUTPUT_TOKENS);
    }

    #[test]
    fn every_token_a_round_recorded_is_named_by_its_tokens_field() {
        assert_eq!(Gateway::recorded_token_ids(&serde_json::json!({"token_id": "tok-1", "token_ids": ["tok-1", "tok-2"]})), vec!["tok-1", "tok-2"]);
        assert_eq!(Gateway::recorded_token_ids(&serde_json::json!({"token_id": "tok-1", "input": 5, "output": 1})), vec!["tok-1"]);
        assert_eq!(Gateway::recorded_token_ids(&serde_json::json!({})), Vec::<String>::new());
        assert_eq!(Gateway::recorded_token_ids(&serde_json::json!({"token_id": "", "token_ids": ["", "tok-2"]})), vec!["tok-2"]);
    }

    #[tokio::test]
    async fn a_tokens_standing_is_what_the_gateways_list_says_of_it() {
        let live = StdArc::new(StdMutex::new(vec![("tok-live".to_owned(), "t".to_owned()), ("tok-expired".to_owned(), "t".to_owned())]));
        let expired = StdArc::new(StdMutex::new(vec!["tok-expired".to_owned()]));
        let foreign_owner = StdArc::new(StdMutex::new(Vec::new()));
        let revoked = StdArc::new(StdMutex::new(Vec::new()));
        let st = FakeGateway { live, revoked, expired, foreign_owner };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let app = axum::Router::new().route("/admin/tokens", axum::routing::get(gw_list)).with_state(st);
            axum::serve(listener, app).await.unwrap();
        });
        let gw = Gateway::new(&format!("http://{addr}"));
        assert_eq!(gw.token_standing("tok-live").await.unwrap(), TokenStanding::Live);
        assert_eq!(gw.token_standing("tok-expired").await.unwrap(), TokenStanding::Expired, "the gateway's own clock says a listed token is past its expiry");
        assert_eq!(gw.token_standing("tok-revoked").await.unwrap(), TokenStanding::Revoked, "a revoked token is not listed, and neither is one nobody issued");
    }

    #[test]
    fn usage_maps_to_tokens() {
        let t = tokens_from_usage(&serde_json::json!({"prompt_tokens": 13465, "completion_tokens": 590, "cache_read_tokens": 12160, "requests": 5}));
        assert_eq!(t["input"], 13465);
        assert_eq!(t["output"], 590);
        assert_eq!(t["cached"], 12160);
        assert_eq!(t["requests"], 5);
    }

    /// A gateway admin API that lists live tokens and records revocations.
    use crate::store::{now, SessionRow, TaskRow};
    use axum::extract::{Path, State};
    use axum::http::HeaderMap;
    use axum::Json;
    use std::sync::{Arc as StdArc, Mutex as StdMutex};

    #[derive(Clone)]
    struct FakeGateway {
        live: StdArc<StdMutex<Vec<(String, String)>>>,
        revoked: StdArc<StdMutex<Vec<String>>>,
        expired: StdArc<StdMutex<Vec<String>>>,
        foreign_owner: StdArc<StdMutex<Vec<String>>>,
    }

    async fn gw_list(State(st): State<FakeGateway>) -> Json<Value> {
        let tokens: Vec<Value> = st.live.lock().unwrap().iter().map(|(id, task)| {
            let state = if st.expired.lock().unwrap().contains(id) { "expired" } else { "live" };
            serde_json::json!({"id": id, "task_id": task, "project": "p", "expires_at": 0, "state": state})
        }).collect();
        Json(serde_json::json!({"tokens": tokens}))
    }

    async fn gw_revoke(State(st): State<FakeGateway>, Path(id): Path<String>) -> axum::response::Response {
        if st.foreign_owner.lock().unwrap().contains(&id) {
            return (StatusCode::FORBIDDEN, "another plane's token").into_response();
        }
        st.revoked.lock().unwrap().push(id);
        "revoked".into_response()
    }

    /// The regression behind task 261202-1Cj3: a second control plane shared this gateway's
    /// admin port and its reconcile revoked "every token I do not know", so this plane's
    /// running agent got a 401. Reconcile must revoke only tokens this database can prove
    /// it issued (its closed tasks, its recorded ids, its ended sessions) and leave a
    /// foreign plane's live tokens alone.
    #[tokio::test]
    async fn reconcile_leaves_tokens_of_another_control_plane_alone() {
        let dir = crate::test_dir("gateway-reconcile");
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::open(&dir).unwrap();
        let task = |id: &str| TaskRow {
            id: id.into(), project: "p".into(), created_by: "host".into(), owner: None, created_at: now().into(), tags: serde_json::json!([]),
            title: "t".into(), desc: "d".into(), spec_files: serde_json::json!([]), model_overrides: serde_json::json!({}), workflow: "quickdev".into(),
            workflow_id: None, worktrees: serde_json::json!([]), rounds: 0, close_state: None, modified_at: now().into(), interrupts: 0, bases: serde_json::json!({}),
        };
        store.insert_task(&task("261202-open")).unwrap();
        store.insert_task(&task("261202-closed")).unwrap();
        store.close_task("261202-closed", "done", 1).unwrap();
        // A token recorded on an agent row whose task row is gone (lost task): still ours.
        let act = store.start_activity("261202-lost", "agent", Some(1)).unwrap();
        store.set_activity_tokens(act, &serde_json::json!({"token_id": "tok-recorded", "token_ids": ["tok-recorded", "tok-renewed"]}), None).unwrap();
        let session = SessionRow {
            id: "261202-sess".into(), project: "p".into(), role: "agent".into(), title: "s".into(), model: "m".into(), thinking: "medium".into(), permission: "workspace-write".into(), created_at: now().into(),
            ended_at: None, agent_session: None, gateway_token_id: Some("tok-session-open".into()), kind: "chat".into(), path: None, bot_name: None, bot_goal: None, api_token_hash: None,
        history_window: None,
        history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None,
        };
        store.insert_session(&session).unwrap();

        let mut oldest = session.clone();
        oldest.id = "261202-veryold".into();
        oldest.gateway_token_id = None;
        oldest.title = "very old".into();
        oldest.created_at = "2000-01-01T00:00:00Z".into();
        oldest.ended_at = Some(now());
        store.insert_session(&oldest).unwrap();
        for i in 0..1000 {
            let mut s = session.clone();
            s.id = format!("261202-fill-{i}");
            s.title = format!("fill {i}");
            s.gateway_token_id = None;
            store.insert_session(&s).unwrap();
        }
        assert!(!store.sessions(None, usize::MAX).unwrap().iter().any(|s| s.id == "261202-veryold"), "the ended session must sit beyond the capped session list, or this test proves nothing about the lookup by id");
        let live = StdArc::new(StdMutex::new(vec![
            ("tok-open".to_owned(), "261202-open".to_owned()),
            ("tok-closed".to_owned(), "261202-closed".to_owned()),
            ("tok-recorded".to_owned(), "261202-lost".to_owned()),
            ("tok-renewed".to_owned(), "261202-lost".to_owned()),
            ("tok-session-open".to_owned(), "session:261202-sess".to_owned()),
            ("tok-session-veryold".to_owned(), "session:261202-veryold".to_owned()),
            // Another control plane's tokens: a task and a session this database never saw.
            ("tok-foreign-task".to_owned(), "261202-1Cj3".to_owned()),
            ("tok-foreign-session".to_owned(), "session:261202-other".to_owned()),
            ("tok-expired-ownerless".to_owned(), "models:catalog".to_owned()),
            ("tok-expired-foreign".to_owned(), "models:catalog".to_owned()),
        ]));
        let expired = StdArc::new(StdMutex::new(vec!["tok-expired-ownerless".to_owned(), "tok-expired-foreign".to_owned()]));
        let foreign_owner = StdArc::new(StdMutex::new(vec!["tok-expired-foreign".to_owned()]));
        let revoked = StdArc::new(StdMutex::new(Vec::new()));
        let st = FakeGateway { live: live.clone(), revoked: revoked.clone(), expired, foreign_owner };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let app = axum::Router::new()
                .route("/admin/tokens", axum::routing::get(gw_list))
                .route("/admin/tokens/{id}", axum::routing::delete(gw_revoke))
                .with_state(st);
            axum::serve(listener, app).await.unwrap();
        });
        let gw = Gateway::new(&format!("http://{addr}"));
        let out = gw.revoke_unknown_tokens(&store).await.unwrap();
        let mut got = revoked.lock().unwrap().clone();
        got.sort();
        assert_eq!(got, vec!["tok-closed", "tok-expired-ownerless", "tok-recorded", "tok-renewed", "tok-session-veryold"], "this plane's retired tokens (a round's renewed one too) and the expired ownerless one are revoked; got {out:?}");
        assert_eq!(out.revoked.len(), 5);
        let mut foreign: Vec<&str> = out.foreign.iter().map(|f| f.split(' ').next().unwrap()).collect();
        foreign.sort();
        assert_eq!(foreign, vec!["tok-foreign-session", "tok-foreign-task"], "a foreign plane's live tokens are left alone and named; got {out:?}");
        assert_eq!(out.refused, vec!["tok-expired-foreign (task models:catalog)".to_owned()], "the other plane's expired token is refused by the gateway, not an error");
    }


    fn gateway_identity(state_dir: &std::path::Path) -> Identity {
        Identity { state_dir: state_dir.to_string_lossy().into_owned(), pid: 42, started_at: 1_700_000_000, config: None }
    }

    #[test]
    fn a_mismatched_gateway_is_refused_by_name() {
        let d = crate::test_dir("gateway-identity-mismatch");
        let own = d.join("home");
        let foreign = d.join("other-home");
        std::fs::create_dir_all(own.join("gateway")).unwrap();
        std::fs::create_dir_all(foreign.join("gateway")).unwrap();
        let err = ensure_own_gateway(&gateway_identity(&foreign.join("gateway")), &own, 8794, false).unwrap_err().to_string();
        assert!(err.contains("the gateway on port 8794 belongs to data directory"), "{err}");
        assert!(err.contains(&foreign.join("gateway").to_string_lossy().to_string()), "the refusal names the foreign directory: {err}");
        assert!(err.contains("start this instance's own gateway with `sandbar up`"), "{err}");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_matching_gateway_is_accepted() {
        let d = crate::test_dir("gateway-identity-match");
        let own = d.join("home");
        std::fs::create_dir_all(own.join("gateway")).unwrap();
        assert!(ensure_own_gateway(&gateway_identity(&own.join("gateway")), &own, 8794, false).is_ok());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_foreign_override_allows_a_shared_gateway() {
        let d = crate::test_dir("gateway-identity-foreign-ok");
        let own = d.join("home");
        let foreign = d.join("other-home");
        std::fs::create_dir_all(own.join("gateway")).unwrap();
        std::fs::create_dir_all(foreign.join("gateway")).unwrap();
        assert!(ensure_own_gateway(&gateway_identity(&foreign.join("gateway")), &own, 8794, true).is_ok());
        let _ = std::fs::remove_dir_all(d);
    }

    #[derive(Clone, Default)]
    struct OwnerRecording {
        issued_owner: StdArc<StdMutex<Option<Value>>>,
        revoked_owner: StdArc<StdMutex<Option<String>>>,
    }

    async fn owner_issue(State(st): State<OwnerRecording>, Json(body): Json<Value>) -> Json<Value> {
        *st.issued_owner.lock().unwrap() = Some(body["owner"].clone());
        Json(serde_json::json!({
            "id": "tok-owner", "token": "plain", "task_id": "261202-ownr",
            "project": "sandbar", "expires_at": 4_000_000_000u64
        }))
    }

    async fn owner_revoke(State(st): State<OwnerRecording>, headers: HeaderMap, Path(_id): Path<String>) -> Json<Value> {
        *st.revoked_owner.lock().unwrap() = headers.get("owner").and_then(|v| v.to_str().ok()).map(str::to_owned);
        Json(serde_json::json!({"revoked": true}))
    }

    async fn owner_gateway() -> (String, OwnerRecording) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let st = OwnerRecording::default();
        let app = axum::Router::new()
            .route("/admin/tokens", axum::routing::post(owner_issue))
            .route("/admin/tokens/{id}", axum::routing::delete(owner_revoke))
            .with_state(st.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
        (format!("http://{addr}"), st)
    }

    #[tokio::test]
    async fn issue_and_revoke_carry_the_control_planes_owner() {
        let (url, st) = owner_gateway().await;
        let owner = std::path::Path::new("/data/sandbar-dev");
        let gw = Gateway::new(&url).with_owner(owner);
        let issued = gw.issue("261202-ownr", "sandbar", 60).await.unwrap();
        assert_eq!(*st.issued_owner.lock().unwrap(), Some(serde_json::json!("/data/sandbar-dev")));
        gw.revoke(&issued.id).await.unwrap();
        assert_eq!(st.revoked_owner.lock().unwrap().as_deref(), Some("/data/sandbar-dev"));
    }

    #[tokio::test]
    async fn the_gateway_identity_is_read_from_the_admin_api() {
        let d = crate::test_dir("gateway-identity-read");
        let state_dir = d.join("gateway");
        std::fs::create_dir_all(&state_dir).unwrap();
        async fn gw_identity(State(dir): State<String>) -> Json<Value> {
            Json(serde_json::json!({"state_dir": dir, "pid": 42, "started_at": 1_700_000_000i64, "config": "stale: cannot parse gateway.toml"}))
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let reported = state_dir.to_string_lossy().into_owned();
        tokio::spawn(async move {
            let app = axum::Router::new().route("/admin/identity", axum::routing::get(gw_identity)).with_state(reported);
            axum::serve(listener, app).await.unwrap();
        });
        let got = Gateway::new(&format!("http://{addr}")).identity().await.unwrap();
        assert_eq!(got.state_dir, state_dir.to_string_lossy());
        assert_eq!((got.pid, got.started_at), (42, 1_700_000_000));
        assert_eq!(got.config.as_deref(), Some("stale: cannot parse gateway.toml"));
        let _ = std::fs::remove_dir_all(d);
    }
}
