//! The model entry every in-process round and turn calls through the gateway with, the
//! fake-model hook the fault suite points it at, and the model entry's defaults.
//!
//! The gateway's catalogue is the authority for a model's output-token limit, the wire
//! format its provider uses for thinking and the provider's thinking-level map. A model
//! whose provider declares none keeps the control plane's defaults (an output limit, no
//! declared format and the caller's own level mapping), and the context window stays the
//! control plane's own so the session view's figures do not move with a provider's output
//! limit. `control::gateway` re-exports the defaults and `control::sessions` the hook.
#![allow(unreachable_pub)]
use std::collections::BTreeMap;
use std::sync::Arc;

use rpi_ai::model::{OpenaiCompletionsCompat, OpenaiThinkingFormat};
use rpi_ai::providers::openai_completions::OpenAiCompletionsProvider;
use rpi_ai::types::{Api, Context, InputModality, ThinkingLevel};
use rpi_ai::{AssistantMessageEventStream, Model, Provider, SimpleStreamOptions, StreamingProtocolCompat};

use crate::request::CallTrace;
use crate::round_token::Bearer;
use crate::services::ModelSettings;

/// The context window a model entry gets when the catalogue does not carry one.
pub const DEFAULT_CONTEXT_WINDOW: u64 = 1_000_000;

/// The output-token limit a model entry gets when its model declares none.
pub const DEFAULT_MAX_OUTPUT_TOKENS: u64 = 384_000;

/// The thinking level a round or turn uses when nothing pins another.
pub const DEFAULT_THINKING: &str = "medium";

/// Parse a thinking-level name the way the project file, the session row and the API spell
/// it. An unknown name is the default, so a hand-edited file never refuses a turn.
pub fn thinking_level(name: &str) -> ThinkingLevel {
    match name.trim().to_ascii_lowercase().as_str() {
        "off" => ThinkingLevel::Off,
        "minimal" => ThinkingLevel::Minimal,
        "low" => ThinkingLevel::Low,
        "high" => ThinkingLevel::High,
        "xhigh" => ThinkingLevel::Xhigh,
        "max" => ThinkingLevel::Max,
        _ => ThinkingLevel::Medium,
    }
}

/// The canonical name of a thinking level, as the session view and the API say it.
pub fn thinking_name(level: &ThinkingLevel) -> &str {
    level.as_str()
}

/// Whether a name is one of the thinking levels the API accepts.
pub fn is_thinking_level(name: &str) -> bool {
    matches!(name.trim().to_ascii_lowercase().as_str(), "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max")
}

fn level_key(name: &str) -> Option<ThinkingLevel> {
    match name.trim().to_ascii_lowercase().as_str() {
        "off" => Some(ThinkingLevel::Off),
        "minimal" => Some(ThinkingLevel::Minimal),
        "low" => Some(ThinkingLevel::Low),
        "medium" => Some(ThinkingLevel::Medium),
        "high" => Some(ThinkingLevel::High),
        "xhigh" => Some(ThinkingLevel::Xhigh),
        "max" => Some(ThinkingLevel::Max),
        _ => None,
    }
}

/// The test hook for in-process model steps. A suite that starts `sandbar up` with
/// `SANDBAR_FAKE_MODEL_URL` set points every agent, reviewer and session at an
/// OpenAI-compatible fake server instead of the gateway. A production serve started without
/// the variable never sees it: every reader returns `None` and the gateway stays in use.
pub fn fake_model_url() -> Option<String> {
    std::env::var("SANDBAR_FAKE_MODEL_URL")
        .ok()
        .map(|v| v.trim().trim_end_matches('/').to_owned())
        .filter(|v| !v.is_empty())
}

/// The model name a row records for a step: `fake` when the test hook answered it, so a
/// reviewer can tell a canned round from a real model call without reading the transcript.
pub const FAKE_MODEL: &str = "fake";

pub fn recorded_model(model_id: &str, fake: bool) -> String {
    if fake { FAKE_MODEL.to_owned() } else { model_id.to_owned() }
}

/// The thinking request format the gateway's catalogue names. rpi has the `openai` and
/// `deepseek` shapes; `zai` is the deepseek shape plus `clear_thinking: false`, which
/// [`GatewayProvider`] adds per request because rpi has no zai variant.
fn thinking_format(name: Option<&str>) -> OpenaiThinkingFormat {
    match name.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("openai") | None => OpenaiThinkingFormat::Openai,
        Some("deepseek") | Some("zai") => OpenaiThinkingFormat::Deepseek,
        _ => OpenaiThinkingFormat::Openai,
    }
}

fn thinking_map(efforts: &BTreeMap<String, String>) -> Option<rpi_ai::ThinkingLevelMap> {
    if efforts.is_empty() {
        return None;
    }
    let map: BTreeMap<ThinkingLevel, Option<String>> = efforts
        .iter()
        .filter_map(|(level, wire)| level_key(level).map(|l| (l, Some(wire.clone()))))
        .collect();
    (!map.is_empty()).then_some(map)
}

/// The model entry every in-process agent, reviewer and session turn calls through the
/// gateway with. `max_tokens` is the request's output allowance and the thinking format and
/// effort map are the provider's, both read from the gateway's catalogue. The context window
/// stays the control plane's own, so the session view's figures and the cost ceiling do not
/// move with a provider's output limit.
pub fn gateway_model(model_id: &str, proxy: &str, vision: bool, settings: &ModelSettings) -> Model {
    let base = format!("{}/v1", proxy.trim_end_matches('/'));
    let mut model = Model::new(model_id, model_id, Api::OpenaiCompletions, "sandbar-gateway", base);
    model.reasoning = true;
    model.input = if vision { vec![InputModality::Text, InputModality::Image] } else { vec![InputModality::Text] };
    model.context_window = DEFAULT_CONTEXT_WINDOW;
    model.max_tokens = settings.max_output_tokens;
    model.thinking_level_map = thinking_map(&settings.reasoning_efforts);
    // The same compat settings the probe identified for the gateway, with the provider's
    // thinking format from the catalogue instead of a hard-coded one.
    model.compat = Some(StreamingProtocolCompat::OpenaiCompletions(OpenaiCompletionsCompat {
        requires_reasoning_content: Some(true),
        thinking_format: Some(thinking_format(settings.thinking_format.as_deref())),
        max_tokens_field: Some(rpi_ai::model::MaxTokensField::MaxTokens),
        supports_developer_role: Some(false),
        ..Default::default()
    }));
    model
}

/// The provider that sends one model entry's requests. Z.ai's thinking format is the
/// deepseek shape with `clear_thinking: false`, which rpi's compat enum does not carry, so
/// the request gets it from `sampling_params` (applied last, level by level). Every other
/// format goes straight to rpi's OpenAI-completions provider.
pub fn gateway_provider(model: Model, settings: &ModelSettings, bearer: impl Into<Bearer>, http: reqwest::Client, trace: Option<Arc<CallTrace>>) -> Arc<dyn Provider> {
    let zai = settings.thinking_format.as_deref().is_some_and(|f| f.eq_ignore_ascii_case("zai"));
    let bearer = bearer.into();
    let inner = Arc::new(OpenAiCompletionsProvider::with_models_without_env_api_key(
        "sandbar-gateway",
        Some(bearer.current()),
        http,
        vec![model],
    ));
    Arc::new(GatewayProvider { inner, zai, trace, bearer })
}

/// The `thinking` value Z.ai expects: enabled with its previous reasoning kept, or disabled
/// when the level is off.
pub fn zai_thinking(level: ThinkingLevel) -> serde_json::Value {
    if level == ThinkingLevel::Off {
        serde_json::json!({ "type": "disabled" })
    } else {
        serde_json::json!({ "type": "enabled", "clear_thinking": false })
    }
}

struct GatewayProvider {
    inner: Arc<OpenAiCompletionsProvider>,
    zai: bool,
    trace: Option<Arc<CallTrace>>,
    bearer: Bearer,
}

impl GatewayProvider {
    fn effective(&self, model: &Model, opts: &SimpleStreamOptions) -> Model {
        if !self.zai {
            return model.clone();
        }
        let mut model = model.clone();
        let mut params = model.sampling_params.take().unwrap_or_default();
        params.insert("thinking".into(), zai_thinking(opts.reasoning_level()));
        model.sampling_params = Some(params);
        model
    }
}

#[async_trait::async_trait]
impl Provider for GatewayProvider {
    fn id(&self) -> &str {
        self.inner.id()
    }

    fn models(&self) -> &[Model] {
        self.inner.models()
    }

    async fn stream_simple(&self, model: &Model, ctx: &Context, opts: &SimpleStreamOptions) -> AssistantMessageEventStream {
        let model = self.effective(model, opts);
        let with_token = SimpleStreamOptions { api_key: Some(self.bearer.presented().await), ..opts.clone() };
        let opts = &with_token;
        let Some(trace) = &self.trace else {
            return self.inner.stream_simple(&model, ctx, opts).await;
        };
        let Some(pending) = trace.begin(&model, ctx, opts).await else {
            return self.inner.stream_simple(&model, ctx, opts).await;
        };
        let stream = self.inner.stream_simple(&model, ctx, opts).await;
        trace.follow(pending, stream)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zai_keeps_its_thinking_and_off_disables_it() {
        assert_eq!(zai_thinking(ThinkingLevel::Medium), serde_json::json!({"type": "enabled", "clear_thinking": false}));
        assert_eq!(zai_thinking(ThinkingLevel::Max), serde_json::json!({"type": "enabled", "clear_thinking": false}));
        assert_eq!(zai_thinking(ThinkingLevel::Off), serde_json::json!({"type": "disabled"}));
    }

    #[test]
    fn thinking_levels_parse_and_round_trip_their_canonical_names() {
        for name in ["off", "minimal", "low", "medium", "high", "xhigh", "max"] {
            assert!(is_thinking_level(name));
            assert_eq!(thinking_name(&thinking_level(name)), name);
        }
        assert_eq!(thinking_level("HIGH"), ThinkingLevel::High, "a hand-edited file may spell it in any case");
        assert_eq!(thinking_level("enormous"), ThinkingLevel::Medium, "an unknown name falls back to the default, never refuses a turn");
        assert!(!is_thinking_level("enormous"));
        let provider = ThinkingLevel::parse("enormous").expect("a provider may declare a level of its own");
        assert_eq!(thinking_name(&provider), "enormous", "a provider's own label keeps its spelling");
    }
}
