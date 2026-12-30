use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use async_trait::async_trait;
use rpi_agent::{AgentError, AgentMessage, AgentTool, AgentToolResult, TextContentOrImage, ToolExecutionMode, ToolResultPartial};
use rpi_ai::types::{Content, Schema, StopReason, Tool, UserContent};
use rpi_harness::session::session::Session as HarnessSession;
use rpi_harness::session::types::{Entry, EntryOrder, EntryQuery};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{Exits, Ground, TRIM_ENTRY_TYPE, Trim, TrimState, bodies_of, estimate_of, latest_writes, replay};

pub const LISTED_ENTRIES: usize = 40;

pub const FIRST_LINE_CHARS: usize = 80;

pub const LISTING_LEAD: &str = "Entries you may drop from your context";

pub const BRIEF_KEPT: &str = "it is the brief and the spec";

pub const PERSON_KEPT: &str = "it is a person's message";

pub const STEP_KEPT: &str = "it is the step you are on";

pub const UNKNOWN_KEPT: &str = "its entry id is not on record";

const DELIVERED: &str = "delivered";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Record {
    pub messages: Vec<(String, AgentMessage)>,
    pub exits: BTreeMap<String, String>,
}

pub fn record_of(entries: &[Entry]) -> Record {
    let from = entries.iter().rposition(|entry| matches!(entry, Entry::Compaction(_))).map_or(0, |at| at + 1);
    let mut record = Record::default();
    for entry in &entries[from..] {
        match entry {
            Entry::Message(message) => {
                if matches!(&message.message, AgentMessage::Assistant(assistant) if assistant.stop_reason == StopReason::Deferred) {
                    continue;
                }
                record.messages.push((entry.id().to_owned(), message.message.clone()));
            }
            Entry::Custom(custom) if custom.custom_type == crate::jobs::JOB_ENTRY_TYPE => {
                let Some(data) = custom.data.as_ref() else { continue };
                if data.get("status").and_then(Value::as_str) != Some(DELIVERED) {
                    continue;
                }
                let Some(id) = data.get("entry_id").and_then(Value::as_str) else { continue };
                let command = data.get("command").and_then(Value::as_str).unwrap_or_default();
                record.exits.insert(id.to_owned(), command.to_owned());
            }
            _ => {}
        }
    }
    record
}

pub async fn record_of_session(session: &HarnessSession) -> anyhow::Result<Record> {
    let entries = session
        .find_entries(&EntryQuery { order: Some(EntryOrder::OldestFirst), ..Default::default() })
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(record_of(&entries))
}

fn same_blocks(a: &[Content], b: &[Content]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| match (x, y) {
            (Content::Text(p), Content::Text(q)) => p.text == q.text,
            (Content::Thinking(p), Content::Thinking(q)) => p.thinking == q.thinking,
            (Content::ToolCall(p), Content::ToolCall(q)) => p.id == q.id && p.name == q.name && p.arguments == q.arguments,
            (Content::Image(p), Content::Image(q)) => p.data == q.data,
            _ => false,
        })
}

fn same(a: &AgentMessage, b: &AgentMessage) -> bool {
    match (a, b) {
        (AgentMessage::User(x), AgentMessage::User(y)) => match (&x.content, &y.content) {
            (UserContent::Text(p), UserContent::Text(q)) => p == q,
            (UserContent::Blocks(p), UserContent::Blocks(q)) => same_blocks(p, q),
            _ => false,
        },
        (AgentMessage::Assistant(x), AgentMessage::Assistant(y)) => same_blocks(&x.content, &y.content),
        (AgentMessage::ToolResult(x), AgentMessage::ToolResult(y)) => x.tool_call_id == y.tool_call_id && x.tool_name == y.tool_name && same_blocks(&x.content, &y.content),
        _ => false,
    }
}

pub fn ids_of(record: &Record, messages: &[AgentMessage]) -> Vec<String> {
    let mut ids = Vec::with_capacity(messages.len());
    let mut at = 0usize;
    for message in messages {
        match (at..record.messages.len()).find(|&i| same(&record.messages[i].1, message)) {
            Some(i) => {
                ids.push(record.messages[i].0.clone());
                at = i + 1;
            }
            None => ids.push(String::new()),
        }
    }
    ids
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    ToolResult,
    AssistantStep,
    JobExit,
    Person,
}

impl Kind {
    pub fn label(self, results: usize) -> String {
        match self {
            Kind::ToolResult if results == 1 => "tool result".to_owned(),
            Kind::ToolResult => format!("tool results ({results})"),
            Kind::AssistantStep => "assistant step".to_owned(),
            Kind::JobExit => "job exit".to_owned(),
            Kind::Person => "a person's message".to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub ids: Vec<String>,
    pub kind: Kind,
    pub results: usize,
    pub first_line: String,
    pub tokens: usize,
    pub after: usize,
    pub kept: Option<String>,
    pub at: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layout {
    pub items: Vec<Item>,
}

pub fn latest_kept(path: &str) -> String {
    format!("it holds the latest state of {path}")
}

pub fn first_line(text: &str) -> String {
    let line: String = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("").chars().take(FIRST_LINE_CHARS).collect();
    if line.is_empty() { "(no text)".to_owned() } else { line }
}

fn exits_of(ids: &[String], record: &Record) -> Exits {
    ids.iter().enumerate().filter_map(|(at, id)| record.exits.get(id).map(|command| (at, (id.clone(), command.clone())))).collect()
}

fn calls_of(assistant: &rpi_ai::types::AssistantMessage) -> Vec<&str> {
    assistant.content.iter().filter_map(|content| match content {
        Content::ToolCall(tool) => Some(tool.id.as_str()),
        _ => None,
    }).collect()
}

pub fn text_of_message(message: &AgentMessage) -> String {
    match message {
        AgentMessage::Assistant(assistant) => Content::text_only(&assistant.content, "\n"),
        AgentMessage::ToolResult(result) => Content::text_only(&result.content, "\n"),
        AgentMessage::User(user) => crate::transcript::text_of_user(&user.content),
        AgentMessage::Custom(_) => String::new(),
    }
}

pub fn layout_of(messages: &[AgentMessage], ids: &[String], record: &Record) -> Layout {
    let exits = exits_of(ids, record);
    let bodies = bodies_of(messages, &exits);
    let latest = latest_writes(&bodies);
    let tokens: Vec<usize> = messages.iter().map(crate::history::message_tokens).collect();
    let mut after = vec![0usize; messages.len() + 1];
    for at in (0..messages.len()).rev() {
        after[at] = after[at + 1] + tokens[at];
    }
    let newest_step = messages.iter().rposition(|message| matches!(message, AgentMessage::Assistant(_)));
    let id_at = |at: usize| ids.get(at).cloned().unwrap_or_default();
    let unknown_at = |at: usize| ids.get(at).is_none_or(|id| id.is_empty());
    let mut items = Vec::new();
    let mut at = 0usize;
    while at < messages.len() {
        let item = match &messages[at] {
            AgentMessage::Assistant(assistant) => {
                let calls = calls_of(assistant);
                let mut end = at + 1;
                while end < messages.len() && matches!(&messages[end], AgentMessage::ToolResult(result) if calls.contains(&result.tool_call_id.as_str())) {
                    end += 1;
                }
                let results = end - at - 1;
                let members: Vec<String> = (at..end).map(id_at).collect();
                let kept = if members.iter().any(String::is_empty) {
                    Some(UNKNOWN_KEPT.to_owned())
                } else if Some(at) == newest_step {
                    Some(STEP_KEPT.to_owned())
                } else {
                    (0..results).find_map(|i| match &messages[at + 1 + i] {
                        AgentMessage::ToolResult(result) if latest.contains(&result.tool_call_id) => bodies.iter().find(|body| body.id == result.tool_call_id).and_then(|body| body.argument.as_deref()).map(latest_kept),
                        _ => None,
                    })
                };
                let text = if results > 0 { text_of_message(&messages[at + 1]) } else { Content::text_only(&assistant.content, "\n") };
                Item {
                    id: id_at(at),
                    ids: members,
                    kind: if results > 0 { Kind::ToolResult } else { Kind::AssistantStep },
                    results,
                    first_line: first_line(&text),
                    tokens: tokens[at..end].iter().sum(),
                    after: after[end],
                    kept,
                    at,
                    end,
                }
            }
            AgentMessage::ToolResult(result) => Item {
                id: id_at(at),
                ids: vec![id_at(at)],
                kind: Kind::ToolResult,
                results: 1,
                first_line: first_line(&Content::text_only(&result.content, "\n")),
                tokens: tokens[at],
                after: after[at + 1],
                kept: unknown_at(at).then(|| UNKNOWN_KEPT.to_owned()),
                at,
                end: at + 1,
            },
            AgentMessage::User(user) => {
                let job_exit = ids.get(at).is_some_and(|id| record.exits.contains_key(id));
                let kind = if job_exit { Kind::JobExit } else { Kind::Person };
                let kept = if unknown_at(at) {
                    Some(UNKNOWN_KEPT.to_owned())
                } else if job_exit {
                    None
                } else if at == 0 {
                    Some(BRIEF_KEPT.to_owned())
                } else {
                    Some(PERSON_KEPT.to_owned())
                };
                Item {
                    id: id_at(at),
                    ids: vec![id_at(at)],
                    kind,
                    results: 0,
                    first_line: first_line(&crate::transcript::text_of_user(&user.content)),
                    tokens: tokens[at],
                    after: after[at + 1],
                    kept,
                    at,
                    end: at + 1,
                }
            }
            _ => {
                at += 1;
                continue;
            }
        };
        at = item.end;
        items.push(item);
    }
    Layout { items }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing {
    pub listed: Vec<Item>,
    pub left_out: usize,
}

pub fn listing_of(layout: &Layout) -> Listing {
    let droppable: Vec<Item> = layout.items.iter().filter(|item| item.kept.is_none()).cloned().collect();
    let mut order: Vec<usize> = (0..droppable.len()).collect();
    order.sort_by(|&a, &b| droppable[b].tokens.cmp(&droppable[a].tokens).then(a.cmp(&b)));
    let shown: HashSet<usize> = order.into_iter().take(LISTED_ENTRIES).collect();
    let left_out = droppable.len().saturating_sub(LISTED_ENTRIES);
    let listed = droppable.into_iter().enumerate().filter(|(i, _)| shown.contains(i)).map(|(_, item)| item).collect();
    Listing { listed, left_out }
}

pub fn listing_text(listing: &Listing) -> String {
    let mut out = format!(
        "{LISTING_LEAD} (id · kind · first line · size · after: what a cut there re-bills at the next call). Protected content is not listed: the brief and the spec, a person's messages, the latest state of each file the round changed, and the step you are on. Drop entries with context_edit: their ids and a one-line reason; a step and the results it called for go together.\n"
    );
    if listing.listed.is_empty() {
        out.push_str("Nothing in your context may be dropped yet.\n");
        return out;
    }
    for item in &listing.listed {
        out.push_str(&format!("{} · {} · {} · {} tokens · after: {}\n", item.id, item.kind.label(item.results), item.first_line, item.tokens, item.after));
    }
    if listing.left_out > 0 {
        out.push_str(&format!("… and {} smaller {} not listed\n", listing.left_out, if listing.left_out == 1 { "entry" } else { "entries" }));
    }
    out
}

pub fn schema() -> Tool {
    Tool {
        name: "context_edit".into(),
        description: "Trim your own context. Call it with no ids to be listed, up to the 40 largest, the entries you may drop: tool results with the step that called for them, your text-only steps, and job exits. One per line: id · kind · first line · size in tokens · after (the tokens a cut there re-bills at the next call). Call it with their ids and a one-line reason to drop them from your context from your next call on, everything else in order; the transcript keeps every message and the drop is on it. A drop is final for the round. Never listed and never dropped: the brief and the spec, a person's messages, the latest state of each file the round changed, and the step you are on.".into(),
        parameters: Schema::new(json!({
            "type": "object",
            "properties": {
                "ids": { "type": "array", "items": { "type": "string" }, "description": "The entry ids to drop, as context_edit with no ids lists them. A step and the tool results it called for are dropped together." },
                "reason": { "type": "string", "description": "One line of why, kept in the transcript with the ids." }
            },
            "additionalProperties": false
        })),
        constrained_sampling: None,
    }
}

pub struct ContextEditTool {
    state: Arc<TrimState>,
    schema: Tool,
}

impl ContextEditTool {
    pub(super) fn new(state: &Arc<TrimState>) -> Self {
        Self { state: Arc::clone(state), schema: schema() }
    }
}

fn answer(text: String, details: Value) -> AgentToolResult {
    AgentToolResult { content: vec![TextContentOrImage::text(text)], details, usage: None, added_tool_names: vec![], terminate: false }
}

fn refused(text: String) -> AgentToolResult {
    answer(format!("context_edit refused: {text}"), json!({ "refused": true }))
}

fn one_line(text: &str) -> String {
    text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("").to_owned()
}

#[async_trait]
impl AgentTool for ContextEditTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }

    fn label(&self) -> &str {
        "context_edit"
    }

    fn execution_mode(&self) -> ToolExecutionMode {
        ToolExecutionMode::Sequential
    }

    async fn execute(&self, _tool_call_id: &str, params: Value, _signal: CancellationToken, _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>) -> Result<AgentToolResult, AgentError> {
        self.state.curate();
        let Some(record) = self.state.record().await else {
            return Err(AgentError::Tool("context_edit: the context is not open yet".to_owned()));
        };
        let ids: Vec<String> = params
            .get("ids")
            .and_then(Value::as_array)
            .map(|ids| ids.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default();
        let view = self.state.project(&record, record.messages.iter().map(|(_, message)| message.clone()).collect());
        let stubbed = self.state.stubbed.lock().unwrap().clone();
        let messages = replay(view.messages, &stubbed, &view.exits);
        let layout = layout_of(&messages, &view.ids, &record);
        if ids.is_empty() {
            let listing = listing_of(&layout);
            return Ok(answer(listing_text(&listing), json!({ "listing": true, "listed": listing.listed.iter().map(|item| item.id.clone()).collect::<Vec<_>>(), "left_out": listing.left_out })));
        }
        let reason = one_line(params.get("reason").and_then(Value::as_str).unwrap_or(""));
        if reason.is_empty() {
            return Ok(refused("context_edit with ids needs a one-line reason, so the transcript says what the drop was for; nothing was dropped".to_owned()));
        }
        let dropped = self.state.dropped();
        let mut named: Vec<Item> = Vec::new();
        let mut earlier: Vec<String> = Vec::new();
        let mut refusals: Vec<String> = Vec::new();
        for id in ids.iter().map(|id| id.trim()).filter(|id| !id.is_empty()) {
            if dropped.contains(id) {
                earlier.push(format!("`{id}`"));
                continue;
            }
            match layout.items.iter().find(|item| item.ids.iter().any(|member| member == id)) {
                None => refusals.push(format!("`{id}` is not an entry you may drop: it is not in this context's listing (call context_edit with no ids to see it)")),
                Some(item) => match &item.kept {
                    Some(why) => refusals.push(format!("`{id}` cannot be dropped: {why}")),
                    None => {
                        if named.iter().all(|other| other.id != item.id) {
                            named.push(item.clone());
                        }
                    }
                },
            }
        }
        if !refusals.is_empty() {
            return Ok(refused(format!("{}; nothing was dropped", refusals.join("; "))));
        }
        let again = if earlier.is_empty() { String::new() } else { format!(" {} was dropped earlier in this round, and a drop is final.", earlier.join(", ")) };
        if named.is_empty() {
            return Ok(answer(format!("Nothing to drop.{}", again), json!({ "dropped": [] })));
        }
        let before = estimate_of(self.state.system_tokens, &messages);
        let saved: usize = named.iter().map(|item| item.tokens).sum();
        let ids: Vec<String> = named.iter().flat_map(|item| item.ids.iter().cloned()).collect();
        let trim = Trim {
            ground: Ground::SelfTrim,
            before,
            after: before.saturating_sub(saved),
            superseded: Default::default(),
            old: Default::default(),
            quotations: Default::default(),
            short: false,
            stubs: Vec::new(),
            ids: ids.clone(),
            reason: reason.clone(),
        };
        self.state.dropped.lock().unwrap().extend(ids.iter().cloned());
        self.state.trims.lock().unwrap().record(trim.clone());
        let session = self.state.session.lock().unwrap().clone();
        if let Some(session) = session {
            if let Err(e) = session.append_custom_entry(TRIM_ENTRY_TYPE, Some(trim.data())).await {
                eprintln!("[agent] cannot record the context_edit drop in the transcript: {e}");
            }
        }
        let what = named
            .iter()
            .map(|item| {
                let text = one_line(&text_of_message(&messages[item.at + usize::from(item.results > 0)])).chars().take(60).collect::<String>();
                format!("`{}` ({}{})", item.id, item.kind.label(item.results), if text.is_empty() { String::new() } else { format!(": {text}") })
            })
            .collect::<Vec<_>>()
            .join(", ");
        Ok(answer(
            format!(
                "Dropped {} from your context from your next call on ({} → {}): {what}. The transcript keeps every message; the drop is on it with your reason.{}",
                match named.len() {
                    1 => "1 entry".to_owned(),
                    n => format!("{n} entries"),
                },
                crate::history::tokens_short(trim.before),
                crate::history::tokens_short(trim.after),
                again
            ),
            json!({ "dropped": named.iter().map(|item| item.id.clone()).collect::<Vec<_>>(), "entries": ids, "before": trim.before, "after": trim.after, "reason": reason }),
        ))
    }
}

#[cfg(test)]
mod tests;
