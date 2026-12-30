#![allow(unreachable_pub)]
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use rpi_agent::AgentMessage;
use rpi_ai::Provider;
use rpi_ai::event_stream::{
    AssistantMessageEventStream, create_assistant_message_event_stream,
};
use rpi_ai::types::{
    AssistantMessage, AssistantMessageEvent, Content, Context, DoneReason, Message, StopReason,
    ThinkingLevel, UserContent, UserMessage,
};
use rpi_ai::{Model, SimpleStreamOptions};
use rpi_harness::agent_harness::{AgentHarness, WeakAgentHarness};
use rpi_harness::compaction::{CompactionLlmOptions, generate_summary_with_usage};
use rpi_harness::messages::convert_to_llm;
use rpi_harness::session::context::{
    SessionContextBuildOptions, build_context_entries, build_session_context,
    session_entry_to_context_messages,
};
use rpi_harness::session::types::{EntryOrder, EntryQuery};
use rpi_harness::types::AgentHarnessStreamOptions;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

pub use rpi_harness::session::types::Entry;
use crate::history::{self, HistoryPolicy};
use crate::turn::SUMMARY_RESERVE_TOKENS;
use crate::wire;

pub const REQUEST_ENTRY_TYPE: &str = "sandbar.request";
pub const SETTINGS_ENTRY_TYPE: &str = "sandbar.settings";
pub const REQUEST_POLICY_VERSION: u64 = 1;
pub const CALL_TURN: &str = "turn";
pub const CALL_SUMMARY: &str = "summary";

const ABANDONED_GRACE: Duration = Duration::from_secs(5);

const SETTLE_LIMIT: Duration = Duration::from_secs(10);

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

pub fn canonical(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            Value::Object(keys.into_iter().map(|key| (key.clone(), canonical(&map[key]))).collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(canonical).collect()),
        other => other.clone(),
    }
}

pub fn digest_json(value: &Value) -> String {
    sha256_hex(&serde_json::to_vec(&canonical(value)).expect("a JSON value always serializes"))
}

pub fn short(hash: &str) -> String {
    hash.chars().take(12).collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub system: Option<String>,
    pub model: Model,
    pub thinking: ThinkingLevel,
    pub tools: Vec<Value>,
    pub max_tokens: u64,
    pub temperature: Option<f64>,
}

impl Frame {
    pub fn of(model: &Model, ctx: &Context, opts: &SimpleStreamOptions) -> Self {
        Self {
            system: ctx.system_prompt.clone().filter(|s| !s.is_empty()),
            model: model.clone(),
            thinking: opts.reasoning_level(),
            tools: ctx.tools.iter().map(|tool| json!(tool)).collect(),
            max_tokens: wire::resolve_max_tokens(model, opts),
            temperature: opts.temperature,
        }
    }

    pub fn value(&self) -> Value {
        let mut model = json!(self.model);
        if let Some(object) = model.as_object_mut() {
            object.remove("baseUrl");
            object.remove("headers");
        }
        json!({
            "system": self.system,
            "model": model,
            "thinking": self.thinking,
            "tools": self.tools,
            "max_tokens": self.max_tokens,
            "temperature": self.temperature,
        })
    }

    pub fn sha256(&self) -> String {
        digest_json(&self.value())
    }

    pub fn of_value(value: &Value) -> Option<Self> {
        let mut model = value.get("model")?.clone();
        model.as_object_mut()?.insert("baseUrl".into(), Value::String(String::new()));
        Some(Self {
            system: value.get("system")?.as_str().map(str::to_owned),
            model: serde_json::from_value(model).ok()?,
            thinking: serde_json::from_value(value.get("thinking")?.clone()).ok()?,
            tools: value.get("tools")?.as_array()?.into_iter().cloned().collect(),
            max_tokens: value.get("max_tokens")?.as_u64()?,
            temperature: value.get("temperature")?.as_f64(),
        })
    }

    pub fn options(&self) -> SimpleStreamOptions {
        let mut options = SimpleStreamOptions::default();
        options.reasoning = (self.thinking != ThinkingLevel::Off).then_some(self.thinking);
        options.max_tokens = Some(self.max_tokens);
        options.temperature = self.temperature;
        options
    }

    pub fn context(&self, messages: Vec<rpi_ai::types::Message>) -> Result<Context, String> {
        let mut tools = Vec::with_capacity(self.tools.len());
        for tool in &self.tools {
            let name = tool.get("name").and_then(Value::as_str).unwrap_or("").to_owned();
            tools.push(serde_json::from_value(tool.clone()).map_err(|_| format!("its tool {name:?} does not read back as one"))?);
        }
        Ok(Context { system_prompt: self.system.clone(), messages, tools })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub sha256: String,
}

pub fn persisted(messages: &[AgentMessage]) -> Value {
    let value = json!(messages);
    serde_json::from_value::<Vec<AgentMessage>>(value.clone()).map(|read| json!(read)).unwrap_or(value)
}

pub fn item_of(entry: &Entry, projected: &[AgentMessage]) -> Option<Item> {
    (!projected.is_empty()).then(|| Item { id: entry.id().to_owned(), sha256: digest_json(&persisted(projected)) })
}

pub fn projection(policy: HistoryPolicy) -> SessionContextBuildOptions {
    SessionContextBuildOptions { entry_transforms: vec![history::rolling_window(policy)], entry_projectors: history::entry_projectors() }
}

pub struct Projection {
    pub items: Vec<Item>,
    pub messages: Vec<AgentMessage>,
}

pub fn items_of(entries: &[Entry], options: &SessionContextBuildOptions) -> Vec<Item> {
    let window = build_context_entries(entries, options);
    window
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| item_of(entry, &session_entry_to_context_messages(entry, index, &window, options)))
        .collect()
}

pub fn project(entries: &[Entry], options: &SessionContextBuildOptions) -> Projection {
    Projection { items: items_of(entries, options), messages: build_session_context(entries, options).messages }
}

pub fn summary_items(entries: &[Entry], policy: HistoryPolicy) -> Vec<Item> {
    let plan = history::plan(entries, &policy);
    if !plan.needs_summary {
        return Vec::new();
    }
    entries[plan.summarise_from..plan.cut].iter().filter_map(|entry| match entry {
        Entry::Message(message) => item_of(entry, std::slice::from_ref(&message.message)),
        _ => None,
    }).collect()
}

pub const SUMMARIZATION_SYSTEM_PROMPT: &str = "You are a context summarization assistant. Your task is to read a conversation between a user and an AI assistant, then produce a structured summary following the exact format specified.\n\nDo NOT continue the conversation. Do NOT respond to any questions in the conversation. ONLY output the structured summary.";
const SUMMARIZATION_PROMPT: &str = "The messages above are a conversation to summarize. Create a structured context checkpoint summary that another LLM will use to continue the work.\n\nUse this EXACT format:\n\n## Goal\n[What is the user trying to accomplish? Can be multiple items if the session covers different tasks.]\n\n## Constraints & Preferences\n- [Any constraints, preferences, or requirements mentioned by user]\n- [Or \"(none)\" if none were mentioned]\n\n## Progress\n### Done\n- [x] [Completed tasks/changes]\n\n### In Progress\n- [ ] [Current work]\n\n### Blocked\n- [Issues preventing progress, if any]\n\n## Key Decisions\n- **[Decision]**: [Brief rationale]\n\n## Next Steps\n1. [Ordered list of what should happen next]\n\n## Critical Context\n- [Any data, examples, or references needed to continue]\n- [Or \"(none)\" if not applicable]\n\nKeep each section concise. Preserve exact file paths, function names, and error messages.";
const UPDATE_SUMMARIZATION_PROMPT: &str = "The messages above are NEW conversation messages to incorporate into the existing summary provided in <previous-summary> tags.\n\nUpdate the existing structured summary with new information. RULES:\n- PRESERVE all existing information from the previous summary\n- ADD new progress, decisions, and context from the new messages\n- UPDATE the Progress section: move items from \"In Progress\" to \"Done\" when completed\n- UPDATE \"Next Steps\" based on what was accomplished\n- PRESERVE exact file paths, function names, and error messages\n- If something is no longer relevant, you may remove it\n\nUse this EXACT format:\n\n## Goal\n[Preserve existing goals, add new ones if the task expanded]\n\n## Constraints & Preferences\n- [Preserve existing, add new ones discovered]\n\n## Progress\n### Done\n- [x] [Include previously done items AND newly completed items]\n\n### In Progress\n- [ ] [Current work - update based on progress]\n\n### Blocked\n- [Current blockers - remove if resolved]\n\n## Key Decisions\n- **[Decision]**: [Brief rationale] (preserve all previous, add new)\n\n## Next Steps\n1. [Update based on current state]\n\n## Critical Context\n- [Preserve important context, add new if needed]\n\nKeep each section concise. Preserve exact file paths, function names, and error messages.";
const SUMMARY_GUARD: &str = "Do NOT continue the conversation. Do NOT respond to any questions in the conversation. ONLY output the structured summary.";
const SUMMARY_BLOCK_OPEN: &str = "<summary-instruction>\n";
const SUMMARY_BLOCK_CLOSE: &str = "\n</summary-instruction>";

pub fn summary_max_tokens(model: &Model) -> u64 {
    let reserve = SUMMARY_RESERVE_TOKENS.max(0) as u64;
    let budget = ((reserve as f64) * 0.8).floor() as u64;
    if model.max_tokens > 0 { budget.min(model.max_tokens) } else { budget }
}

pub fn summary_options(thinking: ThinkingLevel, model: &Model) -> SimpleStreamOptions {
    let mut options = SimpleStreamOptions::default();
    options.max_tokens = Some(summary_max_tokens(model));
    options.reasoning = (thinking != ThinkingLevel::Off).then_some(thinking);
    options
}

pub fn summary_context(system_prompt: Option<String>, messages: &[AgentMessage], previous_summary: Option<&str>) -> Context {
    let base_prompt = if previous_summary.is_some() { UPDATE_SUMMARIZATION_PROMPT } else { SUMMARIZATION_PROMPT };
    let mut instruction = String::from(SUMMARY_BLOCK_OPEN);
    if let Some(previous) = previous_summary {
        instruction.push_str(&format!("<previous-summary>\n{previous}\n</previous-summary>\n\n"));
    }
    instruction.push_str(base_prompt);
    instruction.push_str(&format!("\n\n{SUMMARY_GUARD}"));
    instruction.push_str(SUMMARY_BLOCK_CLOSE);
    let mut llm_messages = convert_to_llm(messages.to_vec());
    llm_messages.push(Message::User(UserMessage::new(
        UserContent::Blocks(vec![Content::text(instruction)]),
        unix_ms(),
    )));
    Context { system_prompt, messages: llm_messages, tools: Vec::new() }
}

fn unix_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn user_text(content: &UserContent) -> String {
    match content {
        UserContent::Text(text) => text.clone(),
        UserContent::Blocks(blocks) => Content::text_only(blocks, "\n"),
    }
}

pub fn is_summary_context(ctx: &Context) -> bool {
    if ctx.system_prompt.as_deref() == Some(SUMMARIZATION_SYSTEM_PROMPT) {
        return true;
    }
    if !ctx.tools.is_empty() {
        return false;
    }
    ctx.messages.last().and_then(|message| match message {
        Message::User(user) => Some(user_text(&user.content)),
        _ => None,
    }).is_some_and(|text| {
        text.starts_with(SUMMARY_BLOCK_OPEN)
            && text.ends_with(SUMMARY_BLOCK_CLOSE)
            && text.contains(SUMMARY_GUARD)
            && (text.contains(SUMMARIZATION_PROMPT) || text.contains(UPDATE_SUMMARIZATION_PROMPT))
    })
}

fn summary_request_items(entries: &[Entry], ctx: &Context) -> Option<Vec<Item>> {
    let targets = ctx.messages.get(..ctx.messages.len().saturating_sub(1))?;
    let mut items = Vec::with_capacity(targets.len());
    let mut cursor = entries.iter();
    'outer: for target in targets {
        for entry in cursor.by_ref() {
            if let Entry::Message(message) = entry {
                let projected = convert_to_llm(vec![message.message.clone()]);
                if projected.len() == 1 && json!(&projected[0]) == json!(target) {
                    items.push(item_of(entry, std::slice::from_ref(&message.message))?);
                    continue 'outer;
                }
            }
        }
        return None;
    }
    Some(items)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub position: usize,
    pub version: u64,
    pub turn: String,
    pub call: u64,
    pub kind: String,
    pub settings: String,
    pub items: Vec<Item>,
    pub through: Option<String>,
    pub sha256: String,
    pub bytes: u64,
    pub messages: usize,
    pub usage: Option<Value>,
    pub stop: Option<String>,
    pub raw_estimate: Option<usize>,
    pub budget: Option<crate::budget::Frame>,
    pub data: Value,
}

impl Record {
    fn of(data: &Value, position: usize, previous: &[Item]) -> Result<Self, String> {
        let text = |key: &str| data.get(key).and_then(Value::as_str).map(str::to_owned).ok_or_else(|| format!("its {key} is missing"));
        let number = |key: &str| data.get(key).and_then(Value::as_u64).ok_or_else(|| format!("its {key} is missing"));
        let same = data.pointer("/items/same").and_then(Value::as_u64).unwrap_or(0) as usize;
        if same > previous.len() {
            return Err(format!("it shares {same} items with the request before it, which has {}", previous.len()));
        }
        let rest = data.pointer("/items/rest").and_then(Value::as_array).ok_or("its items are missing")?;
        let mut items = previous[..same].to_vec();
        for item in rest {
            let pair = item.as_array().filter(|pair| pair.len() == 2).ok_or("an item is not an id and a hash")?;
            items.push(Item {
                id: pair[0].as_str().ok_or("an item has no id")?.to_owned(),
                sha256: pair[1].as_str().ok_or("an item has no hash")?.to_owned(),
            });
        }
        let through = match data.get("through") {
            Some(Value::Null) => None,
            Some(value) => Some(value.as_str().map(str::to_owned).ok_or("its through is not an entry id")?),
            None => return Err("its through is missing".to_owned()),
        };
        Ok(Self {
            position,
            version: number("v")?,
            turn: text("turn")?,
            call: number("call")?,
            kind: text("kind")?,
            settings: text("settings")?,
            items,
            through,
            sha256: text("sha256")?,
            bytes: number("bytes")?,
            messages: number("messages")? as usize,
            usage: data.get("usage").filter(|usage| !usage.is_null()).cloned(),
            stop: data.get("stop").and_then(Value::as_str).map(str::to_owned),
            raw_estimate: data.get("raw_estimate").and_then(Value::as_u64).filter(|raw| *raw > 0).map(|raw| raw as usize),
            budget: crate::budget::Frame::of_data(Some(data)),
            data: data.clone(),
        })
    }
}

pub fn latest_answered(entries: &[Entry]) -> Option<(String, crate::budget::Answered)> {
    records(entries).0.into_iter().rev().find_map(|record| {
        if record.kind != CALL_TURN {
            return None;
        }
        Some((record.turn, crate::budget::Answered::new(crate::usage::prompt_counted(record.usage.as_ref())?, record.raw_estimate?)?))
    })
}

pub fn latest_turn_pin(entries: &[Entry]) -> Option<crate::budget::SelectionPin> {
    let last = records(entries).0.into_iter().rev().find(|record| record.kind == CALL_TURN)?;
    let stubbed = last.budget.as_ref().and_then(|frame| frame.pin.as_ref()).is_some_and(|pin| pin.stubbed);
    Some(crate::budget::SelectionPin { kept: last.items.into_iter().map(|item| item.id).collect(), through: last.through?, stubbed })
}

pub fn records(entries: &[Entry]) -> (Vec<Record>, Vec<(usize, String)>) {
    let mut out = Vec::new();
    let mut unreadable = Vec::new();
    let mut previous: Vec<Item> = Vec::new();
    for (position, entry) in entries.iter().enumerate() {
        let Entry::Custom(custom) = entry else { continue };
        if custom.custom_type != REQUEST_ENTRY_TYPE {
            continue;
        }
        let Some(data) = custom.data.as_ref() else {
            unreadable.push((position, "it carries no data".to_owned()));
            continue;
        };
        match Record::of(data, position, &previous) {
            Ok(record) => {
                previous = record.items.clone();
                out.push(record);
            }
            Err(reason) => unreadable.push((position, reason)),
        }
    }
    (out, unreadable)
}

pub fn settings_hashes(entries: &[Entry]) -> BTreeSet<String> {
    entries
        .iter()
        .filter_map(|entry| match entry {
            Entry::Custom(custom) if custom.custom_type == SETTINGS_ENTRY_TYPE => custom.data.as_ref()?.get("sha256")?.as_str().map(str::to_owned),
            _ => None,
        })
        .collect()
}

pub fn frame_before(entries: &[Entry], position: usize, sha256: &str) -> Option<Frame> {
    entries[..position].iter().rev().find_map(|entry| match entry {
        Entry::Custom(custom) if custom.custom_type == SETTINGS_ENTRY_TYPE => {
            let data = custom.data.as_ref()?;
            (data.get("sha256")?.as_str()? == sha256).then(|| Frame::of_value(data.get("frame")?)).flatten()
        }
        _ => None,
    })
}

pub fn describe(entries: &[Entry], id: &str) -> String {
    let Some(entry) = entries.iter().find(|entry| entry.id() == id) else {
        return "an entry that is no longer in the transcript".to_owned();
    };
    match entry {
        Entry::Message(message) => match &message.message {
            AgentMessage::User(_) => "the person's message".to_owned(),
            AgentMessage::Assistant(_) => "an assistant message".to_owned(),
            AgentMessage::ToolResult(_) => "a tool result".to_owned(),
            AgentMessage::Custom(custom) => format!("a {} message", custom.role),
        },
        Entry::Custom(custom) => format!("the {} entry", custom.custom_type),
        Entry::Compaction(_) => "a compaction entry".to_owned(),
        Entry::BranchSummary(_) => "a branch summary entry".to_owned(),
        _ => "an entry".to_owned(),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rebuilt {
    pub items: Vec<Item>,
    pub body: Value,
    pub sha256: String,
    pub bytes: usize,
    pub messages: usize,
}

impl Rebuilt {
    fn new(items: Vec<Item>, body: Value, messages: usize) -> Self {
        let bytes = wire::bytes(&body);
        Self { items, sha256: sha256_hex(&bytes), bytes: bytes.len(), body, messages }
    }
}

async fn path(harness: &AgentHarness) -> anyhow::Result<Vec<Entry>> {
    harness
        .session()
        .find_entries(&EntryQuery { order: Some(EntryOrder::OldestFirst), ..Default::default() })
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))
}

fn built_from<'a>(entries: &'a [Entry], record: &Record) -> Result<&'a [Entry], String> {
    let Some(id) = record.through.as_deref() else { return Ok(&[]) };
    entries[..record.position]
        .iter()
        .rposition(|entry| entry.id() == id)
        .map(|index| &entries[..=index])
        .ok_or_else(|| format!("it was built through entry {id}, which is not in the transcript before it"))
}

fn entry_message(entries: &[Entry], id: &str) -> Result<AgentMessage, String> {
    match entries.iter().find(|entry| entry.id() == id) {
        Some(Entry::Message(message)) => Ok(message.message.clone()),
        Some(_) => Err(format!("entry {id} is not a message")),
        None => Err(format!("entry {id} is not in the transcript the request was built from")),
    }
}

#[derive(Default)]
struct Capture(StdMutex<Option<(Model, Context, SimpleStreamOptions)>>);

#[async_trait::async_trait]
impl Provider for Capture {
    fn id(&self) -> &str {
        "capture"
    }

    fn models(&self) -> &[Model] {
        &[]
    }

    async fn stream_simple(&self, model: &Model, ctx: &Context, opts: &SimpleStreamOptions) -> AssistantMessageEventStream {
        *self.0.lock().unwrap() = Some((model.clone(), ctx.clone(), opts.clone()));
        let (mut producer, stream) = create_assistant_message_event_stream();
        let mut message = AssistantMessage::terminal(model.api.clone(), "capture", model.id.clone(), StopReason::Stop, "", 0);
        message.content = vec![rpi_ai::types::Content::text("captured")];
        let _ = producer.push(AssistantMessageEvent::Done { reason: DoneReason::Stop, message }).await;
        stream
    }
}

async fn summary_body(frame: &Frame, record: &Record, prefix: &[Entry]) -> Result<(Value, usize), String> {
    let messages: Vec<AgentMessage> = record.items.iter().map(|item| entry_message(prefix, &item.id)).collect::<Result<_, _>>()?;
    let previous = history::latest_summary(prefix).map(|summary| summary.text);
    if frame.system.as_deref() != Some(SUMMARIZATION_SYSTEM_PROMPT) {
        let base = frame.context(Vec::new())?;
        let context = summary_context(base.system_prompt, &messages, previous.as_deref());
        let count = context.messages.len();
        return Ok((wire::body(&frame.model, &context, &frame.options()), count));
    }
    let capture = Arc::new(Capture::default());
    let options = CompactionLlmOptions {
        provider: capture.clone(),
        model: frame.model.clone(),
        api_key: None,
        signal: CancellationToken::new(),
        thinking_level: Some(frame.thinking),
        retry: None,
        custom_instructions: None,
        stream_options: AgentHarnessStreamOptions::default(),
    };
    if let Err(e) = generate_summary_with_usage(&messages, SUMMARY_RESERVE_TOKENS, previous.as_deref(), &options).await {
        return Err(format!("the summary request could not be assembled again: {e}"));
    }
    let (model, ctx, opts) = capture.0.lock().unwrap().take().ok_or("the summary request assembled nothing")?;
    Ok((wire::body(&model, &ctx, &opts), 1))
}

fn carries_directive(messages: &[AgentMessage]) -> bool {
    messages.iter().any(|message| match message {
        AgentMessage::ToolResult(result) => rpi_agent::has_tool_result_context_directive(result),
        _ => false,
    })
}

pub async fn rebuild(record: &Record, frame: &Frame, prefix: &[Entry], policy: HistoryPolicy, options: &SessionContextBuildOptions) -> Result<Rebuilt, String> {
    match record.kind.as_str() {
        CALL_TURN => {
            let projection = project(prefix, options);
            if carries_directive(&projection.messages) {
                return Err("a tool result in its context carries a provider-context directive, which the loop re-projects per call and this build cannot rebuild offline".to_owned());
            }
            let messages = convert_to_llm(projection.messages);
            let count = messages.len();
            let context = frame.context(messages)?;
            Ok(Rebuilt::new(projection.items, wire::body(&frame.model, &context, &frame.options()), count))
        }
        CALL_SUMMARY => {
            let items = record.items.clone();
            let (body, count) = summary_body(frame, record, prefix).await?;
            Ok(Rebuilt::new(items, body, count))
        }
        other => Err(format!("its kind {other:?} is not one this build rebuilds")),
    }
}

pub fn first_difference(entries: &[Entry], sent: &[Item], now: &[Item]) -> Option<String> {
    for (index, (was, is)) in sent.iter().zip(now).enumerate() {
        if was.id != is.id {
            return Some(format!("item {}, {} `{}`, was sent then and item {} ({} `{}`) is rebuilt in its place", index + 1, describe(entries, &was.id), was.id, index + 1, describe(entries, &is.id), is.id));
        }
        if was.sha256 != is.sha256 {
            return Some(format!("item {}, {} `{}`, differs: what it projects to changed ({} then, {} now)", index + 1, describe(entries, &was.id), was.id, short(&was.sha256), short(&is.sha256)));
        }
    }
    match (sent.len(), now.len()) {
        (a, b) if a > b => Some(format!("item {}, {} `{}`, was sent then and nothing is rebuilt in its place", b + 1, describe(entries, &sent[b].id), sent[b].id)),
        (a, b) if a < b => Some(format!("item {}, {} `{}`, is rebuilt now and was not sent then", a + 1, describe(entries, &now[a].id), now[a].id)),
        _ => None,
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    pub requests: usize,
    pub matched: usize,
    pub not_rebuilt: Vec<String>,
    pub differs: Option<String>,
}

impl Report {
    pub fn text(&self) -> String {
        let mut lines: Vec<String> = self.not_rebuilt.clone();
        if let Some(differs) = &self.differs {
            lines.push(differs.clone());
        }
        lines.iter().map(|line| format!("{line}\n")).collect()
    }

    pub fn clean(&self) -> bool {
        self.differs.is_none() && self.not_rebuilt.is_empty()
    }
}

pub async fn verify(entries: &[Entry], policy: HistoryPolicy) -> Report {
    verify_using(entries, policy, |built, record| record.budget.as_ref().map(|budget| crate::budget::projection_with(budget.clone(), policy)).unwrap_or_else(|| crate::budget::projection_of(built, policy))).await
}

pub async fn verify_with(entries: &[Entry], policy: HistoryPolicy, options: &SessionContextBuildOptions) -> Report {
    verify_using(entries, policy, |_, _| options.clone()).await
}

async fn verify_using(entries: &[Entry], policy: HistoryPolicy, options: impl Fn(&[Entry], &Record) -> SessionContextBuildOptions) -> Report {
    let (records, unreadable) = records(entries);
    let mut report = Report { requests: records.len() + unreadable.len(), ..Default::default() };
    let mut unreadable = unreadable.into_iter().peekable();
    for (n, record) in records.iter().enumerate() {
        if unreadable.peek().is_some_and(|(position, _)| *position < record.position) {
            break;
        }
        let name = format!("request {} (turn {}, call {}{})", n + 1, record.turn, record.call, if record.kind == CALL_SUMMARY { ", the summary call" } else { "" });
        if record.version != REQUEST_POLICY_VERSION {
            report.not_rebuilt.push(format!("{name} was recorded under request policy v{}; this build rebuilds v{}", record.version, REQUEST_POLICY_VERSION));
            continue;
        }
        let Some(frame) = frame_before(entries, record.position, &record.settings) else {
            report.differs = Some(format!("{name}: its settings frame {} is not in the transcript", short(&record.settings)));
            return report;
        };
        let built = match built_from(entries, record) {
            Ok(built) => built,
            Err(reason) => {
                report.differs = Some(format!("{name} cannot be rebuilt: {reason}"));
                return report;
            }
        };
        let rebuilt = match rebuild(record, &frame, built, policy, &options(built, record)).await {
            Ok(rebuilt) => rebuilt,
            Err(reason) => {
                report.differs = Some(format!("{name} cannot be rebuilt: {reason}"));
                return report;
            }
        };
        if let Some(difference) = first_difference(built, &record.items, &rebuilt.items) {
            report.differs = Some(format!("{name} differs: {difference}"));
            return report;
        }
        if rebuilt.sha256 != record.sha256 {
            report.differs = Some(format!(
                "{name} differs: its items match, but the rebuilt request hashes to {}, not {} ({} messages rebuilt, {} sent): the difference is after the projection, in the provider's message conversion or wire format",
                short(&rebuilt.sha256),
                short(&record.sha256),
                rebuilt.messages,
                record.messages
            ));
            return report;
        }
        report.matched += 1;
    }
    if let Some((position, reason)) = unreadable.next() {
        report.differs = Some(format!("request {} (the transcript entry at {position}) is unreadable: {reason}", report.matched + report.not_rebuilt.len() + 1));
    }
    report
}

#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    pub n: usize,
    pub record: Record,
    pub rebuilt: Rebuilt,
}

impl Shown {
    pub fn matches(&self) -> bool {
        self.rebuilt.sha256 == self.record.sha256
    }

    pub fn note(&self) -> String {
        format!(
            "request {} (turn {}, call {}{}): the rebuilt request {} the recorded one; {} bytes, {} messages, {} items; {}",
            self.n,
            self.record.turn,
            self.record.call,
            if self.record.kind == CALL_SUMMARY { ", the summary call" } else { "" },
            if self.matches() { "matches" } else { "DIFFERS from" },
            self.rebuilt.bytes,
            self.rebuilt.messages,
            self.rebuilt.items.len(),
            self.record.stop.as_deref().unwrap_or("no answer")
        )
    }
}

pub async fn shown(entries: &[Entry], policy: HistoryPolicy, n: usize) -> Result<Shown, String> {
    let (records, _) = records(entries);
    let Some(record) = n.checked_sub(1).and_then(|index| records.get(index)) else {
        return Err(format!("there are {} recorded requests; there is no request {n}", records.len()));
    };
    if record.version != REQUEST_POLICY_VERSION {
        return Err(format!("request {n} (turn {}, call {}) was recorded under request policy v{}; this build rebuilds v{}", record.turn, record.call, record.version, REQUEST_POLICY_VERSION));
    }
    let frame = frame_before(entries, record.position, &record.settings).ok_or_else(|| format!("its settings frame {} is not in the transcript", short(&record.settings)))?;
    let prefix = built_from(entries, record)?;
    let rebuilt = rebuild(record, &frame, prefix, policy, &record.budget.as_ref().map(|budget| crate::budget::projection_with(budget.clone(), policy)).unwrap_or_else(|| crate::budget::projection_of(prefix, policy))).await?;
    Ok(Shown { n, record: record.clone(), rebuilt })
}

#[derive(Debug, Clone, PartialEq)]
pub struct FrameUse {
    pub sha256: String,
    pub frame: Frame,
    pub first_request: usize,
    pub requests: usize,
}

pub fn frames(entries: &[Entry]) -> Vec<FrameUse> {
    let mut uses: Vec<FrameUse> = Vec::new();
    for (n, record) in records(entries).0.iter().enumerate() {
        let Some(frame) = frame_before(entries, record.position, &record.settings) else { continue };
        match uses.iter_mut().find(|used| used.sha256 == record.settings) {
            Some(used) => used.requests += 1,
            None => uses.push(FrameUse { sha256: record.settings.clone(), frame, first_request: n + 1, requests: 1 }),
        }
    }
    uses
}

pub fn listing(records: &[Record], unreadable: &[(usize, String)]) -> String {
    let mut lines = String::new();
    for (n, record) in records.iter().enumerate() {
        lines.push_str(&format!(
            "{:<4} {:<34} {:<5} {:<8} {:>9}  {}  {:<4} {}  {}\n",
            n + 1,
            record.turn,
            record.call,
            record.kind,
            record.bytes,
            short(&record.sha256),
            record.items.len(),
            record.stop.as_deref().unwrap_or("-"),
            short(&record.settings),
        ));
    }
    for (position, reason) in unreadable {
        let number = records.iter().filter(|record| record.position < *position).count() + 1;
        lines.push_str(&format!("{number:<4} the transcript entry at {position} is unreadable: {reason}\n"));
    }
    lines
}

pub fn frames_listing(uses: &[FrameUse]) -> String {
    let mut lines = String::new();
    for used in uses {
        lines.push_str(&format!(
            "settings {:<12}  first used by request {:<4} {:>3} request(s)  model {}  thinking {}  max_tokens {}  tools {}  system {}\n",
            short(&used.sha256),
            used.first_request,
            used.requests,
            used.frame.model.id,
            crate::model::thinking_name(&used.frame.thinking),
            used.frame.max_tokens,
            used.frame.tools.len(),
            used.frame.system.as_deref().map(|system| sha256_hex(system.as_bytes())).map(|hash| short(&hash)).unwrap_or_else(|| "-".into()),
        ));
    }
    lines
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pending {
    pub kind: String,
    pub call: u64,
    pub frame: Frame,
    pub items: Vec<Item>,
    pub through: Option<String>,
    pub sha256: String,
    pub bytes: usize,
    pub messages: usize,
    pub raw_estimate: Option<usize>,
    pub budget: Option<crate::budget::Frame>,
}

fn shared_prefix(previous: &[Item], items: &[Item]) -> usize {
    previous.iter().zip(items).take_while(|(was, is)| was == is).count()
}

pub struct SummaryScope<'a>(&'a AtomicU64);

impl Drop for SummaryScope<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub struct CallTrace {
    harness: StdMutex<Option<WeakAgentHarness>>,
    policy: HistoryPolicy,
    turn: String,
    calls: AtomicU64,
    summarising: AtomicU64,
    known: StdMutex<BTreeSet<String>>,
    previous: StdMutex<Vec<Item>>,
    summary: StdMutex<Vec<Item>>,
    summary_through: StdMutex<Option<String>>,
    selected: StdMutex<Option<Selected>>,
    answered: StdMutex<Option<crate::budget::Answered>>,
    inflight: AtomicUsize,
    closing: CancellationToken,
    idle: Notify,
}

#[derive(Debug, Clone)]
pub struct Selected {
    pub items: Vec<Item>,
    pub raw_estimate: usize,
    pub budget: crate::budget::Frame,
}

impl CallTrace {
    pub fn open(policy: HistoryPolicy, turn: &str) -> Arc<Self> {
        Arc::new(Self {
            harness: StdMutex::new(None),
            policy,
            turn: turn.to_owned(),
            calls: AtomicU64::new(0),
            summarising: AtomicU64::new(0),
            known: StdMutex::new(BTreeSet::new()),
            previous: StdMutex::new(Vec::new()),
            summary: StdMutex::new(Vec::new()),
            summary_through: StdMutex::new(None),
            selected: StdMutex::new(None),
            answered: StdMutex::new(None),
            inflight: AtomicUsize::new(0),
            closing: CancellationToken::new(),
            idle: Notify::new(),
        })
    }

    pub async fn attach(&self, harness: AgentHarness) -> bool {
        let entries = match path(&harness).await {
            Ok(entries) => entries,
            Err(e) => {
                eprintln!("[turn] cannot read the transcript to trace its model calls: {e:#}");
                return false;
            }
        };
        *self.known.lock().unwrap() = settings_hashes(&entries);
        let (records, _) = records(&entries);
        if let Some(last) = records.last().filter(|record| record.version == REQUEST_POLICY_VERSION) {
            *self.previous.lock().unwrap() = last.items.clone();
        }
        *self.harness.lock().unwrap() = Some(harness.downgrade());
        true
    }

    pub fn summary_of(&self, entries: &[Entry]) {
        *self.summary.lock().unwrap() = summary_items(entries, self.policy);
        *self.summary_through.lock().unwrap() = entries.last().map(|entry| entry.id().to_owned());
    }

    pub fn selected(&self, window: &[Entry], raw_estimate: usize, budget: crate::budget::Frame) {
        *self.selected.lock().unwrap() = Some(Selected { items: items_of(window, &crate::budget::plain_options()), raw_estimate, budget });
    }

    pub fn answered(&self) -> Option<crate::budget::Answered> {
        *self.answered.lock().unwrap()
    }

    pub fn summarising(&self) -> SummaryScope<'_> {
        self.summarising.fetch_add(1, Ordering::SeqCst);
        SummaryScope(&self.summarising)
    }

    pub async fn begin(&self, model: &Model, ctx: &Context, opts: &SimpleStreamOptions) -> Option<Pending> {
        let harness = self.harness.lock().unwrap().as_ref().and_then(WeakAgentHarness::upgrade)?;
        let in_summary_scope = self.summarising.load(Ordering::SeqCst) > 0;
        let is_summary = in_summary_scope || is_summary_context(ctx);
        let (kind, items, raw_estimate, budget, through) = if in_summary_scope {
            (CALL_SUMMARY, self.summary.lock().unwrap().clone(), None, None, self.summary_through.lock().unwrap().clone())
        } else if is_summary {
            self.selected.lock().unwrap().take();
            let entries = match path(&harness).await {
                Ok(entries) => entries,
                Err(e) => {
                    eprintln!("[turn] cannot read the transcript to record a summary call of {}: {e:#}", self.turn);
                    return None;
                }
            };
            let through = entries.last().map(|entry| entry.id().to_owned());
            let items = if ctx.system_prompt.as_deref() == Some(SUMMARIZATION_SYSTEM_PROMPT) {
                summary_items(&entries, self.policy)
            } else {
                summary_request_items(&entries, ctx).unwrap_or_else(|| summary_items(&entries, self.policy))
            };
            (CALL_SUMMARY, items, None, None, through)
        } else {
            let entries = match path(&harness).await {
                Ok(entries) => entries,
                Err(e) => {
                    eprintln!("[turn] cannot read the transcript to record a model call of {}: {e:#}", self.turn);
                    return None;
                }
            };
            let through = entries.last().map(|entry| entry.id().to_owned());
            let selected = self.selected.lock().unwrap().take();
            let (items, raw_estimate, budget) = match selected {
                Some(selected) => (selected.items, Some(selected.raw_estimate), Some(selected.budget)),
                None => (items_of(&entries, &crate::budget::projection_of(&entries, self.policy)), None, None),
            };
            (CALL_TURN, items, raw_estimate, budget, through)
        };
        let frame = Frame::of(model, ctx, opts);
        let bytes = wire::bytes(&wire::body(model, ctx, opts));
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        Some(Pending { kind: kind.to_owned(), call, frame, items, raw_estimate, budget, through, sha256: sha256_hex(&bytes), bytes: bytes.len(), messages: ctx.messages.len() })
    }

    fn counted(&self, pending: &Pending, message: Option<&AssistantMessage>) {
        let counted = match (&pending.raw_estimate, message) {
            (Some(raw), Some(message)) if pending.kind == CALL_TURN => crate::budget::Answered::new(crate::usage::prompt_counted(Some(&json!(message.usage))).unwrap_or(0), *raw),
            _ => None,
        };
        if counted.is_some() {
            *self.answered.lock().unwrap() = counted;
        }
    }

    pub async fn complete(&self, pending: Pending, message: Option<&AssistantMessage>) {
        let Some(harness) = self.harness.lock().unwrap().as_ref().and_then(WeakAgentHarness::upgrade) else { return };
        let settings = pending.frame.sha256();
        if self.known.lock().unwrap().insert(settings.clone()) {
            let data = json!({ "sha256": settings, "frame": pending.frame.value() });
            if let Err(e) = harness.append_custom_entry(SETTINGS_ENTRY_TYPE, Some(data)).await {
                self.known.lock().unwrap().remove(&settings);
                eprintln!("[turn] cannot record a request's settings frame in the transcript: {e}");
            }
        }
        let same = shared_prefix(&self.previous.lock().unwrap(), &pending.items);
        let rest: Vec<Value> = pending.items[same..].iter().map(|item| json!([item.id, item.sha256])).collect();
        let data = json!({
            "v": REQUEST_POLICY_VERSION,
            "turn": self.turn,
            "call": pending.call,
            "kind": pending.kind,
            "settings": settings,
            "items": { "same": same, "rest": rest },
            "through": pending.through,
            "sha256": pending.sha256,
            "bytes": pending.bytes,
            "messages": pending.messages,
            "usage": message.map(|message| json!(message.usage)),
            "stop": message.map(|message| message.stop_reason.as_str()),
            "raw_estimate": pending.raw_estimate,
            "budget": pending.budget.map(|budget| budget.data()),
        });
        *self.previous.lock().unwrap() = pending.items;
        if let Err(e) = harness.append_custom_entry(REQUEST_ENTRY_TYPE, Some(data)).await {
            eprintln!("[turn] cannot record a model call in the transcript: {e}");
        }
    }

    pub fn follow(self: &Arc<Self>, pending: Pending, mut inner: AssistantMessageEventStream) -> AssistantMessageEventStream {
        let (mut producer, stream) = create_assistant_message_event_stream();
        let released = producer.cancellation_token();
        let trace = Arc::clone(self);
        trace.inflight.fetch_add(1, Ordering::SeqCst);
        tokio::spawn(async move {
            let mut outcome = None;
            loop {
                tokio::select! {
                    biased;
                    event = inner.next() => match event {
                        Some(event) if event.is_terminal() => {
                            outcome = Some(event.partial().clone());
                            trace.counted(&pending, outcome.as_ref());
                            let _ = producer.push(event).await;
                            break;
                        }
                        Some(event) => {
                            if !producer.push(event).await {
                                outcome = trace.abandoned(&mut inner).await;
                                trace.counted(&pending, outcome.as_ref());
                                break;
                            }
                        }
                        None => break,
                    },
                    _ = released.cancelled() => {
                        outcome = trace.abandoned(&mut inner).await;
                        trace.counted(&pending, outcome.as_ref());
                        break;
                    }
                }
            }
            trace.complete(pending, outcome.as_ref()).await;
            trace.settled();
        });
        stream
    }

    async fn abandoned(&self, inner: &mut AssistantMessageEventStream) -> Option<AssistantMessage> {
        tokio::select! {
            biased;
            event = inner.next() => event.filter(|event| event.is_terminal()).map(|event| event.partial().clone()),
            _ = tokio::time::sleep(ABANDONED_GRACE) => None,
            _ = self.closing.cancelled() => None,
        }
    }

    fn settled(&self) {
        self.inflight.fetch_sub(1, Ordering::SeqCst);
        self.idle.notify_one();
    }

    pub async fn settle(&self) {
        self.closing.cancel();
        let deadline = Instant::now() + SETTLE_LIMIT;
        while self.inflight.load(Ordering::SeqCst) > 0 {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else { break };
            if tokio::time::timeout(left, self.idle.notified()).await.is_err() {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use rpi_harness::session::types::{CustomEntry, EntryBase, MessageEntry};
    use rpi_ai::types::{UserContent, UserMessage};
    use crate::transcript::CONTEXT_ENTRY_TYPE;

    fn base(id: &str) -> EntryBase {
        EntryBase { entry_type: "custom".into(), id: id.into(), seq: 0, parent_id: None, timestamp: 0 }
    }

    fn custom(id: &str, custom_type: &str, data: Value) -> Entry {
        Entry::Custom(CustomEntry { base: base(id), custom_type: custom_type.into(), data: Some(data) })
    }

    fn user(id: &str, text: &str) -> Entry {
        Entry::Message(MessageEntry { base: EntryBase { entry_type: "message".into(), ..base(id) }, message: AgentMessage::User(UserMessage::new(UserContent::Text(text.into()), 0)), terminate: None })
    }

    fn context(id: &str, summary: &str) -> Entry {
        custom(id, CONTEXT_ENTRY_TYPE, json!({ "intro": "the working tree", "summary": summary }))
    }

    fn frame_data(sha256: &str, system: &str, max_tokens: u64) -> Value {
        let model = Model::new("deepseek-v4-flash", "deepseek-v4-flash", rpi_ai::types::Api::OpenaiCompletions, "sandbar-gateway", "http://127.0.0.1:8793/v1");
        json!({ "sha256": sha256, "frame": Frame { system: Some(system.into()), model, thinking: ThinkingLevel::Medium, tools: vec![], max_tokens, temperature: None }.value() })
    }

    fn item(id: &str, sha256: &str) -> Item {
        Item { id: id.into(), sha256: sha256.into() }
    }

    #[test]
    fn a_json_digest_ignores_key_order_and_floats_stay_stable() {
        let a = json!({"b": [1, 2.5, "x"], "a": {"d": null, "c": true}});
        let b = json!({"a": {"c": true, "d": null}, "b": [1, 2.5, "x"]});
        assert_eq!(digest_json(&a), digest_json(&b));
        assert_ne!(digest_json(&a), digest_json(&json!({"a": {"c": true, "d": null}, "b": [1, 2.6, "x"]})));
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(short("ba7816bf8f01cfea"), "ba7816bf8f01");
    }

    #[test]
    fn a_frame_round_trips_without_its_url_or_headers_and_pins_its_thinking_cap_and_temperature() {
        let model = crate::model::gateway_model("glm-5.3-flash", "http://127.0.0.1:8793", true, &crate::services::ModelSettings { max_output_tokens: 131_072, thinking_format: Some("zai".into()), ..Default::default() });
        let with_headers = Model { headers: Some(BTreeMap::from([("x-key".into(), "secret".into())])), ..model };
        let ctx = Context { system_prompt: Some("system".into()), messages: vec![], tools: vec![] };
        let options = SimpleStreamOptions { reasoning: Some(ThinkingLevel::High), temperature: Some(0.25), ..Default::default() };
        let frame = Frame::of(&with_headers, &ctx, &options);
        assert_eq!((frame.max_tokens, frame.thinking, frame.system.as_deref(), frame.temperature), (131_072, ThinkingLevel::High, Some("system"), Some(0.25)));
        let value = frame.value();
        assert!(value["model"].get("baseUrl").is_none() && value["model"].get("headers").is_none(), "{value}");
        assert!(!value.to_string().contains("secret"));
        let back = Frame::of_value(&value).expect("the frame reads back");
        assert_eq!(back.sha256(), frame.sha256());
        assert_eq!(back.model.compat, frame.model.compat);
        assert_eq!(back.model.thinking_level_map, frame.model.thinking_level_map);
        assert_eq!((back.system.clone(), back.tools.clone()), (frame.system.clone(), frame.tools.clone()));
        assert_eq!(back.options().max_tokens, Some(131_072));
        assert_eq!(back.options().reasoning, Some(ThinkingLevel::High));
        assert_eq!(back.options().temperature, Some(0.25));
        assert_eq!(Frame::of_value(&json!({ "system": null })), None, "a frame without its model is no frame");
        let mut without = value.clone();
        without.as_object_mut().unwrap().remove("temperature");
        assert_eq!(Frame::of_value(&without), None, "a frame states its temperature, even as null");
    }

    #[test]
    fn a_frame_s_tool_that_does_not_read_back_is_refused_by_name() {
        let frame = Frame { system: None, model: crate::model::gateway_model("deepseek-v4-flash", "http://127.0.0.1:8793", false, &Default::default()), thinking: ThinkingLevel::Medium, tools: vec![json!({ "name": "read" })], max_tokens: 1, temperature: None };
        assert_eq!(frame.context(Vec::new()).unwrap_err(), "its tool \"read\" does not read back as one");
        let tool = rpi_ai::types::Tool { name: "read".into(), description: "Read a file.".into(), parameters: rpi_ai::types::Schema::new(json!({"type": "object"})), constrained_sampling: None };
        let frame = Frame { tools: vec![json!(tool)], ..frame };
        assert_eq!(frame.context(Vec::new()).unwrap().tools.len(), 1);
    }

    #[test]
    fn a_record_shares_its_items_prefix_with_the_request_before_it() {
        let first = json!({
            "v": 1, "turn": "chat:s:1:0", "call": 1, "kind": "turn", "settings": "frame-hash",
            "items": { "same": 0, "rest": [["a", "ha"], ["b", "hb"]] },
            "through": "b", "sha256": "body-1", "bytes": 10, "messages": 2, "usage": {"input": 3}, "stop": "stop",
        });
        let second = json!({
            "v": 1, "turn": "chat:s:1:0", "call": 2, "kind": "turn", "settings": "frame-hash",
            "items": { "same": 2, "rest": [["c", "hc"]] }, "through": "c", "sha256": "body-2", "bytes": 20, "messages": 3,
            "usage": null, "stop": null,
        });
        let entries = vec![
            user("a", "one"),
            custom("s", SETTINGS_ENTRY_TYPE, frame_data("frame-hash", "system", 384_000)),
            user("b", "two"),
            custom("r1", REQUEST_ENTRY_TYPE, first),
            user("c", "three"),
            custom("r2", REQUEST_ENTRY_TYPE, second),
            custom("r3", REQUEST_ENTRY_TYPE, json!({ "v": 1, "items": { "same": 9, "rest": [] }, "through": null })),
            custom("r4", REQUEST_ENTRY_TYPE, json!({ "v": 1, "items": { "same": 0, "rest": [] } })),
        ];
        let (records, unreadable) = records(&entries);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].items, vec![item("a", "ha"), item("b", "hb")]);
        assert_eq!(records[0].through.as_deref(), Some("b"));
        assert_eq!(records[1].items, vec![item("a", "ha"), item("b", "hb"), item("c", "hc")]);
        assert_eq!((records[1].usage.clone(), records[0].usage.clone()), (None, Some(json!({"input": 3}))));
        assert_eq!(records[1].position, 5);
        assert_eq!(unreadable, vec![(6, "it shares 9 items with the request before it, which has 3".to_owned()), (7, "its through is missing".to_owned())]);
        assert_eq!(frame_before(&entries, 3, "frame-hash").map(|frame| frame.max_tokens), Some(384_000));
        assert_eq!(frame_before(&entries, 1, "frame-hash"), None, "the frame must be recorded before the request that names it");
        assert_eq!(settings_hashes(&entries), BTreeSet::from(["frame-hash".to_owned()]));
        assert_eq!(describe(&entries, "a"), "the person's message");
        assert_eq!(describe(&entries, "s"), format!("the {SETTINGS_ENTRY_TYPE} entry"));
        assert_eq!(built_from(&entries, &records[0]).unwrap().len(), 3, "a request is rebuilt from the transcript through the entry it names");
        assert_eq!(built_from(&entries, &records[1]).unwrap().len(), 5, "the record itself is not part of what the request was built from");
        assert!(built_from(&entries, &Record { through: Some("zz".into()), ..records[1].clone() }).is_err());
    }

    #[tokio::test]
    async fn an_empty_transcript_verifies_clean_and_a_corrupt_entry_is_named_in_order() {
        let policy = HistoryPolicy::default();
        let report = verify(&[], policy).await;
        assert_eq!(report, Report::default());
        assert!(report.clean());
        assert_eq!(report.text(), "", "a session with no calls prints nothing");

        let entries = vec![user("a", "one"), custom("r", REQUEST_ENTRY_TYPE, json!({ "turn": "x" }))];
        let report = verify(&entries, policy).await;
        assert_eq!(report.requests, 1);
        assert!(!report.clean());
        assert_eq!(report.differs.as_deref(), Some("request 1 (the transcript entry at 1) is unreadable: its items are missing"));

        let before = vec![context("ctx", "clean"), user("u", "hello")];
        let first = hashed_request(&before, 1);
        let mut later = before;
        later.push(frame_entry(first["settings"].as_str().unwrap()));
        later.push(custom("r1", REQUEST_ENTRY_TYPE, first));
        later.push(custom("r2", REQUEST_ENTRY_TYPE, json!({ "v": 1, "items": { "same": 0, "rest": [] }, "through": null, "turn": "x" })));
        let report = verify(&later, policy).await;
        assert_eq!((report.matched, report.differs.as_deref()), (1, Some("request 2 (the transcript entry at 4) is unreadable: its call is missing")), "the first request that is not clean is named, in the transcript's order");
    }

    fn test_frame() -> Frame {
        Frame { system: Some("system".into()), model: crate::model::gateway_model("deepseek-v4-flash", "http://127.0.0.1:8793", false, &Default::default()), thinking: ThinkingLevel::Medium, tools: vec![], max_tokens: 384_000, temperature: None }
    }

    fn hashed_request(entries: &[Entry], call: u64) -> Value {
        let policy = HistoryPolicy::default();
        let projected = project(entries, &projection(policy));
        let frame = test_frame();
        let messages = convert_to_llm(projected.messages);
        let body = wire::body(&frame.model, &frame.context(messages.clone()).unwrap(), &frame.options());
        let bytes = wire::bytes(&body);
        json!({
            "v": REQUEST_POLICY_VERSION, "turn": "chat:s:1:0", "call": call, "kind": CALL_TURN, "settings": frame.sha256(),
            "items": { "same": 0, "rest": projected.items.iter().map(|item| json!([item.id, item.sha256])).collect::<Vec<_>>() },
            "through": entries.last().map(|entry| entry.id()), "sha256": sha256_hex(&bytes), "bytes": bytes.len(), "messages": messages.len(), "usage": null, "stop": "stop",
        })
    }

    fn frame_entry(frame_sha256: &str) -> Entry {
        custom("s", SETTINGS_ENTRY_TYPE, json!({ "sha256": frame_sha256, "frame": test_frame().value() }))
    }

    #[tokio::test]
    async fn a_request_is_rebuilt_from_the_transcript_through_the_entry_it_names_whatever_was_written_after() {
        let policy = HistoryPolicy::default();
        let before = vec![context("ctx", "clean"), user("u", "wait forever")];
        let request = hashed_request(&before, 1);
        let frame_sha256 = request["settings"].as_str().unwrap().to_owned();
        let mut entries = before.clone();
        entries.push(assistant("a", "partial answer"));
        entries.push(frame_entry(&frame_sha256));
        let position = entries.len();
        entries.push(custom("r1", REQUEST_ENTRY_TYPE, request));
        let report = verify(&entries, policy).await;
        assert_eq!(report, Report { requests: 1, matched: 1, not_rebuilt: vec![], differs: None }, "{}", report.text());
        assert!(report.clean());

        let mut drifted = before.clone();
        drifted.push(frame_entry(&frame_sha256));
        let Entry::Custom(recorded) = &entries[position] else { panic!("a request entry") };
        let mut record = recorded.data.clone().unwrap();
        record["through"] = json!("a");
        drifted.push(assistant("a", "partial answer"));
        drifted.push(custom("r1", REQUEST_ENTRY_TYPE, record));
        let report = verify(&drifted, policy).await;
        assert!(report.differs.as_deref().unwrap().starts_with("request 1 (turn chat:s:1:0, call 1) differs: item 3, an assistant message `a`, is rebuilt now and was not sent then"), "{}", report.text());
    }

    fn assistant(id: &str, text: &str) -> Entry {
        let mut message = AssistantMessage::empty(rpi_ai::types::Api::OpenaiCompletions, "sandbar-gateway", "model", 0);
        message.content = vec![rpi_ai::types::Content::text(text)];
        message.stop_reason = StopReason::Aborted;
        Entry::Message(MessageEntry { base: EntryBase { entry_type: "message".into(), ..base(id) }, message: AgentMessage::Assistant(Box::new(message)), terminate: None })
    }

    #[test]
    fn an_item_is_hashed_in_the_form_the_transcript_holds() {
        use rpi_ai::types::{Content, ToolResultMessage, ToolResultRole};
        let live = ToolResultMessage {
            role: ToolResultRole,
            tool_call_id: "call-1".into(),
            tool_name: "read".into(),
            content: vec![Content::text("hi")],
            details: Some(Value::Null),
            usage: None,
            added_tool_names: Vec::new(),
            is_error: false,
            timestamp: 7,
        };
        let from_file = ToolResultMessage { details: None, ..live.clone() };
        let live = vec![AgentMessage::ToolResult(Box::new(live))];
        let from_file = vec![AgentMessage::ToolResult(Box::new(from_file))];
        assert_ne!(json!(live), json!(from_file), "a tool result the loop just wrote carries its details as a null the file drops");
        assert_eq!(digest_json(&persisted(&live)), digest_json(&persisted(&from_file)), "the hash is of the form the transcript holds");
        assert!(!carries_directive(&from_file), "a plain tool result carries no directive");
        let mut directed = ToolResultMessage {
            role: ToolResultRole,
            tool_call_id: "call-1".into(),
            tool_name: "read".into(),
            content: vec![Content::text("hi")],
            details: Some(json!({ "rpi.providerContext": { "action": "retain", "group": "g", "target": "t", "items": ["i"], "additionalTurns": 0 } })),
            usage: None, added_tool_names: Vec::new(), is_error: false, timestamp: 7,
        };
        assert!(carries_directive(&[AgentMessage::ToolResult(Box::new(directed.clone()))]), "a directive is named, whatever turns have passed");
        directed.is_error = true;
        assert!(!carries_directive(&[AgentMessage::ToolResult(Box::new(directed))]), "the loop ignores a directive on a failed result, and so does this");
        assert_eq!(item_of(&user("a", "one"), &[]), None, "an entry that projects to nothing is not an item");
        let entry = user("a", "one");
        let projected = [AgentMessage::User(UserMessage::new(UserContent::Text("one".into()), 0))];
        assert_eq!(item_of(&entry, &projected).map(|item| item.id), Some("a".into()));
    }

    #[test]
    fn the_first_difference_names_the_item_and_what_it_is() {
        let entries = vec![user("a", "one"), user("b", "two"), user("c", "three")];
        let item = |id: &str| Item { id: id.into(), sha256: format!("h{id}") };
        let same = vec![item("a"), item("b")];
        assert_eq!(first_difference(&entries, &same, &same), None);
        let changed = vec![item("a"), Item { id: "b".into(), sha256: "other".into() }];
        assert_eq!(first_difference(&entries, &same, &changed).as_deref(), Some("item 2, the person's message `b`, differs: what it projects to changed (hb then, other now)"));
        let replaced = vec![item("a"), item("c")];
        assert_eq!(first_difference(&entries, &same, &replaced).as_deref(), Some("item 2, the person's message `b`, was sent then and item 2 (the person's message `c`) is rebuilt in its place"));
        let shorter = vec![item("a")];
        assert_eq!(first_difference(&entries, &same, &shorter).as_deref(), Some("item 2, the person's message `b`, was sent then and nothing is rebuilt in its place"));
        let longer = vec![item("a"), item("b"), item("c")];
        assert_eq!(first_difference(&entries, &same, &longer).as_deref(), Some("item 3, the person's message `c`, is rebuilt now and was not sent then"));
    }

    #[tokio::test]
    async fn a_record_under_another_policy_version_is_not_rebuilt_and_one_without_its_frame_is_named() {
        let policy = HistoryPolicy::default();
        let before = vec![context("ctx", "clean"), user("u", "hello")];
        let request = hashed_request(&before, 1);
        let frame_sha256 = request["settings"].as_str().unwrap().to_owned();
        let mut entries = before.clone();
        entries.push(frame_entry(&frame_sha256));
        let mut other = request.clone();
        other["v"] = json!(REQUEST_POLICY_VERSION + 1);
        entries.push(custom("r1", REQUEST_ENTRY_TYPE, other));
        entries.push(custom("r2", REQUEST_ENTRY_TYPE, request.clone()));
        let report = verify(&entries, policy).await;
        assert_eq!((report.requests, report.matched), (2, 1));
        assert_eq!(report.not_rebuilt, vec![format!("request 1 (turn chat:s:1:0, call 1) was recorded under request policy v{}; this build rebuilds v{}", REQUEST_POLICY_VERSION + 1, REQUEST_POLICY_VERSION)]);
        assert!(report.differs.is_none() && !report.clean(), "a request under another policy is reported, not called corrupt, and the session does not verify clean");
        assert_eq!(report.text().lines().count(), 1);

        let mut no_frame = before.clone();
        no_frame.push(custom("r1", REQUEST_ENTRY_TYPE, request));
        let report = verify(&no_frame, policy).await;
        assert!(report.differs.as_deref().unwrap().starts_with("request 1 (turn chat:s:1:0, call 1): its settings frame "), "{}", report.text());
    }

    #[test]
    fn the_newest_answered_request_of_the_conversation_is_what_the_next_one_is_sized_by() {
        let record = |id: &str, kind: &str, usage: Value, raw: Option<usize>| custom(id, REQUEST_ENTRY_TYPE, json!({ "v": 1, "turn": "chat:s:1:7", "call": 1, "kind": kind, "settings": "x", "items": { "same": 0, "rest": [] }, "through": null, "sha256": "b", "bytes": 1, "messages": 1, "usage": usage, "raw_estimate": raw }));
        let first = record("r1", "turn", json!({ "input": 1000, "cacheRead": 200, "cacheWrite": 50 }), Some(400));
        let failed = record("r2", "turn", json!({ "input": 0, "cacheRead": 0, "cacheWrite": 0 }), Some(100));
        let summary = record("r3", "summary", json!({ "input": 5000 }), None);
        let unestimated = record("r4", "turn", json!({ "input": 10 }), None);
        let last = record("r5", "turn", json!({ "input": 204_643, "cacheRead": 128 }), Some(78_682));
        let answered = |prompt: usize, raw: usize| Some(("chat:s:1:7".to_owned(), crate::budget::Answered { prompt, raw }));
        assert_eq!(latest_answered(&[first.clone()]), answered(1250, 400), "the whole prompt, the cached part included, over the estimate of the same request");
        assert_eq!(latest_answered(&[first.clone(), failed.clone()]), answered(1250, 400), "a call that came back without a count is passed over: it deflates nothing");
        assert_eq!(latest_answered(&[first.clone(), summary.clone()]), answered(1250, 400), "the summary call is not the conversation");
        assert_eq!(latest_answered(&[first, unestimated.clone()]), answered(1250, 400), "a record from before estimates were carried is passed over");
        assert_eq!(latest_answered(&[failed, summary, unestimated.clone()]), None, "nothing counted and estimated");
        assert_eq!(latest_answered(&[unestimated, last]), answered(204_771, 78_682), "the newest answered request wins: the one the next call shares most of its tokens with");
    }

    #[tokio::test]
    async fn a_record_that_carries_its_frame_is_rebuilt_under_it_and_one_from_before_under_its_turn_s() {
        let policy = HistoryPolicy::default();
        let plain = crate::budget::Frame::of(60_000, None);
        let anchored = crate::budget::Frame::of(60_000, None).anchored(crate::budget::Answered::new(300_000, 150_000).unwrap());
        let history = |budget: &crate::budget::Frame| {
            let mut entries = vec![custom("ctx", CONTEXT_ENTRY_TYPE, json!({ "intro": "the working tree", "summary": "clean", "budget": budget.data() }))];
            for turn in 0..10 {
                entries.push(user(&format!("u-{turn}"), &"x".repeat(80_000)));
                entries.push(assistant(&format!("a-{turn}"), &"x".repeat(80_000)));
            }
            entries
        };
        let record_under = |entries: &[Entry], options: &SessionContextBuildOptions, budget: Option<crate::budget::Frame>| {
            let projected = project(entries, options);
            let frame = test_frame();
            let messages = convert_to_llm(projected.messages);
            let body = wire::body(&frame.model, &frame.context(messages.clone()).unwrap(), &frame.options());
            let bytes = wire::bytes(&body);
            let mut record = json!({
                "v": REQUEST_POLICY_VERSION, "turn": "chat:s:1:0", "call": 1, "kind": CALL_TURN, "settings": frame.sha256(),
                "items": { "same": 0, "rest": projected.items.iter().map(|item| json!([item.id, item.sha256])).collect::<Vec<_>>() },
                "through": entries.last().map(|entry| entry.id()), "sha256": sha256_hex(&bytes), "bytes": bytes.len(), "messages": messages.len(), "usage": null, "stop": "stop",
            });
            record["budget"] = budget.map(|budget| budget.data()).unwrap_or(Value::Null);
            (record, projected.items.len())
        };
        let transcript = |record: Value| {
            let mut entries = history(&plain);
            entries.push(frame_entry(record["settings"].as_str().unwrap()));
            entries.push(custom("r1", REQUEST_ENTRY_TYPE, record));
            entries
        };

        let (under_the_turn, kept) = record_under(&history(&plain), &crate::budget::projection_of(&history(&plain), policy), None);
        assert_eq!(verify(&transcript(under_the_turn.clone()), policy).await.matched, 1, "a record from before it carried a frame is rebuilt under the frame its turn's context entry says");
        let (under_its_own, fewer) = record_under(&history(&plain), &crate::budget::projection_with(anchored.clone(), policy), Some(anchored));
        assert!(fewer < kept, "the anchored frame keeps less: {fewer} vs {kept} items");
        let report = verify(&transcript(under_its_own.clone()), policy).await;
        assert!(report.clean(), "a record that carries its frame is rebuilt under that one, whatever its turn's context entry says: {}", report.text());
        let mut mislabelled = under_its_own.clone();
        mislabelled["budget"] = Value::Null;
        assert!(!verify(&transcript(mislabelled), policy).await.clean(), "the same items under no frame of their own are rebuilt under the turn's, and differ");
    }

    #[tokio::test]
    async fn latest_turn_pin_carries_the_last_turn_window_and_rebuilds_it_offline() {
        let policy = HistoryPolicy { window_tokens: 2_000_000, ..Default::default() };
        let mut entries = Vec::new();
        for t in 0..8 {
            entries.push(user(&format!("u-{t}"), &"x".repeat(40_000)));
            entries.push(assistant(&format!("a-{t}"), &"x".repeat(40_000)));
        }
        let initial = crate::budget::Frame { fixed_tokens: 0, calibration: 1.0, measured: Some(135_000), pin: None };
        let (_, first_window) = crate::budget::select(&entries, &policy, initial);
        let pin = crate::budget::SelectionPin { kept: first_window.iter().map(|e| e.id().to_owned()).collect(), through: entries.last().unwrap().id().to_owned(), stubbed: false };
        entries.push(user("u-next", &"y".repeat(4_000)));
        let (probe, _) = crate::budget::select(&entries, &policy, crate::budget::Frame { fixed_tokens: 0, calibration: 1.0, measured: Some(135_000), pin: Some(pin.clone()) });
        assert_eq!(probe.dropped_turns, 0);
        let carried_frame = crate::budget::Frame { fixed_tokens: 0, calibration: 138_000.0 / probe.raw_estimate as f64, measured: Some(138_000), pin: Some(pin) };
        let (expected, expected_window) = crate::budget::select(&entries, &policy, carried_frame.clone());
        assert_eq!(expected.dropped_turns, 0);
        assert!(expected.estimate > crate::budget::SESSION_TARGET_TOKENS && expected.estimate < crate::budget::SESSION_BUDGET_TOKENS);
        let projected = project(&entries, &crate::budget::projection_with(carried_frame.clone(), policy));
        assert_eq!(projected.items.len(), expected_window.len());
        let model_frame = test_frame();
        let messages = convert_to_llm(projected.messages);
        let bytes = wire::bytes(&wire::body(&model_frame.model, &model_frame.context(messages.clone()).unwrap(), &model_frame.options()));
        let record = json!({
            "v": REQUEST_POLICY_VERSION, "turn": "chat:s:1:1", "call": 1, "kind": CALL_TURN, "settings": model_frame.sha256(),
            "items": { "same": 0, "rest": projected.items.iter().map(|item| json!([item.id, item.sha256])).collect::<Vec<_>>() },
            "through": entries.last().map(|entry| entry.id()), "sha256": sha256_hex(&bytes), "bytes": bytes.len(), "messages": messages.len(), "usage": null, "stop": "stop",
            "budget": carried_frame.data(),
        });
        let mut transcript = entries.clone();
        transcript.push(frame_entry(&model_frame.sha256()));
        transcript.push(custom("r1", REQUEST_ENTRY_TYPE, record));
        let report = verify(&transcript, policy).await;
        assert!(report.clean(), "a carried-pin window rebuilds offline: {}", report.text());
        let pinned = latest_turn_pin(&transcript).unwrap();
        assert_eq!(pinned.through, entries.last().unwrap().id());
        assert_eq!(pinned.kept, projected.items.iter().map(|i| i.id.clone()).collect::<Vec<_>>());
        assert!(latest_turn_pin(&entries).is_none());
    }

    fn tool(name: &str) -> rpi_ai::types::Tool {
        rpi_ai::types::Tool { name: name.into(), description: "a tool".into(), parameters: rpi_ai::types::Schema::new(json!({"type": "object"})), constrained_sampling: None }
    }

    #[test]
    fn a_summary_context_reuses_the_session_header_and_appends_its_instruction_last() {
        let tools = vec![tool("bash"), tool("read")];
        let entries = vec![user("u1", "first question"), user("u2", "second question")];
        let messages: Vec<AgentMessage> = entries.iter().filter_map(|entry| match entry {
            Entry::Message(m) => Some(m.message.clone()),
            _ => None,
        }).collect();
        let ctx = summary_context(Some("session system".into()), &messages, Some("earlier summary"));
        assert_eq!(ctx.system_prompt.as_deref(), Some("session system"));
        assert!(ctx.tools.is_empty(), "summary calls offer no tools so the model cannot answer with a tool call");
        assert!(is_summary_context(&ctx));
        assert_eq!(&ctx.messages[..2], &convert_to_llm(messages)[..]);
        let Message::User(last) = ctx.messages.last().unwrap() else { panic!("last summary message is the instruction user message") };
        let text = user_text(&last.content);
        assert!(text.contains("<previous-summary>\nearlier summary\n</previous-summary>"));
        assert!(text.contains(UPDATE_SUMMARIZATION_PROMPT));
        assert!(text.contains(SUMMARY_GUARD), "the guard against continuing the conversation rides in the trailing instruction");

        let plain_turn = Context { system_prompt: Some("session system".into()), messages: vec![Message::User(UserMessage::new(UserContent::Text("hello".into()), 0))], tools: tools.clone() };
        assert!(!is_summary_context(&plain_turn));
        let pasted_turn = Context { system_prompt: Some("session system".into()), messages: vec![Message::User(UserMessage::new(UserContent::Text(text.clone()), 0))], tools };
        assert!(!is_summary_context(&pasted_turn), "a turn offering session tools is a turn even when its last user message pastes summary tags");
        let mut toolless_paste = pasted_turn.clone();
        toolless_paste.tools = Vec::new();
        toolless_paste.messages = vec![Message::User(UserMessage::new(UserContent::Text(format!("{SUMMARY_BLOCK_OPEN}hi{SUMMARY_BLOCK_CLOSE}")), 0))];
        assert!(!is_summary_context(&toolless_paste), "a bare tag-wrapped note without the guard and prompt is not a summary call");
        let legacy = Context { system_prompt: Some(SUMMARIZATION_SYSTEM_PROMPT.into()), messages: vec![], tools: vec![] };
        assert!(is_summary_context(&legacy));
    }

    #[tokio::test]
    async fn a_prefix_shaped_summary_verifies_offline_and_out_of_scope_items_match() {
        let policy = HistoryPolicy::default();
        let mut prefix = Vec::new();
        for turn in 0..12 {
            prefix.push(user(&format!("u-{turn}"), &format!("question {turn} {}", "x".repeat(40_000))));
            prefix.push(assistant(&format!("a-{turn}"), &"y".repeat(40_000)));
        }
        let model = test_frame().model;
        let frame = Frame { system: Some("session system".into()), model: model.clone(), thinking: ThinkingLevel::Medium, tools: vec![json!(tool("bash"))], max_tokens: summary_max_tokens(&model), temperature: None };
        let verify_prefix = |prefix: Vec<Entry>, refresh: bool| {
            let frame = frame.clone();
            let model = model.clone();
            async move {
                let plan = history::plan(&prefix, &policy);
                assert!(plan.needs_summary && plan.refresh == refresh, "needs_summary={} refresh={}", plan.needs_summary, plan.refresh);
                let items = summary_items(&prefix, policy);
                let ctx = summary_context(frame.system.clone(), &plan.to_summarise, plan.previous_summary.as_deref());
                let opts = summary_options(frame.thinking, &model);
                assert_eq!(frame.options().max_tokens, opts.max_tokens);
                assert_eq!(frame.options().reasoning, opts.reasoning);
                if !refresh {
                    let matched_items = summary_request_items(&prefix, &ctx);
                    assert_eq!(matched_items.as_ref(), Some(&items), "out-of-scope kind labeling recovers the transcript entries the summary read");
                }
                let body = wire::body(&model, &ctx, &opts);
                let bytes = wire::bytes(&body);
                let record = json!({
                    "v": REQUEST_POLICY_VERSION, "turn": "chat:s:1:0", "call": 1, "kind": CALL_SUMMARY, "settings": frame.sha256(),
                    "items": { "same": 0, "rest": items.iter().map(|item| json!([item.id, item.sha256])).collect::<Vec<_>>() },
                    "through": prefix.last().map(|entry| entry.id()), "sha256": sha256_hex(&bytes), "bytes": bytes.len(), "messages": ctx.messages.len(), "usage": null, "stop": "stop",
                });
                let mut transcript = prefix.clone();
                transcript.push(custom("s", SETTINGS_ENTRY_TYPE, json!({ "sha256": frame.sha256(), "frame": frame.value() })));
                transcript.push(custom("r1", REQUEST_ENTRY_TYPE, record));
                let report = verify(&transcript, policy).await;
                assert_eq!(report, Report { requests: 1, matched: 1, not_rebuilt: vec![], differs: None }, "{}", report.text());
            }
        };
        verify_prefix(prefix.clone(), false).await;
        let mut refreshed = vec![prefix[0].clone(), prefix[1].clone(), custom("h1", history::HISTORY_ENTRY_TYPE, json!({ "summary": "the earlier summary text", "summarised_tokens": 40000, "upto": prefix[1].id() }))];
        refreshed.extend(prefix[2..].to_vec());
        assert_eq!(history::latest_summary(&refreshed).map(|s| s.text).as_deref(), Some("the earlier summary text"));
        verify_prefix(refreshed, true).await;
    }
}
