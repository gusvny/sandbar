#![allow(unreachable_pub)]
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use rpi_agent::{AgentMessage, AgentTool};
use rpi_ai::types::{Content, ToolResultMessage, UserContent, UserMessage};
use rpi_harness::session::session::Session as HarnessSession;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::history::estimate_tokens;

mod edit;
pub use edit::{BRIEF_KEPT, FIRST_LINE_CHARS, LISTED_ENTRIES, LISTING_LEAD, PERSON_KEPT, STEP_KEPT, ContextEditTool, Item, Kind, Layout, Listing, Record, first_line, ids_of, layout_of, listing_of, listing_text, record_of, record_of_session, schema as context_edit_schema};

pub const TRIM_ENTRY_TYPE: &str = "sandbar.trim";

pub const CACHED_TOKEN_COST: (u64, u64) = (1, 4);

pub const DEAD_WEIGHT: (u64, u64) = (1, 2);

pub const OLD_CALLS: usize = 10;

pub const TRIM_TARGET: (u64, u64) = (60, 100);

pub const NEXT_TOOL_RESULTS_TOKENS: u64 = 12_000;

pub const QUOTE_LINES: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ground {
    Cap,
    DeadWeight,
    SelfTrim,
}

impl Ground {
    pub fn as_str(self) -> &'static str {
        match self {
            Ground::Cap => "cap",
            Ground::DeadWeight => "dead weight",
            Ground::SelfTrim => "self",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Ground::Cap => "cap",
            Ground::DeadWeight => "dead_weight",
            Ground::SelfTrim => "self",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Category {
    pub bodies: usize,
    pub tokens: usize,
}

impl Category {
    fn add(&mut self, tokens: usize) {
        self.bodies += 1;
        self.tokens += tokens;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trim {
    pub ground: Ground,
    pub before: usize,
    pub after: usize,
    pub superseded: Category,
    pub old: Category,
    pub quotations: Category,
    pub short: bool,
    pub stubs: Vec<String>,
    pub ids: Vec<String>,
    pub reason: String,
}

impl Trim {
    pub fn of(data: Option<&Value>) -> Option<Self> {
        let data = data?;
        let ground = match data.get("ground").and_then(Value::as_str)? {
            "cap" => Ground::Cap,
            "dead_weight" => Ground::DeadWeight,
            "self" => Ground::SelfTrim,
            _ => return None,
        };
        let category = |key: &str| Category {
            bodies: data.get(key).and_then(|d| d.get("bodies")).and_then(Value::as_u64).unwrap_or(0) as usize,
            tokens: data.get(key).and_then(|d| d.get("tokens")).and_then(Value::as_u64).unwrap_or(0) as usize,
        };
        Some(Self {
            ground,
            before: data.get("before").and_then(Value::as_u64)? as usize,
            after: data.get("after").and_then(Value::as_u64)? as usize,
            superseded: category("superseded"),
            old: category("old"),
            quotations: category("quotations"),
            short: data.get("short").and_then(Value::as_bool).unwrap_or(false),
            stubs: data.get("stubs").and_then(Value::as_array).map(|ids| ids.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default(),
            ids: data.get("ids").and_then(Value::as_array).map(|ids| ids.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default(),
            reason: data.get("reason").and_then(Value::as_str).unwrap_or("").to_owned(),
        })
    }

    pub fn data(&self) -> Value {
        let category = |c: &Category| json!({ "bodies": c.bodies, "tokens": c.tokens });
        let mut data = json!({
            "ground": self.ground.key(),
            "before": self.before,
            "after": self.after,
            "superseded": category(&self.superseded),
            "old": category(&self.old),
            "quotations": category(&self.quotations),
            "short": self.short,
            "stubs": self.stubs,
        });
        if self.ground == Ground::SelfTrim {
            data["ids"] = json!(self.ids);
            data["reason"] = json!(self.reason);
        }
        data
    }

    pub fn line(&self) -> String {
        if self.ground == Ground::SelfTrim {
            let entries = match self.ids.len() {
                1 => "1 entry".to_owned(),
                n => format!("{n} entries"),
            };
            return format!(
                "context trimmed by the model: {} → {}; {entries} dropped ({}) — {}",
                crate::history::tokens_short(self.before),
                crate::history::tokens_short(self.after),
                self.ids.join(", "),
                self.reason
            );
        }
        let short = if self.short { "; the three categories could not reach 60%, so it stopped there and took nothing protected" } else { "" };
        format!(
            "context trimmed on {}: {} → {}; superseded bodies {} ({}), old bodies {} ({}), quotations {} ({}){short}",
            self.ground.as_str(),
            crate::history::tokens_short(self.before),
            crate::history::tokens_short(self.after),
            self.superseded.bodies,
            crate::history::tokens_short(self.superseded.tokens),
            self.old.bodies,
            crate::history::tokens_short(self.old.tokens),
            self.quotations.bodies,
            crate::history::tokens_short(self.quotations.tokens),
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub messages: Vec<AgentMessage>,
    pub estimate: usize,
    pub trim: Option<Trim>,
}

pub type Exits = BTreeMap<usize, (String, String)>;

pub const EXIT_KEY: &str = "job:";

pub fn primary_argument(name: &str, arguments: &Value) -> Option<String> {
    let key = match name {
        "bash" => "command",
        "read" | "write" | "edit" => "path",
        "context_edit" => {
            return (!arguments.get("ids").and_then(Value::as_array).is_some_and(|ids| !ids.is_empty())).then(|| LISTING_ARGUMENT.to_owned());
        }
        _ => return None,
    };
    arguments.as_object()?.get(key).and_then(Value::as_str).map(str::to_owned)
}

pub const LISTING_ARGUMENT: &str = "the listing";

fn writes(name: &str) -> bool {
    matches!(name, "write" | "edit")
}

pub fn stub(text: &str) -> String {
    let first: String = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("").chars().take(200).collect();
    format!("[tool result trimmed: {first} · originally {} tokens]", estimate_tokens(text))
}

pub fn is_stub(text: &str) -> bool {
    text.starts_with("[tool result trimmed: ")
}

fn text_of(content: &[Content]) -> String {
    Content::text_only(content, "\n")
}

fn with_text(result: &ToolResultMessage, text: String) -> ToolResultMessage {
    let mut out = ToolResultMessage { content: Vec::with_capacity(result.content.len()), ..result.clone() };
    if !text.is_empty() {
        out.content.push(Content::text(text));
    }
    out.content.extend(result.content.iter().filter(|content| matches!(content, Content::Image(_))).cloned());
    out
}

#[derive(Debug, Clone)]
struct Body {
    id: String,
    name: String,
    argument: Option<String>,
    call: usize,
    text: String,
    at: usize,
}

fn bodies_of(messages: &[AgentMessage], exits: &Exits) -> Vec<Body> {
    let mut calls: HashMap<&str, (String, Option<String>, usize)> = HashMap::new();
    let mut call = 0usize;
    for message in messages {
        if let AgentMessage::Assistant(assistant) = message {
            call += 1;
            for content in &assistant.content {
                if let Content::ToolCall(tool) = content {
                    calls.insert(tool.id.as_str(), (tool.name.clone(), primary_argument(&tool.name, &tool.arguments), call));
                }
            }
        }
    }
    let mut call = 0usize;
    messages
        .iter()
        .enumerate()
        .filter_map(|(at, message)| {
            if matches!(message, AgentMessage::Assistant(_)) {
                call += 1;
            }
            match message {
                AgentMessage::ToolResult(result) => {
                    let (name, argument, call) = calls.get(result.tool_call_id.as_str())?;
                    Some(Body { id: result.tool_call_id.as_str().to_owned(), name: name.clone(), argument: argument.clone(), call: *call, text: text_of(&result.content), at })
                }
                AgentMessage::User(user) => {
                    let (id, command) = exits.get(&at)?;
                    Some(Body { id: format!("{EXIT_KEY}{id}"), name: "bash".to_owned(), argument: Some(command.clone()), call, text: crate::transcript::text_of_user(&user.content), at })
                }
                _ => None,
            }
        })
        .collect()
}

fn latest_writes(bodies: &[Body]) -> HashSet<String> {
    let mut newest: HashMap<&str, &Body> = HashMap::new();
    for body in bodies.iter().filter(|body| writes(&body.name)) {
        if let Some(argument) = body.argument.as_deref() {
            match newest.get(argument) {
                Some(current) if current.call > body.call => {}
                _ => {
                    newest.insert(argument, body);
                }
            }
        }
    }
    newest.into_values().map(|body| body.id.clone()).collect()
}

fn superseded(body: &Body, bodies: &[Body]) -> bool {
    body.argument.is_some()
        && bodies.iter().any(|later| {
            later.call > body.call
                && later.argument.is_some()
                && later.argument == body.argument
                && (later.name == body.name || (body.name == "read" && writes(&later.name)))
        })
}

fn contains_lines(haystack: &[&str], window: &[&str]) -> bool {
    haystack.windows(window.len()).any(|lines| lines == window)
}

pub fn crosses_cap(estimate: usize, window: u64, max_output_tokens: u64) -> bool {
    let room = max_output_tokens.saturating_add(NEXT_TOOL_RESULTS_TOKENS);
    (estimate as u128).saturating_add(room as u128) > window.max(1) as u128
}

pub fn is_dead_weight(dead: usize, estimate: usize) -> bool {
    (dead as u128).saturating_mul(DEAD_WEIGHT.1 as u128) > (estimate as u128).saturating_mul(DEAD_WEIGHT.0 as u128)
}

pub fn target_of(estimate: usize) -> usize {
    ((estimate as u128).saturating_mul(TRIM_TARGET.0 as u128) / TRIM_TARGET.1 as u128) as usize
}

pub fn estimate_of(system_tokens: usize, messages: &[AgentMessage]) -> usize {
    system_tokens + messages.iter().map(crate::history::message_tokens).sum::<usize>()
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub superseded: Vec<usize>,
    pub old: Vec<usize>,
}

fn plan_of(bodies: &[Body], last_call: usize) -> Plan {
    let latest = latest_writes(bodies);
    let mut plan = Plan::default();
    for (index, body) in bodies.iter().enumerate() {
        if is_stub(&body.text) || latest.contains(&body.id) {
            continue;
        }
        if superseded(body, bodies) {
            plan.superseded.push(index);
        } else if (last_call + 1).saturating_sub(body.call) > OLD_CALLS {
            plan.old.push(index);
        }
    }
    plan
}

fn stub_at(messages: &mut [AgentMessage], body: &Body, replacement: &str) -> usize {
    let given = estimate_tokens(&body.text).saturating_sub(estimate_tokens(replacement));
    match messages.get(body.at) {
        Some(AgentMessage::ToolResult(result)) => messages[body.at] = AgentMessage::ToolResult(Box::new(with_text(result, replacement.to_owned()))),
        Some(AgentMessage::User(user)) => messages[body.at] = AgentMessage::User(UserMessage::new(UserContent::Text(replacement.to_owned()), user.timestamp)),
        _ => return 0,
    }
    given
}

fn reached(after: usize, target: Option<usize>) -> bool {
    target.is_some_and(|target| after <= target)
}

fn take_bodies(messages: &mut [AgentMessage], bodies: &[Body], indexes: &[usize], after: &mut usize, target: Option<usize>, taken: &mut HashSet<String>) -> Category {
    let mut category = Category::default();
    for index in indexes {
        if reached(*after, target) {
            break;
        }
        let body = &bodies[*index];
        let replacement = stub(&body.text);
        let Some(given) = estimate_tokens(&body.text).checked_sub(estimate_tokens(&replacement)).filter(|given| *given > 0) else { continue };
        stub_at(messages, body, &replacement);
        *after = after.saturating_sub(given);
        category.add(given);
        taken.insert(body.id.clone());
    }
    category
}

const QUOTATION_STUB: &str = "[quotation trimmed]";

fn take_quotations(messages: &mut [AgentMessage], read: &[Vec<&str>], after: &mut usize, target: Option<usize>) -> Category {
    let mut category = Category::default();
    for message in messages.iter_mut() {
        if reached(*after, target) {
            break;
        }
        let AgentMessage::Assistant(assistant) = message else { continue };
        let mut content = assistant.content.clone();
        let mut given = 0usize;
        let mut blocks = 0usize;
        for block in content.iter_mut() {
            let Content::Text(text) = block else { continue };
            let lines: Vec<&str> = text.text.split('\n').collect();
            let mut new = String::new();
            let mut at = 0usize;
            let mut start = 0usize;
            while start + QUOTE_LINES <= lines.len() {
                let window = &lines[start..start + QUOTE_LINES];
                if !read.iter().any(|hay| contains_lines(hay, window)) {
                    start += 1;
                    continue;
                }
                let mut end = start + QUOTE_LINES;
                while end < lines.len() && read.iter().any(|hay| contains_lines(hay, &lines[start..=end])) {
                    end += 1;
                }
                let quoted = lines[start..end].join("\n");
                let saved = estimate_tokens(&quoted).saturating_sub(estimate_tokens(QUOTATION_STUB));
                if given > 0 && reached(after.saturating_sub(given), target) {
                    break;
                }
                new.push_str(&lines[at..start].join("\n"));
                if at < start {
                    new.push('\n');
                }
                new.push_str(QUOTATION_STUB);
                given += saved;
                blocks += 1;
                at = end;
                start = end;
            }
            if at == 0 {
                continue;
            }
            if at < lines.len() {
                new.push('\n');
                new.push_str(&lines[at..].join("\n"));
            }
            text.text = new;
        }
        if blocks > 0 {
            let mut new = (**assistant).clone();
            new.content = content;
            *message = AgentMessage::Assistant(Box::new(new));
            *after = after.saturating_sub(given);
            category.bodies += blocks;
            category.tokens += given;
        }
    }
    category
}

fn stub_smaller(text: &str) -> Option<String> {
    if is_stub(text) {
        return None;
    }
    let replacement = stub(text);
    (estimate_tokens(&replacement) < estimate_tokens(text)).then_some(replacement)
}

fn replay(mut messages: Vec<AgentMessage>, stubbed: &HashSet<String>, exits: &Exits) -> Vec<AgentMessage> {
    if stubbed.is_empty() {
        return messages;
    }
    for (at, message) in messages.iter_mut().enumerate() {
        let key = match message {
            AgentMessage::ToolResult(result) => result.tool_call_id.clone(),
            AgentMessage::User(_) => match exits.get(&at) {
                Some((id, _)) => format!("{EXIT_KEY}{id}"),
                None => continue,
            },
            _ => continue,
        };
        if !stubbed.contains(&key) {
            continue;
        }
        match message {
            AgentMessage::ToolResult(result) => {
                if let Some(replacement) = stub_smaller(&text_of(&result.content)) {
                    *message = AgentMessage::ToolResult(Box::new(with_text(result, replacement)));
                }
            }
            AgentMessage::User(user) => {
                if let Some(replacement) = stub_smaller(&crate::transcript::text_of_user(&user.content)) {
                    *message = AgentMessage::User(UserMessage::new(UserContent::Text(replacement), user.timestamp));
                }
            }
            _ => {}
        }
    }
    messages
}

fn take_all(messages: &mut [AgentMessage], bodies: &[Body], indexes: &[usize], taken: &mut HashSet<String>) -> Category {
    let mut after = 0;
    take_bodies(messages, bodies, indexes, &mut after, None, taken)
}

fn take_all_quotations(messages: &mut [AgentMessage], read: &[Vec<&str>]) -> Category {
    let mut after = 0;
    take_quotations(messages, read, &mut after, None)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stubs {
    pub superseded: Category,
    pub old: Category,
    pub quotations: Category,
    pub superseded_ids: Vec<String>,
    pub old_ids: Vec<String>,
    pub ids: Vec<String>,
}

impl Stubs {
    pub fn count(&self) -> usize {
        self.superseded.bodies + self.old.bodies + self.quotations.bodies
    }

    pub fn retained(&self, keep: impl Fn(&str) -> bool) -> Self {
        let body = |ids: &[String], category: &Category| {
            let mut kept = Category::default();
            let kept_ids: Vec<String> = ids.iter().filter(|id| keep(id)).cloned().collect();
            kept.bodies = kept_ids.len();
            if kept_ids.len() < ids.len() {
                kept.tokens = 0;
            } else {
                kept.tokens = category.tokens;
            }
            (kept, kept_ids)
        };
        let (superseded, superseded_ids) = body(&self.superseded_ids, &self.superseded);
        let (old, old_ids) = body(&self.old_ids, &self.old);
        let ids = superseded_ids.iter().chain(&old_ids).cloned().collect();
        Self { superseded, old, quotations: self.quotations.clone(), superseded_ids, old_ids, ids }
    }
}

pub fn stub_through(mut messages: Vec<AgentMessage>) -> (Vec<AgentMessage>, Stubs) {
    let bodies = bodies_of(&messages, &Exits::default());
    let last_call = messages.iter().filter(|message| matches!(message, AgentMessage::Assistant(_))).count();
    let plan = plan_of(&bodies, last_call);
    let mut taken = HashSet::new();
    let superseded = take_all(&mut messages, &bodies, &plan.superseded, &mut taken);
    let old = take_all(&mut messages, &bodies, &plan.old, &mut taken);
    let read: Vec<Vec<&str>> = bodies.iter().filter(|body| body.name == "read" && !is_stub(&body.text)).map(|body| body.text.lines().collect()).collect();
    let quotations = take_all_quotations(&mut messages, &read);
    let superseded_ids: Vec<String> = plan.superseded.iter().map(|&i| bodies[i].id.clone()).collect();
    let old_ids: Vec<String> = plan.old.iter().map(|&i| bodies[i].id.clone()).collect();
    let ids = superseded_ids.iter().chain(&old_ids).cloned().collect();
    (messages, Stubs { superseded, old, quotations, superseded_ids, old_ids, ids })
}

pub fn before_call(system_tokens: usize, messages: Vec<AgentMessage>, stubbed: &HashSet<String>, window: u64, max_output_tokens: u64) -> Outcome {
    before_call_with(system_tokens, messages, stubbed, window, max_output_tokens, &Exits::default())
}

pub fn before_call_with(system_tokens: usize, mut messages: Vec<AgentMessage>, stubbed: &HashSet<String>, window: u64, max_output_tokens: u64, exits: &Exits) -> Outcome {
    messages = replay(messages, stubbed, exits);
    let before = estimate_of(system_tokens, &messages);
    let bodies = bodies_of(&messages, exits);
    let last_call = messages.iter().filter(|message| matches!(message, AgentMessage::Assistant(_))).count();
    let plan = plan_of(&bodies, last_call);
    let dead: usize = plan.superseded.iter().chain(&plan.old).map(|index| estimate_tokens(&bodies[*index].text)).sum();
    let ground = if crosses_cap(before, window, max_output_tokens) {
        Ground::Cap
    } else if is_dead_weight(dead, before) {
        Ground::DeadWeight
    } else {
        return Outcome { messages, estimate: before, trim: None };
    };
    let target = target_of(before);
    let mut messages = messages;
    let mut after = before;
    let mut taken = stubbed.clone();
    let superseded = take_bodies(&mut messages, &bodies, &plan.superseded, &mut after, Some(target), &mut taken);
    let old = take_bodies(&mut messages, &bodies, &plan.old, &mut after, Some(target), &mut taken);
    let read: Vec<Vec<&str>> = bodies.iter().filter(|body| body.name == "read" && !is_stub(&body.text)).map(|body| body.text.lines().collect()).collect();
    let quotations = take_quotations(&mut messages, &read, &mut after, Some(target));
    let after = estimate_of(system_tokens, &messages);
    Outcome {
        messages,
        estimate: after,
        trim: Some(Trim { ground, before, after, superseded, old, quotations, short: after > target_of(before), stubs: taken.into_iter().collect(), ids: Vec::new(), reason: String::new() }),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Trims {
    pub ran: Vec<Trim>,
}

impl Trims {
    pub fn record(&mut self, trim: Trim) {
        self.ran.push(trim);
    }

    pub fn count(&self) -> usize {
        self.ran.len()
    }

    pub fn grounds(&self) -> Vec<&'static str> {
        let mut grounds: Vec<&'static str> = Vec::new();
        for ground in [Ground::Cap, Ground::DeadWeight, Ground::SelfTrim] {
            if self.ran.iter().any(|trim| trim.ground == ground) {
                grounds.push(ground.as_str());
            }
        }
        grounds
    }

    pub fn report(&self) -> Value {
        json!({ "count": self.count(), "grounds": self.grounds() })
    }
}

pub struct View {
    pub messages: Vec<AgentMessage>,
    pub ids: Vec<String>,
    pub exits: Exits,
}

pub struct TrimState {
    system_tokens: usize,
    window: u64,
    max_output_tokens: u64,
    session: StdMutex<Option<HarnessSession>>,
    stubbed: StdMutex<HashSet<String>>,
    trims: StdMutex<Trims>,
    dropped: StdMutex<HashSet<String>>,
    curated: AtomicBool,
}

impl TrimState {
    pub fn new(system_tokens: usize, window: u64, max_output_tokens: u64) -> Arc<Self> {
        Arc::new(Self {
            system_tokens,
            window,
            max_output_tokens,
            session: StdMutex::new(None),
            stubbed: StdMutex::new(HashSet::new()),
            trims: StdMutex::new(Trims::default()),
            dropped: StdMutex::new(HashSet::new()),
            curated: AtomicBool::new(false),
        })
    }

    pub fn set_session(&self, session: &HarnessSession) {
        *self.session.lock().unwrap() = Some(session.clone());
    }

    pub fn report(&self) -> Value {
        self.trims.lock().unwrap().report()
    }

    pub fn context_edit(self: &Arc<Self>) -> Arc<dyn AgentTool> {
        Arc::new(ContextEditTool::new(self))
    }

    pub fn dropped(&self) -> HashSet<String> {
        self.dropped.lock().unwrap().clone()
    }

    pub(super) fn curate(&self) {
        self.curated.store(true, Ordering::Release);
    }

    fn is_curated(&self) -> bool {
        self.curated.load(Ordering::Acquire)
    }

    async fn record(&self) -> Option<Record> {
        let session = self.session.lock().unwrap().clone()?;
        match record_of_session(&session).await {
            Ok(record) => Some(record),
            Err(e) => {
                eprintln!("[agent] cannot read the transcript to trim the context: {e}");
                None
            }
        }
    }

    fn project(&self, record: &Record, messages: Vec<AgentMessage>) -> View {
        let dropped = self.dropped();
        let ids = ids_of(record, &messages);
        let mut kept = Vec::with_capacity(messages.len());
        let mut kept_ids = Vec::with_capacity(messages.len());
        let mut exits = Exits::default();
        for (message, id) in messages.into_iter().zip(ids.iter()) {
            if dropped.contains(id) {
                continue;
            }
            if let Some(command) = record.exits.get(id) {
                exits.insert(kept.len(), (id.clone(), command.clone()));
            }
            kept.push(message);
            kept_ids.push(id.clone());
        }
        View { messages: kept, ids: kept_ids, exits }
    }

    pub fn hook(self: &Arc<Self>) -> rpi_agent::hooks::TransformContext {
        let state = Arc::clone(self);
        Arc::new(move |messages: Vec<AgentMessage>, _signal: CancellationToken| {
            let state = Arc::clone(&state);
            Box::pin(async move { state.before(messages).await.messages }) as std::pin::Pin<Box<dyn std::future::Future<Output = Vec<AgentMessage>> + Send>>
        })
    }

    async fn before(&self, messages: Vec<AgentMessage>) -> Outcome {
        let stubbed = self.stubbed.lock().unwrap().clone();
        let record = if self.is_curated() { self.record().await } else { None };
        let view = match record {
            Some(record) => self.project(&record, messages),
            None => View { messages, ids: Vec::new(), exits: Exits::default() },
        };
        let out = before_call_with(self.system_tokens, view.messages, &stubbed, self.window, self.max_output_tokens, &view.exits);
        let Some(trim) = out.trim.clone() else { return out };
        *self.stubbed.lock().unwrap() = trim.stubs.iter().cloned().collect();
        self.trims.lock().unwrap().record(trim.clone());
        let session = self.session.lock().unwrap().clone();
        if let Some(session) = session {
            if let Err(e) = session.append_custom_entry(TRIM_ENTRY_TYPE, Some(trim.data())).await {
                eprintln!("[agent] cannot record a context trim in the transcript: {e}");
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rpi_ai::types::{Api, AssistantMessage, StopReason, ToolCall, ToolCallType, ToolResultMessage, UserContent, UserMessage};

    fn user(text: &str) -> AgentMessage {
        AgentMessage::User(UserMessage::new(UserContent::Text(text.into()), 0))
    }

    fn call(id: &str, name: &str, arguments: Value) -> AgentMessage {
        let mut message = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "glm-5.4", 0);
        message.content = vec![Content::ToolCall(ToolCall { id: id.into(), kind: ToolCallType, name: name.into(), arguments, thought_signature: None, namespace: None, recorded: None })];
        message.stop_reason = StopReason::ToolUse;
        AgentMessage::Assistant(Box::new(message))
    }

    fn result(id: &str, name: &str, text: &str) -> AgentMessage {
        AgentMessage::ToolResult(Box::new(ToolResultMessage {
            role: rpi_ai::types::ToolResultRole,
            tool_call_id: id.into(),
            tool_name: name.into(),
            content: vec![Content::text(text)],
            details: None,
            usage: None,
            added_tool_names: Vec::new(),
            is_error: false,
            timestamp: 0,
        }))
    }

    fn step(id: &str, name: &str, arguments: Value, text: &str) -> Vec<AgentMessage> {
        vec![call(id, name, arguments), result(id, name, text)]
    }

    fn file(n: usize) -> String {
        (0..n).map(|i| format!("line {i} of the file")).collect::<Vec<_>>().join("\n")
    }

    fn text_of(message: &AgentMessage) -> String {
        match message {
            AgentMessage::Assistant(a) => Content::text_only(&a.content, "\n"),
            AgentMessage::ToolResult(r) => Content::text_only(&r.content, "\n"),
            AgentMessage::User(u) => match &u.content { UserContent::Text(t) => t.clone(), UserContent::Blocks(b) => Content::text_only(b, "\n") },
            _ => String::new(),
        }
    }

    fn judge(messages: Vec<AgentMessage>, window: u64, output: u64) -> Outcome {
        before_call(10, messages, &HashSet::new(), window, output)
    }

    fn run(messages: Vec<AgentMessage>, window: u64, output: u64) -> (Outcome, Outcome) {
        let first = judge(messages, window, output);
        let stubbed = first.trim.as_ref().map(|t| t.stubs.iter().cloned().collect()).unwrap_or_default();
        let next = before_call(10, first.messages.clone(), &stubbed, window, output);
        (first, next)
    }

    const BIG: u64 = 1_000_000;
    const OUTPUT: u64 = 384_000;

    #[test]
    fn a_cached_token_costs_a_quarter_and_the_grounds_are_the_rules_numbers() {
        assert_eq!(CACHED_TOKEN_COST, (1, 4));
        assert_eq!((OLD_CALLS, NEXT_TOOL_RESULTS_TOKENS, QUOTE_LINES), (10, 12_000, 20));
        assert!(!is_dead_weight(50, 100), "half is not more than half");
        assert!(is_dead_weight(51, 100));
        assert_eq!(target_of(1_000), 600);
        assert!(!crosses_cap(604_000, BIG, OUTPUT), "604k of estimate plus the output allowance and the room is exactly the window: not past it");
        assert!(crosses_cap(604_001, BIG, OUTPUT), "one token more crosses it");
        assert_eq!(primary_argument("read", &json!({"path": "a.rs"})), Some("a.rs".into()));
        assert_eq!(primary_argument("bash", &json!({"command": "ls"})), Some("ls".into()));
        assert_eq!(primary_argument("guide", &json!({"topic": "checks"})), None, "a call without a primary argument is never a duplicate");
    }

    #[test]
    fn a_round_that_would_cross_the_models_window_is_trimmed_before_the_call() {
        let mut messages = vec![user(&format!("the brief and the spec {}", "b".repeat(48_000)))];
        for i in 0..30 {
            messages.extend(step(&format!("old-{i}"), "bash", json!({"command": format!("echo {i}")}), &format!("output {i}\n{}", "x".repeat(4_000))));
        }
        messages.extend(step("read-1", "read", json!({"path": "src/a.rs"}), &file(300)));
        messages.extend(step("read-2", "read", json!({"path": "src/a.rs"}), &file(300)));
        let before = messages.clone();
        let window = 50_000u64;
        let output = 4_000u64;
        let (out, next) = run(messages, window, output);
        let trim = out.trim.expect("the cap is crossed");
        assert_eq!(trim.ground, Ground::Cap);
        assert!(crosses_cap(trim.before, window, output), "the estimate plus the room crossed the window: {}", trim.before);
        assert!(out.estimate <= trim.before * 60 / 100, "one trim brings the estimate to at most 60%: {} -> {}", trim.before, out.estimate);
        assert!(!crosses_cap(out.estimate, window, output), "and under the window less the room: {}", out.estimate);
        assert!(trim.line().contains("context trimmed on cap"), "{}", trim.line());
        assert_eq!(Trim::of(Some(&trim.data())), Some(trim.clone()), "the record reads back");
        assert!(messages_differ(&before, &out.messages), "the request changed");
        assert!(next.trim.is_none(), "the next call, with the stubs replayed, is not trimmed again: {:?}", next.trim);
    }

    fn messages_differ(a: &[AgentMessage], b: &[AgentMessage]) -> bool {
        a.iter().zip(b).any(|(x, y)| text_of(x) != text_of(y))
    }

    #[test]
    fn a_round_with_more_dead_weight_than_half_is_trimmed_once_and_the_next_call_is_not() {
        let mut messages = vec![user(&format!("the brief and the spec {}", "b".repeat(40_000)))];
        for i in 0..6 {
            messages.extend(step(&format!("same-{i}"), "bash", json!({"command": "cat notes"}), &format!("notes\n{}", "n".repeat(16_000))));
        }
        messages.extend(step("fresh", "bash", json!({"command": "ls"}), "one file"));
        let (out, next) = run(messages, BIG, OUTPUT);
        let trim = out.trim.expect("five superseded bodies are more than half");
        assert_eq!(trim.ground, Ground::DeadWeight);
        assert!(trim.superseded.bodies >= 1 && trim.superseded.bodies <= 5, "the earlier runs of the same command go first, until 60% is reached: {}", trim.line());
        assert_eq!(trim.old.bodies + trim.quotations.bodies, 0, "they were enough");
        assert!(out.estimate <= trim.before * 60 / 100, "{} -> {}", trim.before, out.estimate);
        assert!(next.trim.is_none(), "the very next call is not trimmed: {:?}", next.trim);
        assert_eq!(next.messages, out.messages, "and sends what the trim left");
    }

    #[test]
    fn a_trim_takes_superseded_bodies_first_and_never_a_decision_or_the_latest_state() {
        let brief = format!("The brief, the spec and the hand-over notes of the previous round. {}", "b".repeat(400_000));
        let decision = "I will read a.rs, then change it: the bug is in its second line.";
        let mut messages = vec![user(&brief)];
        for i in 0..25 {
            let output = if i < 10 { format!("output {i}\n{}", "o".repeat(24_000)) } else { "ok".to_owned() };
            messages.extend(step(&format!("echo-{i}"), "bash", json!({"command": format!("echo {i}")}), &output));
        }
        let read_at = messages.len() + 1;
        let big_file = (0..400).map(|i| format!("line {i}: {}", "f".repeat(200))).collect::<Vec<_>>().join("\n");
        messages.push(call("r1", "read", json!({"path": "src/a.rs"})));
        messages.push(result("r1", "read", &(0..800).map(|i| format!("line {i}: {}", "f".repeat(200))).collect::<Vec<_>>().join("\n")));
        messages.extend(step("w1", "edit", json!({"path": "src/a.rs", "edits": [{"oldText": "line 1", "newText": "LINE 1"}]}), "edited src/a.rs"));
        let decision_at = messages.len();
        messages.push(AgentMessage::Assistant(Box::new({
            let mut m = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "glm-5.4", 0);
            m.content = vec![Content::text(format!("{decision}\n\nThe file, for reference:\n{}", big_file.lines().cycle().take(1200).collect::<Vec<_>>().join("\n")))];
            m.stop_reason = StopReason::Stop;
            m
        })));
        messages.push(call("c-decision", "bash", json!({"command": "cargo test"})));
        messages.push(result("c-decision", "bash", &format!("test result: ok\n{}", "t".repeat(8_000))));
        let latest_at = messages.len() + 3;
        messages.extend(step("w2", "write", json!({"path": "src/b.rs", "content": "new"}), &file(200)));
        messages.extend(step("w3", "write", json!({"path": "src/b.rs", "content": "newer"}), "wrote src/b.rs"));
        let before: Vec<String> = messages.iter().map(text_of).collect();
        let out = judge(messages, 240_000, 1_000);
        let trim = out.trim.expect("the cap is crossed");
        assert_eq!(trim.ground, Ground::Cap);
        assert_eq!(trim.superseded.bodies, 2, "the first read of a.rs (superseded by the edit) and the first write of b.rs (superseded by the second): {}", trim.line());
        assert_eq!(trim.old.bodies, 10, "the ten big echoes more than 10 calls back from the one about to be made; the small ones among the last ten stay, a stub being larger than they are: {}", trim.line());
        assert!(trim.quotations.bodies >= 1, "then the lines of a.rs quoted in the decision: {}", trim.line());
        assert!(out.estimate <= trim.before * 60 / 100 && !crosses_cap(out.estimate, 240_000, 1_000), "{} -> {}", trim.before, out.estimate);
        let after: Vec<String> = out.messages.iter().map(text_of).collect();
        assert_eq!((after[0].as_str(), after[latest_at].as_str()), (before[0].as_str(), before[latest_at].as_str()), "the brief and the latest state stay byte-identical");
        assert!(after[decision_at].starts_with(decision), "the decision with its reason stays");
        assert!(after[decision_at].contains(QUOTATION_STUB) && after[decision_at].len() < before[decision_at].len(), "part of its quotation went and the decision stays: {} vs {}", after[decision_at].len(), before[decision_at].len());
        let stubs: Vec<usize> = after.iter().zip(&before).enumerate().filter(|(_, (a, b))| a != b).map(|(i, _)| i).collect();
        assert!(stubs.contains(&read_at), "the superseded read went");
        assert!(stubs.contains(&(latest_at - 2)), "the superseded first write of b.rs went");
        assert!(stubs.iter().filter(|&&i| i < read_at).all(|&i| before[i].starts_with("output") || before[i] == "ok"), "the echoes that went are the old ones: {stubs:?}");
        assert_eq!(stubs.iter().filter(|&&i| i < read_at).count(), 10, "ten old echoes: {stubs:?}");
        assert!(stubs.contains(&decision_at), "the quotation went");
        assert!(!stubs.contains(&(latest_at - 1)) && !stubs.contains(&(decision_at + 2)), "the latest state and the decision's own tool result stay: {stubs:?}");
        assert_eq!(stubs.len(), 13, "nothing else moved: {stubs:?}");
        for &i in stubs.iter().filter(|&&i| i != decision_at).take(12) {
            let original = &before[i];
            let first: String = original.lines().next().unwrap().chars().take(200).collect();
            assert!(after[i].starts_with(&format!("[tool result trimmed: {first} · originally {} tokens]", estimate_tokens(original))), "a stub carries its first line and its size: {}", after[i]);
        }
    }

    #[test]
    fn a_trim_never_takes_the_newest_write_of_a_changed_file_however_old_it_is() {
        let mut messages = vec![user("the brief and the spec")];
        messages.extend(step("w-old", "write", json!({"path": "src/b.rs", "content": "new"}), &format!("wrote src/b.rs\n{}", "w".repeat(80_000))));
        for i in 0..30 {
            messages.extend(step(&format!("echo-{i}"), "bash", json!({"command": format!("echo {i}")}), "ok"));
        }
        let out = judge(messages.clone(), 20_000, 1_000);
        let trim = out.trim.expect("the cap is crossed by the big write alone");
        assert_eq!(trim.short, true, "nothing may be taken: {}", trim.line());
        assert_eq!((trim.superseded.bodies, trim.old.bodies), (0, 0), "the latest state of b.rs is protected though it is 31 calls old: {}", trim.line());
        assert_eq!(text_of(&out.messages[2]), text_of(&messages[2]), "the write stays byte-identical");
    }

    #[test]
    fn a_trim_stops_at_sixty_percent_and_leaves_the_rest_of_a_category() {
        let mut messages = vec![user("the brief and the spec")];
        for i in 0..6 {
            messages.extend(step(&format!("same-{i}"), "bash", json!({"command": "cat notes"}), &format!("notes\n{}", "n".repeat(16_000))));
        }
        messages.extend(step("fresh", "bash", json!({"command": "ls"}), "one file"));
        let out = judge(messages, 1_000_000_000, 1);
        let trim = out.trim.expect("five superseded bodies are more than half");
        assert!(trim.superseded.bodies < 5, "it stops once the estimate is at 60%, not when the category is empty: {}", trim.line());
        assert!(out.estimate <= trim.before * 60 / 100, "{} -> {}", trim.before, out.estimate);
        let whole = out.messages.iter().filter(|m| matches!(m, AgentMessage::ToolResult(_))).map(text_of).filter(|t| !is_stub(t)).count();
        assert!(whole >= 2, "the bodies after the stop are whole: {whole}");
    }

    #[test]
    fn a_trim_that_cannot_reach_sixty_percent_stops_at_what_it_may_take() {
        let brief = format!("the brief and the spec {}", "b".repeat(120_000));
        let mut messages = vec![user(&brief)];
        for i in 0..3 {
            messages.extend(step(&format!("old-{i}"), "bash", json!({"command": format!("echo {i}")}), &format!("output {i}\n{}", "o".repeat(24_000))));
        }
        for i in 0..21 {
            messages.extend(step(&format!("ls-{i}"), "bash", json!({"command": format!("ls {i}")}), "ok"));
        }
        messages.push(AgentMessage::Assistant(Box::new({
            let mut m = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "glm-5.4", 0);
            m.content = vec![Content::text(format!("A decision, kept whole: the brief says so.\n{}", file(40)))];
            m.stop_reason = StopReason::Stop;
            m
        })));
        let before: Vec<String> = messages.iter().map(text_of).collect();
        let out = judge(messages, 40_000, 1_000);
        let trim = out.trim.expect("the cap is crossed");
        assert_eq!(trim.ground, Ground::Cap);
        assert_eq!(trim.short, true, "the brief alone is above 60%: {}", trim.line());
        assert!(out.estimate > trim.before * 60 / 100);
        assert_eq!((trim.superseded.bodies, trim.old.bodies, trim.quotations.bodies), (0, 3, 0), "the three big bodies more than 10 calls back; the small echoes stay, a stub being larger than they are; the 40 lines quote no tool result: {}", trim.line());
        assert!(out.estimate >= trim.before - trim.old.tokens - 4, "the record's tokens are what went: {} vs {} - {}", out.estimate, trim.before, trim.old.tokens);
        let after: Vec<String> = out.messages.iter().map(text_of).collect();
        assert_eq!(after[0], before[0], "the brief stays byte-identical");
        let stubs: Vec<usize> = after.iter().zip(&before).enumerate().filter(|(_, (a, b))| a != b).map(|(i, _)| i).collect();
        assert_eq!(stubs.len(), 3, "only the three old bodies went: {stubs:?}");
        assert!(trim.line().contains("could not reach 60%"), "{}", trim.line());
        assert_eq!(trim.data()["short"], json!(true));
    }

    #[test]
    fn a_round_under_both_grounds_is_never_trimmed() {
        let messages = vec![user("the brief and the spec")];
        let messages = [messages, step("a", "read", json!({"path": "a.rs"}), &file(30)), step("b", "read", json!({"path": "b.rs"}), &file(30))].concat();
        let before = messages.clone();
        let out = judge(messages, BIG, OUTPUT);
        assert_eq!(out.messages, before, "the request is exactly what it was");
        assert!(out.trim.is_none(), "no record");
        let quoted = vec![
            user("the brief"),
            call("r", "read", json!({"path": "c.rs"})),
            result("r", "read", &file(300)),
            AgentMessage::Assistant(Box::new({
                let mut m = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "glm-5.4", 0);
                m.content = vec![Content::text(format!("Here is the file:\n{}\nthat is all.", file(30)))];
                m.stop_reason = StopReason::Stop;
                m
            })),
            AgentMessage::Assistant(Box::new({
                let mut m = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "glm-5.4", 0);
                m.content = vec![Content::text(format!("Nineteen lines is not a quotation:\n{}", file(19)))];
                m.stop_reason = StopReason::Stop;
                m
            })),
        ];
        let before = quoted.clone();
        let out = judge(quoted, 2_000, 100);
        let trim = out.trim.clone().expect("the cap is crossed");
        assert_eq!(trim.quotations.bodies, 1, "a 30-line quotation is one, 19 lines is not: {}", trim.line());
        assert_eq!(text_of(&out.messages[3]).matches(QUOTATION_STUB).count(), 1);
        assert_eq!(text_of(&out.messages[4]), text_of(&before[4]), "nineteen lines stay");
        assert_eq!(out.messages[0], before[0].clone(), "the brief stays byte-identical");
    }

    #[test]
    fn a_text_block_beside_a_quotation_stays_byte_identical() {
        let body = (0..400).map(|i| format!("line {i}: {}", "f".repeat(200))).collect::<Vec<_>>().join("\n");
        let decision = "THE DECISION: fix it because it is broken.";
        let mut quoted = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "glm-5.4", 0);
        quoted.content = vec![Content::text(format!("Here is the file:\n{}", body.lines().take(60).collect::<Vec<_>>().join("\n"))), Content::text(decision)];
        quoted.stop_reason = StopReason::Stop;
        let messages = vec![user("the brief"), call("r", "read", json!({"path": "c.rs"})), result("r", "read", &body), AgentMessage::Assistant(Box::new(quoted))];
        let out = judge(messages, 2_000, 100);
        let trim = out.trim.expect("the cap is crossed");
        assert_eq!(trim.quotations.bodies, 1, "only the block that quotes the file is a quotation: {}", trim.line());
        let AgentMessage::Assistant(after) = &out.messages[3] else { panic!("the assistant message stays") };
        assert_eq!(after.content.len(), 2, "the two blocks stay two blocks");
        let Content::Text(second) = &after.content[1] else { panic!("the second block is text") };
        assert_eq!(second.text, decision, "a text block without a quotation is not touched");
        let Content::Text(first) = &after.content[0] else { panic!("the first block is text") };
        assert!(first.text.contains(QUOTATION_STUB) && first.text.starts_with("Here is the file:"), "the quotation in the first block went: {}", first.text);
    }

    #[test]
    fn the_report_counts_the_trims_and_names_their_grounds() {
        let mut trims = Trims::default();
        assert_eq!(trims.report(), json!({"count": 0, "grounds": []}));
        let trim = |ground: Ground| Trim { ground, before: 100, after: 50, superseded: Category { bodies: 1, tokens: 50 }, old: Category::default(), quotations: Category::default(), short: false, stubs: Vec::new(), ids: Vec::new(), reason: String::new() };
        trims.record(trim(Ground::DeadWeight));
        trims.record(trim(Ground::Cap));
        trims.record(trim(Ground::DeadWeight));
        assert_eq!(trims.report(), json!({"count": 3, "grounds": ["cap", "dead weight"]}));
        assert!(Trim::of(Some(&json!({"ground": "nope"}))).is_none());
        let self_trim = Trim { ground: Ground::SelfTrim, before: 100, after: 50, superseded: Category::default(), old: Category::default(), quotations: Category::default(), short: false, stubs: Vec::new(), ids: vec!["a".into(), "b".into()], reason: "done with the reads".into() };
        trims.record(self_trim.clone());
        assert_eq!(trims.report(), json!({"count": 4, "grounds": ["cap", "dead weight", "self"]}), "a self trim is counted beside the floor's");
        assert_eq!(Trim::of(Some(&self_trim.data())), Some(self_trim.clone()), "the self record reads back with its ids and reason");
        assert_eq!(self_trim.data()["ground"], json!("self"));
        assert_eq!((self_trim.data()["ids"].clone(), self_trim.data()["reason"].clone()), (json!(["a", "b"]), json!("done with the reads")));
        assert_eq!(self_trim.line(), "context trimmed by the model: 100 → 50; 2 entries dropped (a, b) — done with the reads");
        assert!(trim(Ground::Cap).data().get("ids").is_none(), "the floor's record carries no ids");
    }

    #[test]
    fn a_quotation_is_taken_whole_when_the_target_does_not_bind() {
        let body = (0..400).map(|i| format!("line {i}: {}", "f".repeat(200))).collect::<Vec<_>>().join("\n");
        let quoted = (0..1200).map(|i| format!("line {}: {}", i % 400, "f".repeat(200))).collect::<Vec<_>>().join("\n");
        let messages = vec![
            user(&format!("the brief {}", "b".repeat(600_000))),
            call("r", "read", json!({"path": "c.rs"})),
            result("r", "read", &body),
            AgentMessage::Assistant(Box::new({
                let mut m = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "glm-5.4", 0);
                m.content = vec![Content::text(format!("A decision.\n\nThe file:\n{quoted}\nthat is all."))];
                m.stop_reason = StopReason::Stop;
                m
            })),
        ];
        let out = judge(messages, 200_000, 1_000);
        let trim = out.trim.expect("the cap is crossed");
        let text = text_of(&out.messages[3]);
        assert!(text.ends_with("that is all."), "the text after the quotation stays");
        assert_eq!(text.matches(QUOTATION_STUB).count(), 3, "three cycles, three spans: {text:.200}");
        assert!(trim.quotations.bodies >= 3 && trim.quotations.tokens > 0, "the trim's record names the quotations it took: {:?}", trim.quotations);
    }
}
