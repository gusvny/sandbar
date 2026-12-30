#![allow(unreachable_pub)]
use rpi_ai::model::{MaxTokensField, Model, OpenaiCompletionsCompat, OpenaiThinkingFormat, StreamingProtocolCompat};
use rpi_ai::providers::anthropic::build_params::thinking_budget_for_level;
use rpi_ai::types::{Content, Context, InputModality, Message, ThinkingLevel, UserContent};
use rpi_ai::SimpleStreamOptions;
use serde_json::{Value, json};

pub fn body(model: &Model, ctx: &Context, opts: &SimpleStreamOptions) -> Value {
    let mut messages = Vec::new();
    if let Some(system) = ctx.system_prompt.as_deref().filter(|s| !s.is_empty()) {
        let role = if model.reasoning && supports_developer_role(model) { "developer" } else { "system" };
        messages.push(json!({ "role": role, "content": system }));
    }
    let mut pending_tool_images = Vec::new();
    let mut last_was_tool_result = false;
    for message in &ctx.messages {
        if !matches!(message, Message::ToolResult(_)) {
            flush_tool_result_images(model, &mut messages, &mut pending_tool_images);
        }
        match message {
            Message::User(message) => {
                if last_was_tool_result && requires_assistant_after_tool_result(model) {
                    messages.push(json!({ "role": "assistant", "content": "I have processed the tool results." }));
                }
                messages.push(json!({ "role": "user", "content": user_content(&message.content) }));
                last_was_tool_result = false;
            }
            Message::Assistant(message) => {
                let assistant_content = if requires_thinking_as_text(model) {
                    let parts: Vec<Value> = message
                        .content
                        .iter()
                        .filter_map(|content| match content {
                            Content::Thinking(thinking) if !thinking.thinking.is_empty() => Some(json!({ "type": "text", "text": thinking.thinking })),
                            Content::Text(text) if !text.text.is_empty() => Some(json!({ "type": "text", "text": text.text })),
                            _ => None,
                        })
                        .collect();
                    if parts.is_empty() { Value::Null } else { Value::Array(parts) }
                } else {
                    let text = Content::text_only(&message.content, "\n");
                    if text.is_empty() { Value::Null } else { Value::String(text) }
                };
                let tool_calls: Vec<Value> = message
                    .content
                    .iter()
                    .filter_map(|content| match content {
                        Content::ToolCall(call) => Some(json!({
                            "id": call.id,
                            "type": "function",
                            "function": { "name": call.name, "arguments": call.arguments.to_string() },
                        })),
                        _ => None,
                    })
                    .collect();
                if assistant_content.is_null() && tool_calls.is_empty() {
                    last_was_tool_result = false;
                    continue;
                }
                let mut value = json!({ "role": "assistant", "content": assistant_content });
                if !tool_calls.is_empty() {
                    value["tool_calls"] = Value::Array(tool_calls);
                }
                if compat(model).and_then(|compat| compat.requires_reasoning_content) == Some(true) {
                    let reasoning: String = message.content.iter().filter_map(|content| match content { Content::Thinking(thinking) => Some(thinking.thinking.as_str()), _ => None }).collect();
                    value["reasoning_content"] = Value::String(reasoning);
                }
                messages.push(value);
                last_was_tool_result = false;
            }
            Message::ToolResult(message) => {
                let text = Content::text_only(&message.content, "\n");
                let has_images = message.content.iter().any(|content| matches!(content, Content::Image(_)));
                let content = if !text.is_empty() {
                    text
                } else if has_images {
                    "(see attached image)".to_owned()
                } else {
                    "(no tool output)".to_owned()
                };
                let mut value = json!({ "role": "tool", "tool_call_id": message.tool_call_id, "content": content });
                if requires_tool_result_name(model) && !message.tool_name.is_empty() {
                    value["name"] = Value::String(message.tool_name.clone());
                }
                messages.push(value);
                if model.input.contains(&InputModality::Image) {
                    pending_tool_images.extend(message.content.iter().filter_map(|content| match content {
                        Content::Image(image) => Some(json!({ "type": "image_url", "image_url": { "url": format!("data:{};base64,{}", image.mime_type, image.data) } })),
                        _ => None,
                    }));
                }
                last_was_tool_result = true;
            }
        }
    }
    flush_tool_result_images(model, &mut messages, &mut pending_tool_images);

    let mut body = serde_json::Map::new();
    body.insert("model".into(), Value::String(model.id.clone()));
    body.insert("messages".into(), Value::Array(messages));
    body.insert("stream".into(), Value::Bool(true));
    if supports_streaming_usage(model) {
        body.insert("stream_options".into(), json!({ "include_usage": true }));
    }
    let max_tokens = resolve_max_tokens(model, opts);
    if max_tokens > 0 {
        body.insert(max_tokens_field(model).into(), Value::from(max_tokens));
    }
    if let Some(temperature) = opts.temperature {
        body.insert("temperature".into(), Value::from(temperature));
    }
    if compat(model).and_then(|c| c.thinking_format) == Some(OpenaiThinkingFormat::Deepseek) {
        let level = request_reasoning_level(model, opts.reasoning_level());
        let enabled = model.reasoning && level != ThinkingLevel::Off;
        let can_disable = model.supported_thinking_levels.is_some() || !matches!(model.thinking_level_map.as_ref().and_then(|map| map.get(&ThinkingLevel::Off)), Some(None));
        if enabled || can_disable {
            body.insert("thinking".into(), json!({ "type": if enabled { "enabled" } else { "disabled" } }));
        }
    }
    if model.reasoning && supports_reasoning_effort(model) {
        if let Some(effort) = reasoning_effort(model, request_reasoning_level(model, opts.reasoning_level())) {
            body.insert("reasoning_effort".into(), Value::String(effort.to_owned()));
        }
    }
    if !ctx.tools.is_empty() {
        body.insert(
            "tools".into(),
            Value::Array(ctx.tools.iter().map(|tool| json!({ "type": "function", "function": { "name": tool.name, "description": tool.description, "parameters": rpi_ai::schema::wire_parameters(tool.parameters.as_value()) } })).collect()),
        );
    }
    if supports_store(model) {
        body.insert("store".into(), Value::Bool(false));
    }
    if let Some(params) = &model.sampling_params {
        for (name, value) in params {
            body.insert(name.clone(), value.clone());
        }
    }
    Value::Object(body)
}

pub fn bytes(body: &Value) -> Vec<u8> {
    serde_json::to_vec(body).expect("a JSON value always serializes")
}

fn flush_tool_result_images(model: &Model, messages: &mut Vec<Value>, pending_images: &mut Vec<Value>) {
    if pending_images.is_empty() {
        return;
    }
    if requires_assistant_after_tool_result(model) {
        messages.push(json!({ "role": "assistant", "content": "I have processed the tool results." }));
    }
    let mut content = vec![json!({ "type": "text", "text": "Attached image(s) from tool result:" })];
    content.append(pending_images);
    messages.push(json!({ "role": "user", "content": content }));
}

fn user_content(content: &UserContent) -> Value {
    match content {
        UserContent::Text(text) => Value::String(text.clone()),
        UserContent::Blocks(blocks) => Value::Array(
            blocks
                .iter()
                .filter_map(|block| match block {
                    Content::Text(text) => Some(json!({ "type": "text", "text": text.text })),
                    Content::Image(image) => Some(json!({ "type": "image_url", "image_url": { "url": format!("data:{};base64,{}", image.mime_type, image.data) } })),
                    _ => None,
                })
                .collect(),
        ),
    }
}

fn compat(model: &Model) -> Option<&OpenaiCompletionsCompat> {
    model.compat.as_ref().and_then(|compat| match compat {
        StreamingProtocolCompat::OpenaiCompletions(compat) => Some(compat),
        _ => None,
    })
}

fn supports_streaming_usage(model: &Model) -> bool {
    compat(model).and_then(|compat| compat.supports_usage_in_streaming).unwrap_or(true)
}

fn supports_reasoning_effort(model: &Model) -> bool {
    compat(model).and_then(|compat| compat.supports_reasoning_effort).unwrap_or(model.reasoning)
}

fn supports_store(model: &Model) -> bool {
    compat(model).and_then(|compat| compat.supports_store).unwrap_or(false)
}

fn supports_developer_role(model: &Model) -> bool {
    compat(model).and_then(|compat| compat.supports_developer_role).unwrap_or(false)
}

fn requires_tool_result_name(model: &Model) -> bool {
    compat(model).and_then(|compat| compat.requires_tool_result_name).unwrap_or(false)
}

fn requires_assistant_after_tool_result(model: &Model) -> bool {
    compat(model).and_then(|compat| compat.requires_assistant_after_tool_result).unwrap_or(false)
}

fn requires_thinking_as_text(model: &Model) -> bool {
    compat(model).and_then(|compat| compat.requires_thinking_as_text).unwrap_or(false)
}

fn reasoning_counts_toward_max_tokens(model: &Model) -> bool {
    model.reasoning && compat(model).and_then(|compat| compat.reasoning_counts_toward_max_tokens).unwrap_or(false)
}

pub fn resolve_max_tokens(model: &Model, opts: &SimpleStreamOptions) -> u64 {
    let level = request_reasoning_level(model, opts.reasoning_level());
    let Some(pinned) = opts.max_tokens else {
        let base = model.max_tokens;
        return if reasoning_counts_toward_max_tokens(model) { base.saturating_add(thinking_budget_for_level(model, level, opts.thinking_budgets.as_ref())) } else { base };
    };
    pinned
}

fn max_tokens_field(model: &Model) -> &'static str {
    match compat(model).and_then(|compat| compat.max_tokens_field) {
        Some(MaxTokensField::MaxCompletionTokens) => "max_completion_tokens",
        Some(MaxTokensField::MaxTokens) => "max_tokens",
        None if model.reasoning => "max_completion_tokens",
        None => "max_tokens",
    }
}

fn request_reasoning_level(model: &Model, requested: ThinkingLevel) -> ThinkingLevel {
    if model.supported_thinking_levels.is_some() || matches!(requested, ThinkingLevel::Provider(_)) { model.clamp_thinking_level(requested) } else { requested }
}

fn reasoning_effort(model: &Model, level: ThinkingLevel) -> Option<&str> {
    if let Some(declared) = &model.supported_thinking_levels {
        return declared.iter().find(|&&offered| offered == level).map(ThinkingLevel::as_str);
    }
    if let Some(mapped) = model.thinking_level_map.as_ref().and_then(|map| map.get(&level)) {
        return mapped.as_deref();
    }
    match level {
        ThinkingLevel::Off | ThinkingLevel::Provider(_) => None,
        ThinkingLevel::Minimal => Some("minimal"),
        ThinkingLevel::Low => Some("low"),
        ThinkingLevel::Medium => Some("medium"),
        ThinkingLevel::High | ThinkingLevel::Xhigh | ThinkingLevel::Max => Some("high"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rpi_ai::types::{Api, AssistantMessage, StopReason, Tool, UserMessage};
    use crate::model::{DEFAULT_MAX_OUTPUT_TOKENS, gateway_model};
    use crate::services::ModelSettings;

    fn gateway() -> Model {
        gateway_model("deepseek-v4-flash", "http://127.0.0.1:8793", false, &ModelSettings::default())
    }

    fn context(system: Option<&str>, messages: Vec<Message>, tools: Vec<Tool>) -> Context {
        Context { system_prompt: system.map(str::to_owned), messages, tools }
    }

    #[test]
    fn the_body_carries_the_settings_frame_in_the_order_the_provider_writes_it() {
        let model = gateway();
        let tool = Tool { name: "read".into(), description: "Read a file.".into(), parameters: rpi_ai::types::Schema::new(json!({"type": "object", "properties": {}})), constrained_sampling: None };
        let user = Message::User(UserMessage::new("hello", 5));
        let opts = SimpleStreamOptions { reasoning: Some(ThinkingLevel::Medium), ..Default::default() };
        let body = body(&model, &context(Some("system prompt"), vec![user.clone()], vec![tool.clone()]), &opts);
        assert_eq!(body, json!({
            "model": "deepseek-v4-flash",
            "messages": [{"role": "system", "content": "system prompt"}, {"role": "user", "content": "hello"}],
            "stream": true,
            "stream_options": {"include_usage": true},
            "max_tokens": DEFAULT_MAX_OUTPUT_TOKENS,
            "reasoning_effort": "medium",
            "tools": [{"type": "function", "function": {"name": "read", "description": "Read a file.", "parameters": {"type": "object", "properties": {}}}}],
        }));
        let keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["model", "messages", "stream", "stream_options", "max_tokens", "reasoning_effort", "tools"], "the wire order is the provider's insertion order");
        assert_eq!(bytes(&body).as_slice(), &br#"{"model":"deepseek-v4-flash","messages":[{"role":"system","content":"system prompt"},{"role":"user","content":"hello"}],"stream":true,"stream_options":{"include_usage":true},"max_tokens":384000,"reasoning_effort":"medium","tools":[{"type":"function","function":{"name":"read","description":"Read a file.","parameters":{"type":"object","properties":{}}}}]}"#[..]);

        let deepseek = gateway_model("deepseek-v4-flash", "http://127.0.0.1:8793", false, &ModelSettings { thinking_format: Some("deepseek".into()), ..Default::default() });
        let deepseek_body = super::body(&deepseek, &context(None, vec![user], vec![tool]), &opts);
        assert_eq!(deepseek_body, json!({
            "model": "deepseek-v4-flash",
            "messages": [{"role": "user", "content": "hello"}],
            "stream": true,
            "stream_options": {"include_usage": true},
            "max_tokens": DEFAULT_MAX_OUTPUT_TOKENS,
            "thinking": {"type": "enabled"},
            "reasoning_effort": "medium",
            "tools": [{"type": "function", "function": {"name": "read", "description": "Read a file.", "parameters": {"type": "object", "properties": {}}}}],
        }), "the deepseek thinking format adds its thinking switch after the cap");
    }

    #[test]
    fn a_provider_level_keeps_its_label_and_a_tool_schema_reaches_the_model_in_its_wire_copy() {
        let enormous = ThinkingLevel::parse("enormous").expect("a provider may declare a level of its own");
        let mut model = gateway();
        assert_eq!(request_reasoning_level(&model, enormous), ThinkingLevel::Off, "a model without a declared list clamps a provider level to its lowest");
        assert_eq!(reasoning_effort(&model, ThinkingLevel::Off), None, "and thinking off sends no effort");
        model.supported_thinking_levels = Some(vec![enormous, ThinkingLevel::High]);
        assert_eq!(request_reasoning_level(&model, ThinkingLevel::Medium), enormous, "an undeclared level falls back to the list's first entry");
        assert_eq!(reasoning_effort(&model, enormous), Some("enormous"), "the provider's own label is the effort it is sent");

        let schema = json!({"oneOf": [{"properties": {"kind": {"const": "a"}}}, {"properties": {"kind": {"const": "b"}}}]});
        let tool = Tool { name: "pick".into(), description: "Pick one.".into(), parameters: rpi_ai::types::Schema::new(schema), constrained_sampling: None };
        let body = body(&model, &context(None, vec![Message::User(UserMessage::new("hello", 1))], vec![tool]), &SimpleStreamOptions { reasoning: Some(enormous), ..Default::default() });
        let sent = &body["tools"][0]["function"]["parameters"];
        assert!(sent.get("oneOf").is_none(), "the top-level combinator stays home: {sent}");
        assert_eq!(sent["properties"]["kind"], json!({"anyOf": [{"const": "a"}, {"const": "b"}]}), "the branches' fields are what the model sees");
        assert_eq!(sent["type"], "object");
        assert_eq!(body["reasoning_effort"], "enormous");
    }

    #[test]
    fn a_tool_call_round_is_one_assistant_with_calls_then_one_tool_message_per_result() {
        let model = gateway();
        let mut assistant = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "deepseek-v4-flash", 0);
        assistant.content = vec![Content::text("reading"), Content::ToolCall(rpi_ai::types::ToolCall { id: "call-1".into(), kind: rpi_ai::types::ToolCallType, name: "read".into(), arguments: json!({"path": "hello.txt"}), thought_signature: None, namespace: None, recorded: None })];
        assistant.stop_reason = StopReason::ToolUse;
        let result = rpi_ai::types::ToolResultMessage {
            role: rpi_ai::types::ToolResultRole,
            tool_call_id: "call-1".into(),
            tool_name: "read".into(),
            content: vec![Content::text("hi")],
            details: None,
            usage: None,
            added_tool_names: Vec::new(),
            is_error: false,
            timestamp: 0,
        };
        let body = body(&model, &context(None, vec![Message::Assistant(Box::new(assistant)), Message::ToolResult(Box::new(result))], vec![]), &SimpleStreamOptions::default());
        assert_eq!(body["messages"], json!([
            {"role": "assistant", "content": "reading", "tool_calls": [{"id": "call-1", "type": "function", "function": {"name": "read", "arguments": "{\"path\":\"hello.txt\"}"}}], "reasoning_content": ""},
            {"role": "tool", "tool_call_id": "call-1", "content": "hi"},
        ]), "the gateway's compat replays reasoning_content, empty when the model thought aloud nowhere");
        assert_eq!(body["reasoning_effort"], Value::Null, "thinking off sends no effort");
        assert_eq!(body["thinking"], Value::Null, "the openai thinking format sends no thinking switch; the deepseek one does");
        assert_eq!(resolve_max_tokens(&model, &SimpleStreamOptions { max_tokens: Some(16_000), ..Default::default() }), 16_000, "a pinned cap is sent verbatim");

        let mut zai = gateway_model("glm-5.3-flash", "http://127.0.0.1:8793", false, &ModelSettings { max_output_tokens: 131_072, thinking_format: Some("zai".into()), ..Default::default() });
        zai.sampling_params = Some(serde_json::Map::from_iter([("thinking".into(), crate::model::zai_thinking(ThinkingLevel::Medium))]));
        let body = super::body(&zai, &context(None, vec![Message::User(UserMessage::new("hello", 1))], vec![]), &SimpleStreamOptions::default());
        assert_eq!(body, json!({
            "model": "glm-5.3-flash",
            "messages": [{"role": "user", "content": "hello"}],
            "stream": true,
            "stream_options": {"include_usage": true},
            "max_tokens": 131072,
            "thinking": {"type": "enabled", "clear_thinking": false},
        }), "the zai format's thinking switch arrives through sampling params, last");
    }

    #[test]
    fn an_empty_assistant_message_is_dropped_and_no_system_message_without_a_prompt() {
        let model = gateway();
        let empty = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "deepseek-v4-flash", 0);
        let body = body(&model, &context(Some(""), vec![Message::Assistant(Box::new(empty)), Message::User(UserMessage::new("go", 1))], vec![]), &SimpleStreamOptions::default());
        assert_eq!(body["messages"], json!([{"role": "user", "content": "go"}]));
    }
}
