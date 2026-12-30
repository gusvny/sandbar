//! A session's history policy: the rolling window the model is given, and the summary of what
//! fell out of it (261204-iS1F).
//!
//! Every model call used to be handed the whole conversation — on the host's long session,
//! 404k tokens per step, tens of seconds each, growing with every turn. A session now carries
//! a policy: the model sees the last `window_tokens` (150k by default) worth of complete
//! turns, plus a compact summary of what fell out, stored as a system entry in the transcript
//! (`sandbar.history`, a custom entry with its own projector). The summary is written by the
//! model once, when the window first overflows, and refreshed once another `refresh_tokens`
//! (50k) has fallen out since.
//!
//! The transcript on disk stays complete: the window is applied to the context the model is
//! given (`AgentHarnessOptions::entry_transforms`), never to the file. The reader, the cost
//! figures and the person's view all still see every message; only the model's context is
//! windowed.
#![allow(unreachable_pub)]
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use rpi_agent::AgentMessage;
use rpi_ai::types::{Content, UserContent, UserMessage};
use rpi_harness::session::context::{ContextEntryTransform, CustomEntryContextMessageProjector};
use rpi_harness::session::jsonl::JsonlSessionStorage;
use rpi_harness::session::memory::SystemClock;
use rpi_harness::session::session::{DefaultIdGenerator, Session as HarnessSession};
use rpi_harness::session::types::{Entry, EntryOrder, EntryQuery};
use serde_json::{Value, json};

use crate::jobs::JOB_ENTRY_TYPE;
use crate::transcript::{CONTEXT_EDIT_ENTRY_TYPE, CONTEXT_ENTRY_TYPE, METER_ENTRY_TYPE, STEER_ENTRY_TYPE, WAKE_ENTRY_TYPE, context_edit_projector, context_projector, meter_projector, transcript_fs, wake_projector};

/// The entry type a session's history summary is stored under. A system entry: the model sees
/// its text as the head of its context, the reader shows it as a quiet row, and the file keeps
/// it with everything else.
pub const HISTORY_ENTRY_TYPE: &str = "sandbar.history";

/// How many tokens of the conversation the model is given by default.
pub const WINDOW_TOKENS: usize = 150_000;

/// How much more must fall out of the window before the summary is written again.
pub const REFRESH_TOKENS: usize = 50_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryPolicy {
    /// The tokens the model's context may carry, newest turns first.
    pub window_tokens: usize,
    /// How many more tokens must fall out before the summary is refreshed.
    pub refresh_tokens: usize,
    pub keep_results: usize,
    pub min_tokens: usize,
    pub context_window: usize,
}

impl Default for HistoryPolicy {
    fn default() -> Self {
        Self {
            window_tokens: WINDOW_TOKENS,
            refresh_tokens: REFRESH_TOKENS,
            keep_results: KEEP_TOOL_RESULTS,
            min_tokens: CONTEXT_EDIT_MIN_TOKENS,
            context_window: 0,
        }
    }
}

impl HistoryPolicy {
    /// The policy a session's stored numbers describe; absent or nonsense values take the
    /// defaults, so a hand-edited row never refuses a turn.
    pub fn of(window: Option<i64>, refresh: Option<i64>) -> Self {
        let window = window.filter(|w| *w > 0).map(|w| w as usize).unwrap_or(WINDOW_TOKENS);
        let refresh = refresh.filter(|r| *r > 0).map(|r| r as usize).unwrap_or(REFRESH_TOKENS);
        Self { window_tokens: window, refresh_tokens: refresh, ..Self::default() }
    }
}

/// A rough token count for text: four characters per token, at least one. The same estimate
/// the turn assembly uses, so the window and the transcript's figures agree.
pub fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4).max(1)
}

/// The text an entry's message carries, for token estimation: its text blocks, its tool call
/// arguments, an image's place taken as a fixed cost. Nothing for a message with no text.
pub fn message_tokens(message: &AgentMessage) -> usize {
    match message {
        AgentMessage::User(user) => {
            let text = match &user.content {
                UserContent::Text(text) => text.clone(),
                UserContent::Blocks(blocks) => Content::text_only(blocks, "\n"),
            };
            estimate_tokens(&text)
        }
        AgentMessage::Assistant(assistant) => {
            let mut tokens = estimate_tokens(&Content::text_only(&assistant.content, "\n"));
            for content in &assistant.content {
                if let Content::ToolCall(call) = content {
                    tokens += estimate_tokens(&call.name) + estimate_tokens(&call.arguments.to_string());
                }
            }
            tokens
        }
        AgentMessage::ToolResult(result) => estimate_tokens(&Content::text_only(&result.content, "\n")),
        // A custom message (a compaction or branch summary) is not one of the session's turns.
        AgentMessage::Custom(_) => 0,
    }
}

/// One turn: where it starts in the entry list, and what its messages cost.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Turn {
    /// Index in the entry slice of the turn's first entry (its context entry, when it has one).
    first: usize,
    /// Index of the first entry of the following turn, or the slice's length.
    end: usize,
    tokens: usize,
    /// The entry id of the turn's last message, for the summary's `upto`.
    last_message: Option<String>,
}

/// The user entry ids a steer or a job exit is delivered under. The harness writes a
/// delivered message under the queue entry id its custom entry names, so an id in this set
/// arrived mid-turn (steering, a job's exit) and must not split the turn it belongs to.
fn injected_user_ids(entries: &[Entry]) -> HashSet<&str> {
    entries
        .iter()
        .filter_map(|entry| match entry {
            Entry::Custom(custom) if custom.custom_type == STEER_ENTRY_TYPE || custom.custom_type == JOB_ENTRY_TYPE => {
                custom.data.as_ref()?.get("entry_id")?.as_str()
            }
            _ => None,
        })
        .collect()
}

/// Whether entry `i` sits in the opening of the turn a context entry started: the person's
/// prompt — and any queued message delivered with it, a steer an earlier turn could not
/// deliver — comes after that entry and before the turn's first reply. Only a reply ends
/// the opening; a custom entry (a delivery record, usage, the summary) does not.
fn in_opening(entries: &[Entry], from: usize, i: usize) -> bool {
    for j in (from..i).rev() {
        match &entries[j] {
            Entry::Message(message) => match &message.message {
                AgentMessage::Assistant(_) | AgentMessage::ToolResult(_) => return false,
                AgentMessage::User(_) | AgentMessage::Custom(_) => continue,
            },
            Entry::Custom(custom) if custom.custom_type == CONTEXT_ENTRY_TYPE => return true,
            Entry::Compaction(_) => return false,
            _ => continue,
        }
    }
    false
}

/// Whether entry `i` starts a turn: a turn's working-tree context entry, or a person's message
/// that has no context entry before it and was not delivered mid-turn.
fn starts_turn(entries: &[Entry], from: usize, i: usize, injected: &HashSet<&str>) -> bool {
    match &entries[i] {
        Entry::Custom(custom) if custom.custom_type == CONTEXT_ENTRY_TYPE => true,
        Entry::Message(message) if matches!(message.message, AgentMessage::User(_)) => {
            // A steer or a job exit delivered mid-turn is a user message by shape, but it
            // continues the running turn: starting a turn here would cut the turn's context
            // entry and the person's original instruction off, and the window could drop
            // them (261204-iS1F).
            if injected.contains(entries[i].id()) {
                return false;
            }
            // The turn's context entry sits before the person's message, in the ordinary
            // case; when one does, the turn already started there.
            !in_opening(entries, from, i)
        }
        _ => false,
    }
}

/// Split the conversation (from `from` on) into turns. The first entry always starts one.
fn turns(entries: &[Entry], from: usize) -> Vec<Turn> {
    let injected = injected_user_ids(entries);
    let mut starts: Vec<usize> = Vec::new();
    for i in from..entries.len() {
        if i == from || starts_turn(entries, from, i, &injected) {
            starts.push(i);
        }
    }
    let mut out = Vec::with_capacity(starts.len());
    for (k, &first) in starts.iter().enumerate() {
        let end = starts.get(k + 1).copied().unwrap_or(entries.len());
        let mut tokens = 0;
        let mut last_message = None;
        for entry in &entries[first..end] {
            if let Entry::Message(message) = entry {
                tokens += message_tokens(&message.message);
                last_message = Some(entry.id().to_owned());
            }
        }
        out.push(Turn { first, end, tokens, last_message });
    }
    out
}

/// What a session's transcript looks like against its policy: which turns the model keeps,
/// how much fell out, whether a new summary is due, and — when one is — the messages it must
/// read.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Plan {
    pub window_tokens: usize,
    /// The turns the model keeps, and what they cost.
    pub kept_turns: usize,
    pub kept_tokens: usize,
    /// The turns that fell out of the window, their messages and their cost.
    pub dropped_turns: usize,
    pub dropped_messages: usize,
    pub fell_out_tokens: usize,
    /// The tokens the newest summary on record covers (0: none).
    pub summarised_tokens: usize,
    /// A summary is due (the first one, or a refresh because `refresh_tokens` more fell out).
    pub needs_summary: bool,
    /// The due summary replaces an earlier one.
    pub refresh: bool,
    /// The messages a due summary must read: those that fell out after the earlier summary.
    pub to_summarise: Vec<AgentMessage>,
    /// The entry id of the last message the summary would cover.
    pub upto: Option<String>,
    /// The whole dropped prefix's estimated tokens: what the summary covers afterwards.
    pub covered_tokens: usize,
    /// Index in the entry slice where the kept turns begin (the window's cut).
    pub cut: usize,
    pub summarise_from: usize,
    /// The earlier summary's text, when there is one.
    pub previous_summary: Option<String>,
    pub tool_result_tokens: usize,
}

/// The summary a `sandbar.history` entry carries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    pub text: String,
    /// The whole prefix's estimated tokens the summary covers.
    pub summarised_tokens: usize,
    /// The entry id of the last message it covers.
    pub upto: Option<String>,
}

impl Summary {
    /// Read a `sandbar.history` entry's data.
    pub fn of(data: Option<&Value>) -> Option<Self> {
        let data = data?;
        let text = data.get("summary").and_then(Value::as_str)?.trim().to_owned();
        if text.is_empty() {
            return None;
        }
        Some(Self {
            text,
            summarised_tokens: data.get("summarised_tokens").and_then(Value::as_u64).unwrap_or(0) as usize,
            upto: data.get("upto").and_then(Value::as_str).map(str::to_owned),
        })
    }

    /// The entry data a summary is stored as.
    pub fn data(&self, policy: &HistoryPolicy, refresh: bool) -> Value {
        json!({
            "summary": self.text,
            "summarised_tokens": self.summarised_tokens,
            "upto": self.upto,
            "window_tokens": policy.window_tokens,
            "refresh": refresh,
        })
    }
}

/// The newest summary in an entry list — an entry that carries one, not an empty record of a
/// summary that went wrong.
pub fn latest_summary(entries: &[Entry]) -> Option<Summary> {
    latest_summary_entry(entries).and_then(|entry| match entry {
        Entry::Custom(custom) => Summary::of(custom.data.as_ref()),
        _ => None,
    })
}

/// The newest `sandbar.history` entry that carries a summary.
fn latest_summary_entry(entries: &[Entry]) -> Option<&Entry> {
    entries.iter().rev().find(|entry| matches!(entry, Entry::Custom(custom) if custom.custom_type == HISTORY_ENTRY_TYPE && Summary::of(custom.data.as_ref()).is_some()))
}

/// The plan for a transcript's entries against a policy. Pure: the turn assembly and the
/// tests read it, and the same function decides the window the model is given.
pub fn plan(entries: &[Entry], policy: &HistoryPolicy) -> Plan {
    // rpi's own compaction boundary (it never fires with a window this size, but a transcript
    // written elsewhere may carry one): the conversation the model would see starts after it.
    let from = entries.iter().rposition(|e| matches!(e, Entry::Compaction(_))).map_or(0, |i| i + 1);
    let turns = turns(entries, from);
    let previous = latest_summary(entries);

    // Keep whole turns from the newest backwards until the window is reached; the newest turn
    // is always kept (it carries the person's current instruction), however large it is.
    let mut kept = 0usize;
    let mut kept_tokens = 0usize;
    let mut cut_turn = turns.len();
    for (k, turn) in turns.iter().enumerate().rev() {
        let newest = k + 1 == turns.len();
        if !newest && kept_tokens + turn.tokens > policy.window_tokens {
            break;
        }
        kept_tokens += turn.tokens;
        kept += 1;
        cut_turn = k;
    }
    let dropped = &turns[..cut_turn];
    let fell_out_tokens: usize = dropped.iter().map(|t| t.tokens).sum();
    let dropped_messages = dropped.iter().map(|t| t.end.saturating_sub(t.first)).sum();
    let cut = turns.get(cut_turn).map(|t| t.first).unwrap_or(entries.len());
    let edited = dropped_ids(&entries[cut.min(entries.len())..]);
    let edited_tokens: usize = entries[cut.min(entries.len())..]
        .iter()
        .filter(|entry| edited.contains(entry.id()))
        .filter_map(|entry| match entry {
            Entry::Message(message) => Some(message_tokens(&message.message)),
            _ => None,
        })
        .sum();
    let tool_result_tokens: usize = entries[cut.min(entries.len())..]
        .iter()
        .filter(|entry| !edited.contains(entry.id()))
        .filter_map(|entry| match entry {
            Entry::Message(message) => match &message.message {
                AgentMessage::ToolResult(result) => Some(estimate_tokens(&Content::text_only(&result.content, "\n"))),
                _ => None,
            },
            _ => None,
        })
        .sum();
    let kept_tokens = kept_tokens.saturating_sub(edited_tokens);
    let upto = dropped.iter().rev().find_map(|t| t.last_message.clone());
    let summarised_tokens = previous.as_ref().map(|s| s.summarised_tokens).unwrap_or(0);

    // The first summary is due as soon as anything falls out; a refresh once `refresh_tokens`
    // more has fallen out since the last one.
    let needs_summary = fell_out_tokens > 0
        && (previous.is_none() || fell_out_tokens >= summarised_tokens + policy.refresh_tokens);
    let refresh = needs_summary && previous.is_some();

    // What a due summary must read: the messages that fell out after the previous summary's
    // last covered entry (or all of them, when there is no previous summary or its entry is
    // gone).
    let already = previous
        .as_ref()
        .and_then(|s| s.upto.as_deref())
        .and_then(|id| entries.iter().rposition(|e| e.id() == id));
    let after = already.map_or(from, |i| i + 1);
    let mut to_summarise = Vec::new();
    if needs_summary {
        for entry in &entries[after..cut] {
            if let Entry::Message(message) = entry {
                to_summarise.push(message.message.clone());
            }
        }
    }

    Plan {
        window_tokens: policy.window_tokens,
        kept_turns: kept,
        kept_tokens,
        dropped_turns: cut_turn,
        dropped_messages,
        fell_out_tokens,
        summarised_tokens,
        needs_summary,
        refresh,
        to_summarise,
        upto,
        covered_tokens: fell_out_tokens,
        cut,
        summarise_from: after,
        previous_summary: previous.map(|s| s.text),
        tool_result_tokens,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TurnSpan {
    pub first: usize,
    pub end: usize,
}

pub fn turns_of(entries: &[Entry]) -> Vec<TurnSpan> {
    let from = entries.iter().rposition(|e| matches!(e, Entry::Compaction(_))).map_or(0, |i| i + 1);
    turns(entries, from).into_iter().map(|turn| TurnSpan { first: turn.first, end: turn.end }).collect()
}

pub fn plain_projection(policy: HistoryPolicy) -> rpi_harness::session::context::SessionContextBuildOptions {
    rpi_harness::session::context::SessionContextBuildOptions { entry_transforms: vec![rolling_window(policy)], entry_projectors: entry_projectors() }
}

pub fn window_entries(entries: &[Entry], policy: &HistoryPolicy) -> Vec<Entry> {
    apply_edits(window_entries_before_edits(entries, policy))
}

fn window_entries_before_edits(entries: &[Entry], policy: &HistoryPolicy) -> Vec<Entry> {
    let plan = plan(entries, policy);
    let is_summary = |e: &Entry| matches!(e, Entry::Custom(c) if c.custom_type == HISTORY_ENTRY_TYPE);
    let mut out = Vec::with_capacity(entries.len().saturating_sub(plan.cut) + 1);
    // The one summary the model reads is the newest one, first; the ones it replaced stay in
    // the file (the reader shows they happened) but never reach the model.
    if let Some(entry) = latest_summary_entry(entries) {
        out.push(entry.clone());
    }
    out.extend(entries[plan.cut.min(entries.len())..].iter().filter(|e| !is_summary(e)).cloned());
    out
}

/// The context-entry transform a turn's harness is given: every model call sees the rolling
/// window and the newest summary, never the whole file (261204-iS1F).
pub fn rolling_window(policy: HistoryPolicy) -> ContextEntryTransform {
    Arc::new(move |entries: &[Entry]| window_entries(entries, &policy))
}

/// The projector that turns a `sandbar.history` entry into the message the model reads first:
/// one system-like user message with the summary of what fell out of the window.
pub fn history_projector() -> CustomEntryContextMessageProjector {
    Arc::new(|entry, _index, _entries| {
        let Some(summary) = Summary::of(entry.data.as_ref()) else { return Vec::new() };
        let tokens = tokens_short(summary.summarised_tokens);
        let text = format!(
            "Summary of the earlier conversation — the {tokens} tokens that fell out of this session's window. The transcript keeps them; this is what they said:\n\n{}",
            summary.text
        );
        vec![AgentMessage::User(UserMessage::new(UserContent::Text(text), entry.base.timestamp))]
    })
}

/// A token count in the short form the summary's first line uses: 900, 12.3k, 254k, 1.2M.
pub fn tokens_short(tokens: usize) -> String {
    let short = |value: f64, suffix: &str| {
        let text = if value >= 100.0 { format!("{value:.0}") } else { format!("{value:.1}").trim_end_matches(".0").to_owned() };
        format!("{text}{suffix}")
    };
    if tokens < 1_000 {
        tokens.to_string()
    } else if tokens < 999_500 {
        short(tokens as f64 / 1_000.0, "k")
    } else {
        short(tokens as f64 / 1_000_000.0, "M")
    }
}

/// The entry projectors a session turn registers: the working-tree context, and the history
/// summary.
pub fn entry_projectors() -> std::collections::BTreeMap<String, CustomEntryContextMessageProjector> {
    let mut projectors = std::collections::BTreeMap::new();
    projectors.insert(CONTEXT_ENTRY_TYPE.to_owned(), context_projector());
    projectors.insert(HISTORY_ENTRY_TYPE.to_owned(), history_projector());
    projectors.insert(METER_ENTRY_TYPE.to_owned(), meter_projector());
    projectors.insert(WAKE_ENTRY_TYPE.to_owned(), wake_projector());
    projectors.insert(CONTEXT_EDIT_ENTRY_TYPE.to_owned(), context_edit_projector());
    projectors
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextEdit {
    pub dropped: Vec<String>,
    pub what: String,
    pub folded: usize,
    pub reason: String,
    pub tokens_before: usize,
    pub tokens_after: usize,
    pub against: String,
}

impl ContextEdit {
    pub fn of(data: Option<&Value>) -> Option<Self> {
        let data = data?;
        let reason = data.get("reason").and_then(Value::as_str)?.trim().to_owned();
        let dropped: Vec<String> = data.get("dropped")?.as_array()?.iter().filter_map(Value::as_str).map(str::to_owned).collect();
        if dropped.is_empty() || reason.is_empty() {
            return None;
        }
        let folded = data.get("folded").and_then(Value::as_u64).map(|n| n as usize).unwrap_or(dropped.len());
        Some(Self {
            dropped,
            what: data.get("what").and_then(Value::as_str).map(str::to_owned).unwrap_or_else(|| "older entries".to_owned()),
            folded,
            reason,
            tokens_before: data.get("tokens_before").and_then(Value::as_u64).unwrap_or(0) as usize,
            tokens_after: data.get("tokens_after").and_then(Value::as_u64).unwrap_or(0) as usize,
            against: data.get("against").and_then(Value::as_str).unwrap_or("").to_owned(),
        })
    }

    pub fn data(&self) -> Value {
        json!({
            "dropped": self.dropped,
            "what": self.what,
            "folded": self.folded,
            "reason": self.reason,
            "tokens_before": self.tokens_before,
            "tokens_after": self.tokens_after,
            "against": self.against,
        })
    }

    pub fn line(&self) -> String {
        let what = if self.what.is_empty() { "older entries" } else { self.what.as_str() };
        format!(
            "context edited: {} {what} folded ({} → {}); one full-price cache write",
            self.folded,
            tokens_short(self.tokens_before),
            tokens_short(self.tokens_after)
        )
    }

    pub fn detail(&self) -> String {
        format!("{} · {}", self.line(), self.reason)
    }
}

pub fn edits(entries: &[Entry]) -> Vec<ContextEdit> {
    entries
        .iter()
        .filter_map(|entry| match entry {
            Entry::Custom(custom) if custom.custom_type == CONTEXT_EDIT_ENTRY_TYPE => ContextEdit::of(custom.data.as_ref()),
            _ => None,
        })
        .collect()
}

pub fn dropped_ids(entries: &[Entry]) -> HashSet<String> {
    entries
        .iter()
        .filter_map(|entry| match entry {
            Entry::Custom(custom) if custom.custom_type == CONTEXT_EDIT_ENTRY_TYPE => ContextEdit::of(custom.data.as_ref()),
            _ => None,
        })
        .flat_map(|edit| edit.dropped)
        .collect()
}

pub fn transcript_digest(entries: &[Entry]) -> String {
    use sha2::{Digest, Sha256};
    let ids: Vec<&str> = entries.iter().map(Entry::id).collect();
    let bytes = serde_json::to_vec(&ids).unwrap_or_default();
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

pub fn apply_edits(window: Vec<Entry>) -> Vec<Entry> {
    let dropped = dropped_ids(&window);
    if dropped.is_empty() {
        return window;
    }
    window.into_iter().filter(|entry| !dropped.contains(entry.id())).collect()
}

pub fn project(entries: &[Entry], policy: &HistoryPolicy) -> Vec<AgentMessage> {
    let options = rpi_harness::session::context::SessionContextBuildOptions {
        entry_transforms: vec![rolling_window(*policy)],
        entry_projectors: entry_projectors(),
    };
    rpi_harness::session::context::build_session_context(entries, &options).messages
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowItem {
    pub id: String,
    pub kind: String,
    pub tokens: usize,
    pub kept: Option<String>,
    pub group: Vec<String>,
}

impl WindowItem {
    pub fn ids(&self) -> String {
        if self.group.is_empty() { self.id.clone() } else { self.group.join(", ") }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inventory {
    pub window_tokens: usize,
    pub tokens: usize,
    pub tool_result_tokens: usize,
    pub items: Vec<WindowItem>,
}

pub const ROLE_PROMPT_ID: &str = "role-prompt";
pub const KEEP_TOOL_RESULTS: usize = 4;
pub const EDIT_MESSAGES_TOKENS: usize = 512;
pub const CONTEXT_EDIT_MIN_TOKENS: usize = 20_000;
pub const CONTEXT_TRIM_RESERVE_TOKENS: usize = 16_000;

pub const ROLE_PROMPT_KEPT: &str = "it is the role prompt: who you are in this session";
pub const INSTRUCTION_KEPT: &str = "it is the person's newest message, the instruction this turn works from";

pub fn is_receipt(entries: &[Entry], id: &str) -> bool {
    let Some(Entry::Message(result)) = entries.iter().find(|entry| entry.id() == id) else { return false };
    let AgentMessage::ToolResult(result) = &result.message else { return false };
    let ran = entries.iter().find_map(|entry| match entry {
        Entry::Message(message) => match &message.message {
            AgentMessage::Assistant(assistant) => assistant.content.iter().find_map(|content| match content {
                Content::ToolCall(call) if call.id == result.tool_call_id => Some((call.name.clone(), call.arguments.to_string())),
                _ => None,
            }),
            _ => None,
        },
        _ => None,
    });
    ran.is_some_and(|(name, arguments)| name == "verify" || arguments.contains("verify.sh"))
}

fn step_calls(message: &AgentMessage) -> Vec<String> {
    match message {
        AgentMessage::Assistant(assistant) => assistant
            .content
            .iter()
            .filter_map(|content| match content {
                Content::ToolCall(call) => Some(call.id.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

pub fn inventory(entries: &[Entry], policy: &HistoryPolicy, keep_results: usize, system_tokens: usize) -> Inventory {
    let window = apply_edits(window_entries_before_edits(entries, policy));
    let newest_user = window
        .iter()
        .rev()
        .find(|entry| matches!(entry, Entry::Message(message) if matches!(message.message, AgentMessage::User(_))))
        .map(|entry| entry.id().to_owned());
    let results: Vec<&str> = window
        .iter()
        .filter(|entry| matches!(entry, Entry::Message(message) if matches!(message.message, AgentMessage::ToolResult(_))))
        .map(Entry::id)
        .collect();
    let keep = keep_results;
    let protected_result: HashSet<&str> = results.iter().rev().take(keep).copied().collect();
    let mut tool_result_tokens = 0usize;
    let mut tokens = system_tokens;
    let mut items = vec![WindowItem {
        id: ROLE_PROMPT_ID.to_owned(),
        kind: "the role prompt".to_owned(),
        tokens: system_tokens,
        kept: Some(ROLE_PROMPT_KEPT.to_owned()),
        group: Vec::new(),
    }];
    let mut i = 0usize;
    while i < window.len() {
        let entry = &window[i];
        let Entry::Message(message) = entry else {
            i += 1;
            continue;
        };
        let calls = step_calls(&message.message);
        let mut group: Vec<String> = vec![entry.id().to_owned()];
        let mut group_tokens = message_tokens(&message.message);
        let mut result_tokens = 0usize;
        let mut results_here = 0usize;
        if !calls.is_empty() {
            let mut j = i + 1;
            while j < window.len() {
                let Entry::Message(next) = &window[j] else { break };
                let AgentMessage::ToolResult(result) = &next.message else { break };
                if !calls.contains(&result.tool_call_id) {
                    break;
                }
                group.push(next.base.id.clone());
                let t = message_tokens(&next.message);
                group_tokens += t;
                result_tokens += t;
                results_here += 1;
                j += 1;
            }
            i = j;
        } else {
            i += 1;
        }
        tool_result_tokens += result_tokens;
        tokens += group_tokens;
        let is_newest_user = newest_user.as_deref() == Some(entry.id());
        let mut kept: Option<String> = None;
        if is_newest_user {
            kept = Some(INSTRUCTION_KEPT.to_owned());
        } else if results_here > 0 && group.iter().any(|id| is_receipt(entries, id)) {
            kept = Some("it holds a verification receipt: the evidence the work was checked".to_owned());
        } else if results_here > 0 && group.iter().any(|id| protected_result.contains(id.as_str())) {
            kept = Some(format!("it holds one of the last {keep} tool results, which the work you are on rests on"));
        }
        let kind = match &message.message {
            AgentMessage::User(_) => "the person's message".to_owned(),
            AgentMessage::Assistant(_) if results_here > 0 => format!("a step with {results_here} tool result{}", if results_here == 1 { "" } else { "s" }),
            AgentMessage::Assistant(_) => "an assistant step".to_owned(),
            AgentMessage::ToolResult(_) => "a tool result".to_owned(),
            AgentMessage::Custom(_) => "a custom message".to_owned(),
        };
        items.push(WindowItem { id: entry.id().to_owned(), kind, tokens: group_tokens, kept, group });
    }
    Inventory { window_tokens: policy.window_tokens, tokens, tool_result_tokens, items }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditConfig {
    pub keep_results: usize,
    pub min_tokens: usize,
    pub context_window: usize,
    pub reserve_tokens: usize,
    pub system_tokens: usize,
}

impl EditConfig {
    pub fn of(policy: &HistoryPolicy, model_window: usize, system_tokens: usize) -> Self {
        Self {
            keep_results: policy.keep_results,
            min_tokens: policy.min_tokens,
            context_window: if policy.context_window > 0 { policy.context_window } else { model_window },
            reserve_tokens: CONTEXT_TRIM_RESERVE_TOKENS,
            system_tokens,
        }
    }

    pub fn trim_window(&self) -> usize {
        self.context_window.saturating_sub(self.reserve_tokens)
    }
}

impl Default for EditConfig {
    fn default() -> Self {
        Self {
            keep_results: KEEP_TOOL_RESULTS,
            min_tokens: CONTEXT_EDIT_MIN_TOKENS,
            context_window: 0,
            reserve_tokens: CONTEXT_TRIM_RESERVE_TOKENS,
            system_tokens: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditOutcome {
    pub edit: ContextEdit,
    pub fits: bool,
}

pub fn listing(inv: &Inventory) -> String {
    let mut out = format!(
        "Your context is {} of a {} window ({} of it tool results). Nothing was dropped.\n",
        tokens_short(inv.tokens),
        tokens_short(inv.window_tokens),
        tokens_short(inv.tool_result_tokens)
    );
    let kept: Vec<&WindowItem> = inv.items.iter().filter(|item| item.kept.is_some()).collect();
    let cut: Vec<&WindowItem> = inv.items.iter().filter(|item| item.kept.is_none()).collect();
    if !kept.is_empty() {
        out.push_str("kept by rule:\n");
        for item in kept {
            out.push_str(&format!("  {}  {}  {}  ({})\n", item.ids(), item.kind, tokens_short(item.tokens), item.kept.as_deref().unwrap_or("")));
        }
    }
    if cut.is_empty() {
        out.push_str("you may cut: nothing — every entry in this window is one of the above.\n");
    } else {
        out.push_str("you may cut:\n");
        for item in cut {
            out.push_str(&format!("  {}  {}  {}\n", item.ids(), item.kind, tokens_short(item.tokens)));
        }
    }
    out
}

pub fn edit(entries: &[Entry], policy: &HistoryPolicy, config: &EditConfig, ids: &[String], reason: &str) -> Result<EditOutcome, String> {
    let inv = inventory(entries, policy, config.keep_results, config.system_tokens);
    if ids.is_empty() {
        return Err(listing(&inv));
    }
    let reason = reason.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("").to_owned();
    if reason.is_empty() {
        return Err("context_edit needs one line of why, so the transcript says what the trim was for".to_owned());
    }
    let mut named: Vec<&WindowItem> = Vec::new();
    let mut unknown: Vec<String> = Vec::new();
    for id in ids {
        let id = id.trim();
        if id.is_empty() || named.iter().any(|item| item.group.iter().any(|group| group == id)) {
            continue;
        }
        match inv.items.iter().find(|item| item.id == id || item.group.iter().any(|group| group == id)) {
            Some(item) => named.push(item),
            None => unknown.push(id.to_owned()),
        }
    }
    if !unknown.is_empty() {
        let mut candidates: Vec<String> = inv.items.iter().filter(|item| item.kept.is_none()).flat_map(|item| item.group.clone()).collect();
        let more = candidates.len().saturating_sub(8);
        candidates.truncate(8);
        let tail = if more > 0 { format!(", and {more} more") } else { String::new() };
        return Err(format!(
            "no entry with id {} is in the projected context{}. The ids it has are: {}{tail}",
            unknown.iter().map(|id| format!("`{id}`")).collect::<Vec<_>>().join(", "),
            if unknown.len() == 1 { "" } else { "s" },
            candidates.join(", "),
        ));
    }
    for item in &named {
        if let Some(why) = &item.kept {
            return Err(format!("{} cannot be dropped: {why}", item.kind));
        }
    }
    let mut dropped: Vec<String> = Vec::new();
    for item in &named {
        for id in &item.group {
            if !dropped.contains(id) {
                dropped.push(id.clone());
            }
        }
    }
    let mut tokens_after_estimate = inv.tokens;
    for item in &named {
        tokens_after_estimate = tokens_after_estimate.saturating_sub(item.tokens);
    }
    let all_results = named.iter().all(|item| item.kind.contains("tool result"));
    let results = dropped.iter().filter(|id| matches!(entries.iter().find(|entry| entry.id() == id.as_str()), Some(Entry::Message(message)) if matches!(message.message, AgentMessage::ToolResult(_)))).count();
    let folded = if results > 0 { results } else { dropped.len() };
    let what = match (all_results, folded) {
        (true, 1) => "older tool result".to_owned(),
        (true, _) => "older tool results".to_owned(),
        (false, 1) => "older entry".to_owned(),
        (false, _) => "older entries".to_owned(),
    };
    let mut edit = ContextEdit {
        dropped,
        what,
        folded,
        reason,
        tokens_before: inv.tokens,
        tokens_after: tokens_after_estimate,
        against: transcript_digest(entries),
    };
    let row = edit.line();
    edit.tokens_after = tokens_after_estimate + estimate_tokens(&row) + EDIT_MESSAGES_TOKENS;
    if edit.tokens_after < config.min_tokens {
        return Err(format!(
            "the edit would leave {} of context, under the {} minimum: the instruction still inside it would have nothing to work from",
            tokens_short(edit.tokens_after),
            tokens_short(config.min_tokens)
        ));
    }
    let fits = config.context_window == 0 || edit.tokens_after <= config.trim_window();
    Ok(EditOutcome { edit, fits })
}

/// Every entry of a transcript file, oldest first.
pub async fn transcript_entries(path: &Path) -> anyhow::Result<Vec<Entry>> {
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let cwd = path.parent().unwrap_or_else(|| Path::new("."));
    let snapshot = JsonlSessionStorage::read_snapshot(
        transcript_fs(cwd),
        &path.to_string_lossy(),
        Arc::new(SystemClock),
        Arc::new(DefaultIdGenerator::new()),
    )
    .await
    .map_err(|e| anyhow::anyhow!("cannot read transcript {}: {e}", path.display()))?;
    let session = HarnessSession::new(Arc::new(snapshot), None);
    session
        .find_entries(&EntryQuery { order: Some(EntryOrder::OldestFirst), ..Default::default() })
        .await
        .map_err(|e| anyhow::anyhow!("cannot read the entries of {}: {e}", path.display()))
}

/// A transcript's plan, read from its file: what the next turn recomputes on resume (the
/// window, the summary that is due).
pub async fn read_plan(path: &Path, policy: &HistoryPolicy) -> anyhow::Result<Plan> {
    Ok(plan(&transcript_entries(path).await?, policy))
}

pub async fn read_plan_entries(path: &Path, policy: &HistoryPolicy) -> anyhow::Result<(Vec<Entry>, Plan)> {
    let entries = transcript_entries(path).await?;
    let plan = plan(&entries, policy);
    Ok((entries, plan))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rpi_agent::message::CustomMessage;
    use rpi_ai::types::{Api, AssistantMessage, StopReason};

    fn base(id: &str) -> rpi_harness::session::types::EntryBase {
        rpi_harness::session::types::EntryBase { entry_type: "message".into(), id: id.into(), seq: 0, parent_id: None, timestamp: 0 }
    }

    fn user_entry(id: &str, text: &str) -> Entry {
        Entry::Message(rpi_harness::session::types::MessageEntry {
            base: base(id),
            message: AgentMessage::User(UserMessage::new(UserContent::Text(text.into()), 0)),
            terminate: None,
        })
    }

    fn assistant_entry(id: &str, text: &str) -> Entry {
        let mut message = AssistantMessage::empty(Api::OpenaiCompletions, "gateway", "model", 0);
        message.content = vec![Content::text(text)];
        message.stop_reason = StopReason::Stop;
        Entry::Message(rpi_harness::session::types::MessageEntry {
            base: base(id),
            message: AgentMessage::Assistant(Box::new(message)),
            terminate: None,
        })
    }

    fn context_entry(id: &str) -> Entry {
        Entry::Custom(rpi_harness::session::types::CustomEntry {
            base: base(id),
            custom_type: CONTEXT_ENTRY_TYPE.into(),
            data: Some(json!({"summary": "app: clean"})),
        })
    }

    fn summary_entry(id: &str, text: &str, tokens: usize, upto: &str) -> Entry {
        Entry::Custom(rpi_harness::session::types::CustomEntry {
            base: base(id),
            custom_type: HISTORY_ENTRY_TYPE.into(),
            data: Some(json!({"summary": text, "summarised_tokens": tokens, "upto": upto, "messages": 2})),
        })
    }

    /// Text of about `tokens` tokens (four characters each).
    fn sized(tokens: usize) -> String {
        "x".repeat(tokens * 4)
    }

    /// Ten turns of 30k tokens each, each opened by its own working-tree context entry.
    fn a_long_session() -> Vec<Entry> {
        let mut entries = Vec::new();
        for t in 0..10 {
            entries.push(context_entry(&format!("ctx-{t}")));
            entries.push(user_entry(&format!("u-{t}"), &sized(5_000)));
            entries.push(assistant_entry(&format!("a-{t}"), &sized(25_000)));
        }
        entries
    }

    #[test]
    fn the_window_keeps_the_last_turns_that_fit_and_drops_the_rest() {
        let entries = a_long_session();
        let first = plan(&entries, &HistoryPolicy::default());
        // 30k a turn and a 150k window: five turns fit exactly, five fall out.
        assert_eq!(first.kept_turns, 5, "five turns of 30k fit a 150k window");
        assert_eq!(first.kept_tokens, 150_000);
        assert_eq!(first.dropped_turns, 5);
        assert_eq!(first.fell_out_tokens, 150_000);
        assert!(first.needs_summary, "the first summary is due once anything falls out");
        assert!(!first.refresh, "…and it is not a refresh: there was none before");
        assert_eq!(first.cut, entries.iter().position(|e| e.id() == "ctx-5").unwrap(), "the window starts at the sixth turn's context entry");
        assert_eq!(first.to_summarise.len(), 10, "the summary reads the five dropped turns' messages");
        assert_eq!(first.upto.as_deref(), Some("a-4"), "…and covers through the last dropped message");

        // The model's context: the window's turns, their context entries included.
        let window = window_entries(&entries, &HistoryPolicy::default());
        assert_eq!(window.first().map(|e| e.id()), Some("ctx-5"));
        assert_eq!(window.len(), 15, "five turns of three entries");
    }

    #[test]
    fn a_summary_is_written_once_past_the_refresh_and_again_after_fifty_k_more() {
        let policy = HistoryPolicy::default();
        let entries = a_long_session();
        let first = plan(&entries, &policy);
        assert!(first.needs_summary && !first.refresh);

        // The summary that plan would write covers 150k.
        let mut written = entries.clone();
        written.push(summary_entry("h-1", "the first five turns", first.covered_tokens, "a-4"));
        let after = plan(&written, &policy);
        assert!(!after.needs_summary, "nothing more has fallen out: no summary is due");
        assert_eq!(after.summarised_tokens, 150_000);

        // Twenty thousand more falls out: still under the 50k refresh.
        let mut more = written.clone();
        more.insert(15, user_entry("u-5b", &sized(20_000)));
        let after = plan(&more, &policy);
        assert!(after.fell_out_tokens > 150_000 && after.fell_out_tokens < 200_000, "{}", after.fell_out_tokens);
        assert!(!after.needs_summary, "under the refresh threshold nothing is rewritten");

        // Fifty thousand more falls out: the summary is refreshed, and it reads only what is
        // new since the earlier one.
        let mut lots = written.clone();
        lots.insert(15, user_entry("u-5b", &sized(50_000)));
        let after = plan(&lots, &policy);
        assert!(after.needs_summary && after.refresh, "another 50k fell out: the summary is refreshed");
        assert!(after.to_summarise.iter().all(|m| message_tokens(m) >= 20_000), "only the newly fallen messages are read: {}", after.to_summarise.len());
    }

    #[test]
    fn the_window_always_keeps_the_person_s_current_turn() {
        let mut entries = vec![
            user_entry("u-0", &sized(200_000)),
            assistant_entry("a-0", &sized(10_000)),
            user_entry("u-1", &sized(200_000)),
        ];
        let first = plan(&entries, &HistoryPolicy::default());
        assert_eq!(first.kept_turns, 1, "the newest turn is kept however large it is");
        assert_eq!(first.kept_tokens, 200_000);
        assert!(first.needs_summary);
        entries.truncate(2);
        assert_eq!(plan(&entries, &HistoryPolicy::default()).kept_turns, 1, "…and so is the only turn there is");
    }

    #[test]
    fn a_custom_summary_entry_projects_one_message_the_model_reads_first() {
        let entry = summary_entry("h-1", "## Goal\nship the window", 254_000, "a-4");
        let Entry::Custom(custom) = &entry else { panic!("a custom entry") };
        let projected = history_projector()(custom, 0, std::slice::from_ref(&entry));
        assert_eq!(projected.len(), 1);
        let AgentMessage::User(message) = &projected[0] else { panic!("a user message") };
        let text = match &message.content {
            UserContent::Text(text) => text.clone(),
            UserContent::Blocks(blocks) => Content::text_only(blocks, "\n"),
        };
        assert!(text.contains("254k tokens"), "{text}");
        assert!(text.contains("ship the window"), "{text}");
        assert!(text.starts_with("Summary of the earlier conversation"), "{text}");
    }

    #[test]
    fn a_summary_with_no_text_is_no_summary_and_the_window_carries_none() {
        let mut entries = a_long_session();
        entries.push(Entry::Custom(rpi_harness::session::types::CustomEntry {
            base: base("h-0"),
            custom_type: HISTORY_ENTRY_TYPE.into(),
            data: Some(json!({"summary": "   ", "summarised_tokens": 10})),
        }));
        assert_eq!(latest_summary(&entries), None, "an empty summary is no summary");
        assert!(!window_entries(&entries, &HistoryPolicy::default()).iter().any(|e| e.id() == "h-0"));
    }

    #[test]
    fn a_session_with_no_history_has_no_window_to_apply() {
        let entries = vec![context_entry("ctx-0"), user_entry("u-0", "hello"), assistant_entry("a-0", "hi")];
        let window = plan(&entries, &HistoryPolicy::default());
        assert_eq!((window.kept_turns, window.dropped_turns, window.fell_out_tokens), (1, 0, 0));
        assert!(!window.needs_summary);
        assert_eq!(window_entries(&entries, &HistoryPolicy::default()), entries, "nothing fell out: the model sees it all");
    }

    #[test]
    fn a_steer_and_a_job_s_exit_stay_in_the_window_they_are_the_newest_turn() {
        // The newest turn holds the person's steer, the model's answer and the job's exit
        // (a message the loop injected): whatever fell out, those are what the model must
        // still read, so steering and job delivery work with a windowed session. The steer
        // and the exit arrive under the queue entry ids their custom entries name.
        let mut entries = a_long_session();
        entries.push(Entry::Custom(rpi_harness::session::types::CustomEntry {
            base: base("steer-1"),
            custom_type: crate::transcript::STEER_ENTRY_TYPE.into(),
            data: Some(json!({"entry_id": "u-steer", "text": "go left", "status": "steered"})),
        }));
        entries.push(user_entry("u-steer", "go left"));
        entries.push(assistant_entry("a-steer", &sized(3_000)));
        entries.push(Entry::Custom(rpi_harness::session::types::CustomEntry {
            base: base("job-1"),
            custom_type: JOB_ENTRY_TYPE.into(),
            data: Some(json!({"entry_id": "job-exit", "status": "delivered", "text": "job 7 finished · exit 0"})),
        }));
        entries.push(Entry::Message(rpi_harness::session::types::MessageEntry {
            base: base("job-exit"),
            message: AgentMessage::User(UserMessage::new(UserContent::Text("job 7 finished · exit 0".into()), 0)),
            terminate: None,
        }));
        let window = window_entries(&entries, &HistoryPolicy::default());
        let ids: Vec<&str> = window.iter().map(|e| e.id()).collect();
        assert!(ids.contains(&"steer-1") && ids.contains(&"u-steer") && ids.contains(&"a-steer") && ids.contains(&"job-exit"), "the newest turn is whole: {ids:?}");
        assert!(!ids.contains(&"u-0"), "the old turns are gone: {ids:?}");
    }

    #[test]
    fn a_mid_turn_steer_does_not_split_the_turn_and_lose_its_context() {
        // One large turn: its working-tree context, the person's instruction, the work so
        // far, then a steer delivered mid-turn (under the queue entry id its custom entry
        // names) and the continuation. Split at the steer, the earlier half (~170k) could
        // not fit beside the continuation (~130k) and would be dropped — losing the context
        // entry and the instruction the continuation was working from.
        let entries = vec![
            context_entry("ctx-0"),
            user_entry("u-0", &sized(90_000)),
            assistant_entry("a-0", &sized(80_000)),
            Entry::Custom(rpi_harness::session::types::CustomEntry {
                base: base("steer-1"),
                custom_type: STEER_ENTRY_TYPE.into(),
                data: Some(json!({"entry_id": "q-steer", "text": "go left", "status": "steered"})),
            }),
            user_entry("q-steer", &sized(50_000)),
            assistant_entry("a-1", &sized(80_000)),
        ];
        let plan = plan(&entries, &HistoryPolicy::default());
        assert_eq!(plan.kept_turns, 1, "the steer continues the turn, it does not start another");
        assert_eq!(plan.cut, 0, "the window starts at the turn's context entry, not the steer");
        let window = window_entries(&entries, &HistoryPolicy::default());
        let ids: Vec<&str> = window.iter().map(|e| e.id()).collect();
        assert!(ids.contains(&"ctx-0") && ids.contains(&"u-0"), "the context entry and the instruction stay: {ids:?}");
        assert!(ids.contains(&"q-steer") && ids.contains(&"a-1"), "so does the continuation: {ids:?}");
    }

    #[test]
    fn a_delivered_job_exit_does_not_split_the_turn() {
        // The same shape as a steer: a job's exit arrives mid-turn under the queue entry id
        // its `sandbar.job` entry names, and the earlier half of the turn must not be cut off.
        let entries = vec![
            context_entry("ctx-0"),
            user_entry("u-0", &sized(90_000)),
            assistant_entry("a-0", &sized(80_000)),
            Entry::Custom(rpi_harness::session::types::CustomEntry {
                base: base("job-1"),
                custom_type: JOB_ENTRY_TYPE.into(),
                data: Some(json!({"entry_id": "q-exit", "status": "delivered", "text": "job 7 finished · exit 0"})),
            }),
            user_entry("q-exit", "job 7 finished · exit 0"),
            assistant_entry("a-1", &sized(80_000)),
        ];
        let plan = plan(&entries, &HistoryPolicy::default());
        assert_eq!(plan.kept_turns, 1, "a job exit continues the turn, it does not start another");
        assert_eq!(plan.cut, 0, "the window starts at the turn's context entry, not the exit");
        let window = window_entries(&entries, &HistoryPolicy::default());
        let ids: Vec<&str> = window.iter().map(|e| e.id()).collect();
        assert!(ids.contains(&"ctx-0") && ids.contains(&"u-0"), "the context and the instruction stay: {ids:?}");
    }

    #[test]
    fn a_queued_steer_delivered_with_the_next_turn_stays_in_that_turn() {
        // A steer the previous turn could not deliver is written as an ordinary prompt at the
        // start of the next turn (its delivery record precedes it). It must stay in the turn
        // the context entry opened, not split the context off from the new instruction.
        let entries = vec![
            context_entry("ctx-0"),
            Entry::Custom(rpi_harness::session::types::CustomEntry {
                base: base("steer-1"),
                custom_type: STEER_ENTRY_TYPE.into(),
                data: Some(json!({"entry_id": "q-old", "text": "go left", "status": "delivered"})),
            }),
            user_entry("u-old", &sized(90_000)),
            user_entry("u-new", &sized(80_000)),
            assistant_entry("a-0", &sized(20_000)),
        ];
        let plan = plan(&entries, &HistoryPolicy::default());
        assert_eq!(plan.kept_turns, 1, "both prompts are the turn's opening");
        assert_eq!(plan.cut, 0, "nothing of the turn's opening is cut off");
        let window = window_entries(&entries, &HistoryPolicy::default());
        let ids: Vec<&str> = window.iter().map(|e| e.id()).collect();
        assert!(ids.contains(&"ctx-0") && ids.contains(&"u-old") && ids.contains(&"u-new"), "the context and both prompts stay: {ids:?}");
    }

    #[test]
    fn the_policy_defaults_when_a_session_row_is_silent_and_takes_a_stated_window() {
        assert_eq!(HistoryPolicy::of(None, None), HistoryPolicy::default());
        assert_eq!(HistoryPolicy::of(Some(0), Some(-5)), HistoryPolicy::default(), "nonsense values take the defaults");
        assert_eq!(HistoryPolicy::of(Some(300_000), Some(100_000)), HistoryPolicy { window_tokens: 300_000, refresh_tokens: 100_000, ..HistoryPolicy::default() });
    }

    #[test]
    fn a_bit_of_every_message_kind_is_counted_so_the_window_is_not_a_lie() {
        let mut assistant = AssistantMessage::empty(Api::OpenaiCompletions, "gateway", "model", 0);
        assistant.content = vec![
            Content::text("y".repeat(400)),
            Content::ToolCall(rpi_ai::types::ToolCall { id: "c".into(), kind: rpi_ai::types::ToolCallType, name: "bash".into(), arguments: json!({"command": "z".repeat(400)}), thought_signature: None, namespace: None, recorded: None }),
        ];
        assistant.stop_reason = StopReason::ToolUse;
        let tokens = message_tokens(&AgentMessage::Assistant(Box::new(assistant)));
        assert!(tokens >= 200, "the reply's text and its call's arguments both count: {tokens}");
        let custom = AgentMessage::Custom(CustomMessage { role: "x".into(), content: vec![], data: json!({}), timestamp: 0 });
        assert_eq!(message_tokens(&custom), 0, "a custom message is not a turn");
    }

    fn result_entry(id: &str, call: &str, text: &str) -> Entry {
        Entry::Message(rpi_harness::session::types::MessageEntry {
            base: base(id),
            message: AgentMessage::ToolResult(Box::new(rpi_ai::types::ToolResultMessage {
                role: rpi_ai::types::ToolResultRole,
                tool_call_id: call.into(),
                tool_name: "bash".into(),
                content: vec![Content::text(text)],
                details: None,
                usage: None,
                added_tool_names: Vec::new(),
                is_error: false,
                timestamp: 0,
            })),
            terminate: None,
        })
    }

    fn step_entry(id: &str, call: &str) -> Entry {
        step_entry_with(id, call, "cat notes")
    }

    fn step_entry_with(id: &str, call: &str, command: &str) -> Entry {
        let mut message = AssistantMessage::empty(Api::OpenaiCompletions, "gateway", "model", 0);
        message.content = vec![Content::ToolCall(rpi_ai::types::ToolCall { id: call.into(), kind: rpi_ai::types::ToolCallType, name: "bash".into(), arguments: json!({"command": command}), thought_signature: None, namespace: None, recorded: None })];
        message.stop_reason = StopReason::ToolUse;
        Entry::Message(rpi_harness::session::types::MessageEntry { base: base(id), message: AgentMessage::Assistant(Box::new(message)), terminate: None })
    }

    fn a_turn_with_results(n: usize) -> Vec<Entry> {
        let mut entries = vec![context_entry("ctx-1"), user_entry("u-1", "read the notes")];
        for i in 0..n {
            entries.push(step_entry(&format!("a-{i}"), &format!("call-{i}")));
            entries.push(result_entry(&format!("r-{i}"), &format!("call-{i}"), &format!("result {i}: {}", sized(8_000))));
        }
        entries
    }

    fn edit_entry(id: &str, dropped: &[&str], before: usize, after: usize) -> Entry {
        Entry::Custom(rpi_harness::session::types::CustomEntry {
            base: base(id),
            custom_type: crate::transcript::CONTEXT_EDIT_ENTRY_TYPE.into(),
            data: Some(ContextEdit {
                dropped: dropped.iter().map(|id| (*id).to_owned()).collect(),
                what: if dropped.len() == 1 { "older tool result".to_owned() } else { "older tool results".to_owned() },
                folded: dropped.len(),
                reason: "the first reads are done with".into(),
                tokens_before: before,
                tokens_after: after,
                against: "abc".into(),
            }.data()),
        })
    }

    #[test]
    fn a_recorded_edit_takes_its_ids_out_of_the_window_and_the_file_keeps_them() {
        let mut entries = a_turn_with_results(2);
        let whole = window_entries(&entries, &HistoryPolicy::default());
        entries.push(edit_entry("e-1", &["r-0", "a-0"], 5_000, 1_000));
        let window = window_entries(&entries, &HistoryPolicy::default());
        let ids: Vec<&str> = window.iter().map(Entry::id).collect();
        assert!(!ids.contains(&"r-0") && !ids.contains(&"a-0"), "the named entries are gone from the model's window: {ids:?}");
        assert!(ids.contains(&"e-1"), "the edit's own record is one row in their place: {ids:?}");
        assert!(ids.contains(&"r-1") && ids.contains(&"a-1"), "what it did not name stays: {ids:?}");
        assert_eq!(entries.len(), whole.len() + 1, "the transcript keeps every message and the record");
        assert!(entries.iter().any(|entry| entry.id() == "r-0"), "the dropped result is still in the file");
    }

    #[test]
    fn the_edit_s_row_reads_the_sizes_the_reason_and_the_ids_the_model_dropped() {
        let Entry::Custom(entry) = edit_entry("e-1", &["r-0", "a-0"], 312_000, 96_000) else { panic!("a custom entry") };
        let edit = ContextEdit::of(entry.data.as_ref()).expect("the entry reads back as an edit");
        assert_eq!(edit.line(), "context edited: 2 older tool results folded (312k → 96k); one full-price cache write");
        assert!(edit.detail().contains("the first reads are done with"), "{}", edit.detail());
        let entry = edit_entry("e-2", &["r-0"], 100, 50);
        let Entry::Custom(custom) = &entry else { panic!("a custom entry") };
        let projected = crate::transcript::context_edit_projector()(custom, 0, std::slice::from_ref(&entry));
        assert_eq!(projected.len(), 1, "one row in place of what it dropped");
        let AgentMessage::User(message) = &projected[0] else { panic!("a user message") };
        let text = match &message.content { UserContent::Text(t) => t.clone(), UserContent::Blocks(b) => Content::text_only(b, "\n") };
        assert!(text.starts_with("context edited: 1 older tool result folded (100 → 50)"), "{text}");
        assert!(text.contains("r-0"), "the row names the ids the transcript still has: {text}");
    }

    #[test]
    fn an_edit_is_refused_by_name_for_the_instruction_the_last_results_and_a_receipt() {
        let entries = a_turn_with_results(6);
        let policy = HistoryPolicy::default();
        let config = EditConfig::default();
        let refuse = |ids: &[&str]| edit(&entries, &policy, &config, &ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>(), "older work").unwrap_err();
        assert!(refuse(&["u-1"]).contains("the person's message cannot be dropped"), "{}", refuse(&["u-1"]));
        assert!(refuse(&["u-1"]).contains("the instruction this turn works from"), "the reason names it: {}", refuse(&["u-1"]));
        assert!(refuse(&["r-5"]).contains("cannot be dropped") && refuse(&["r-5"]).contains("the last 4 tool results"), "{}", refuse(&["r-5"]));
        assert!(refuse(&["r-2"]).contains("the last 4 tool results"), "the fourth-newest too: {}", refuse(&["r-2"]));
        assert!(refuse(&["role-prompt"]).contains("the role prompt cannot be dropped"), "{}", refuse(&["role-prompt"]));
        assert!(edit(&entries, &policy, &config, &["r-1".to_owned(), "a-1".to_owned()], "older work").is_ok(), "the fifth-newest is fair game");

        let mut with_receipt = a_turn_with_results(1);
        with_receipt.push(step_entry_with("a-v", "call-v", "./verify.sh"));
        with_receipt.push(result_entry("r-v", "call-v", "3 passed"));
        assert!(is_receipt(&with_receipt, "r-v"), "the result of ./verify.sh is a receipt");
        let refusal = edit(&with_receipt, &policy, &EditConfig { keep_results: 0, ..config }, &["r-v".to_owned()], "old output").unwrap_err();
        assert!(refusal.contains("verification receipt"), "{refusal}");
    }

    #[test]
    fn an_unknown_id_is_refused_naming_what_it_could_not_find() {
        let entries = a_turn_with_results(2);
        let refusal = edit(&entries, &HistoryPolicy::default(), &EditConfig::default(), &["no-such-id".to_owned(), "also-gone".to_owned()], "older work").unwrap_err();
        assert!(refusal.contains("no entry with id `no-such-id`, `also-gone` is in the projected context"), "{refusal}");
        assert!(refusal.contains("The ids it has are:"), "the refusal names the ids it could offer: {refusal}");
    }

    #[test]
    fn an_edit_with_no_ids_answers_what_may_be_cut_and_what_must_stay() {
        let entries = a_turn_with_results(6);
        let listing = edit(&entries, &HistoryPolicy::default(), &EditConfig::default(), &[], "").unwrap_err();
        assert!(listing.contains("Your context is"), "{listing}");
        assert!(listing.contains("of it tool results"), "the window's tool-result spend is shown: {listing}");
        assert!(listing.contains("kept by rule:"), "the kept rows are listed: {listing}");
        assert!(listing.contains("role-prompt"), "the role prompt is one of them, and never cut: {listing}");
        assert!(listing.contains("r-5") && listing.contains("the last 4 tool results"), "the kept results say why: {listing}");
        assert!(listing.contains("you may cut:") && listing.contains("r-1"), "the cuttable ones are named with their ids: {listing}");
    }

    #[test]
    fn an_edit_that_would_leave_too_little_context_is_refused() {
        let entries = a_turn_with_results(6);
        let policy = HistoryPolicy::default();
        let config = EditConfig { min_tokens: 20_000, keep_results: 0, ..EditConfig::default() };
        let ids: Vec<String> = ["r-0", "r-1", "r-2", "r-3"].iter().map(|id| (*id).to_owned()).collect();
        let refusal = edit(&entries, &policy, &config, &ids, "start over").unwrap_err();
        assert!(refusal.contains("under the 20k minimum"), "{refusal}");
        assert!(refusal.contains("instruction still inside it"), "{refusal}");
        assert!(edit(&entries, &policy, &config, &["r-0".to_owned()], "start over").is_ok(), "a smaller cut leaves enough to work from");
    }

    #[test]
    fn an_edit_claims_the_tokens_it_cut_and_the_transcript_hash_it_was_made_against() {
        let entries = a_turn_with_results(6);
        let policy = HistoryPolicy::default();
        let config = EditConfig { keep_results: 0, ..EditConfig::default() };
        let first = edit(&entries, &policy, &config, &["r-0".to_owned(), "a-0".to_owned()], "done with the first read").expect("a fair edit");
        assert_eq!(first.edit.against, transcript_digest(&entries), "the hash is the transcript's");
        assert_eq!(first.edit.against, transcript_digest(&entries), "and it is the same every time it is read");
        let cut = 8_000 + first.edit.tokens_before - edit(&entries, &policy, &config, &["r-1".to_owned(), "a-1".to_owned()], "x").unwrap().edit.tokens_after;
        assert!(first.edit.tokens_after < first.edit.tokens_before, "the claim is smaller: {}", first.edit.tokens_after);
        assert!(first.edit.tokens_before.saturating_sub(first.edit.tokens_after) >= 7_000, "dropping an 8k-token read and its call claims nearly that much: {} -> {}, {cut}", first.edit.tokens_before, first.edit.tokens_after);
        assert!(first.fits, "no stated window: every edit fits");
        let tiny = EditConfig { context_window: 100, ..config };
        assert!(!edit(&entries, &policy, &tiny, &["r-0".to_owned()], "x").unwrap().fits, "a stated window smaller than the context says it does not fit");
    }

    #[test]
    fn the_trim_window_keeps_the_reserve_below_the_hard_limit() {
        let entries = a_turn_with_results(6);
        let policy = HistoryPolicy::default();
        let config = EditConfig { keep_results: 0, context_window: 100_000, reserve_tokens: 16_000, ..EditConfig::default() };
        assert_eq!(config.trim_window(), 84_000);
        let before = edit(&entries, &policy, &config, &[], "").unwrap_err();
        assert!(before.contains("Your context is"), "{before}");
        let outcome = edit(&entries, &policy, &config, &["r-0".to_owned(), "a-0".to_owned()], "the first read is done with").unwrap();
        assert!(outcome.edit.tokens_after < config.trim_window(), "the test's cut lands inside the reserve: {} of {}", outcome.edit.tokens_after, config.trim_window());
        let tight = EditConfig { context_window: 16_500, reserve_tokens: 16_000, ..config };
        assert!(!edit(&entries, &policy, &tight, &["r-0".to_owned(), "a-0".to_owned()], "x").unwrap().fits, "an edit that lands between the trim window and the hard limit does not fit, so the turn stops instead of sending it");
    }

    #[test]
    fn the_plan_and_the_window_count_what_the_edits_cut() {
        let mut entries = a_turn_with_results(2);
        let before = plan(&entries, &HistoryPolicy::default());
        assert!(before.tool_result_tokens >= 16_000, "both results count: {}", before.tool_result_tokens);
        entries.push(edit_entry("e-1", &["r-0", "a-0"], 5_000, 1_000));
        let after = plan(&entries, &HistoryPolicy::default());
        assert!(after.kept_tokens < before.kept_tokens, "the window the meter reports is what the model reads: {} -> {}", before.kept_tokens, after.kept_tokens);
        assert!(after.tool_result_tokens < before.tool_result_tokens, "and its tool-result spend falls with it");
    }
}
