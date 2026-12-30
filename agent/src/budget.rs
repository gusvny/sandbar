#![allow(unreachable_pub)]
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rpi_agent::AgentMessage;
use rpi_harness::session::context::{SessionContextBuildOptions, session_entry_to_context_messages};
use rpi_harness::session::types::Entry;
use rpi_ai::types::Content;
use serde_json::{Value, json};

use crate::history::{self, HISTORY_ENTRY_TYPE, HistoryPolicy, message_tokens, turns_of};
use crate::transcript::{CONTEXT_ENTRY_TYPE, NOTICE_ROLE, USAGE_ENTRY_TYPE};
use crate::trim::{OLD_CALLS, stub_through, Stubs};

pub const SESSION_BUDGET_TOKENS: usize = 150_000;

pub const SESSION_TARGET_TOKENS: usize = SESSION_BUDGET_TOKENS * 9 / 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Answered {
    pub prompt: usize,
    pub raw: usize,
}

impl Answered {
    pub fn new(prompt: usize, raw: usize) -> Option<Self> {
        (prompt > 0 && raw > 0).then_some(Self { prompt, raw })
    }

    pub fn density(&self) -> f64 {
        self.prompt as f64 / self.raw as f64
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SelectionPin {
    pub kept: Vec<String>,
    pub through: String,
    pub stubbed: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub fixed_tokens: usize,
    pub calibration: f64,
    pub measured: Option<usize>,
    pub pin: Option<SelectionPin>,
}

impl Frame {
    pub fn of(fixed_tokens: usize, calibration: Option<f64>) -> Self {
        let calibration = calibration.filter(|c| c.is_finite() && *c > 0.0).unwrap_or(1.0);
        Self { fixed_tokens, calibration, measured: None, pin: None }
    }

    pub fn anchored(self, answered: Answered) -> Self {
        Self { calibration: answered.density(), measured: Some(answered.prompt), ..self }
    }

    pub fn with_pin(mut self, pin: SelectionPin) -> Self {
        self.pin = Some(pin);
        self
    }

    pub fn of_data(data: Option<&Value>) -> Option<Self> {
        let budget = data?.get("budget")?;
        let calibration = budget.get("calibration").and_then(Value::as_f64).filter(|c| c.is_finite() && *c > 0.0)?;
        let pin = budget.get("pin").and_then(|pin| {
            let kept = pin.get("kept")?.as_array()?.iter().filter_map(Value::as_str).map(str::to_owned).collect();
            let through = pin.get("through")?.as_str()?.to_owned();
            let stubbed = pin.get("stubbed").and_then(Value::as_bool).unwrap_or(false);
            Some(SelectionPin { kept, through, stubbed })
        });
        Some(Self { fixed_tokens: budget.get("fixed_tokens").and_then(Value::as_u64)? as usize, calibration, measured: budget.get("measured").and_then(Value::as_u64).filter(|m| *m > 0).map(|m| m as usize), pin })
    }

    pub fn data(&self) -> Value {
        let mut data = json!({ "fixed_tokens": self.fixed_tokens, "calibration": self.calibration, "measured": self.measured });
        if let Some(pin) = &self.pin {
            data["pin"] = json!({ "kept": pin.kept, "through": pin.through, "stubbed": pin.stubbed });
        }
        data
    }

    pub fn estimate(&self, raw: usize) -> usize {
        ((raw as f64) * self.calibration).ceil() as usize
    }

    pub fn select_target(&self) -> usize {
        if self.measured.is_some() || self.pin.is_some() { SESSION_TARGET_TOKENS } else { SESSION_BUDGET_TOKENS }
    }
}

pub fn handed_over_calibration(entries: &[Entry]) -> Option<f64> {
    entries.iter().rev().find_map(|entry| match entry {
        Entry::Custom(custom) if custom.custom_type == USAGE_ENTRY_TYPE => custom.data.as_ref().and_then(|d| d.get("calibration")).and_then(Value::as_f64),
        _ => None,
    })
}

pub fn latest_frame(entries: &[Entry]) -> Option<Frame> {
    entries.iter().rev().find_map(|entry| match entry {
        Entry::Custom(custom) if custom.custom_type == CONTEXT_ENTRY_TYPE => Frame::of_data(custom.data.as_ref()),
        _ => None,
    })
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    pub fixed_tokens: usize,
    pub calibration_milli: i64,
    pub measured: Option<usize>,
    pub raw_estimate: usize,
    pub estimate: usize,
    pub budget: usize,
    pub target: usize,
    pub cut: usize,
    pub stubs: Stubs,
    pub dropped_turns: usize,
    pub stopped_at_protected: bool,
    pub pin: SelectionPin,
}

impl Selection {
    pub fn calibration(&self) -> f64 {
        self.calibration_milli as f64 / 1_000.0
    }

    pub fn trimmed(&self) -> bool {
        self.stubs.count() > 0 || self.dropped_turns > 0
    }

    pub fn data(&self) -> Value {
        json!({
            "budget": self.budget,
            "target": self.target,
            "fixed_tokens": self.fixed_tokens,
            "calibration": self.calibration(),
            "measured": self.measured,
            "raw_estimate": self.raw_estimate,
            "estimate": self.estimate,
            "stubs": { "superseded": self.stubs.superseded.bodies, "old": self.stubs.old.bodies, "quotations": self.stubs.quotations.bodies },
            "dropped_turns": self.dropped_turns,
            "stopped_at_protected": self.stopped_at_protected,
        })
    }
}

pub fn plain_options() -> SessionContextBuildOptions {
    SessionContextBuildOptions { entry_transforms: Vec::new(), entry_projectors: history::entry_projectors() }
}

fn history_tokens(window: &[Entry]) -> usize {
    let options = plain_options();
    window.iter().enumerate().map(|(index, entry)| session_entry_to_context_messages(entry, index, window, &options).iter().map(message_tokens).sum::<usize>()).sum()
}

fn notice_text(entry: &Entry) -> Option<String> {
    match entry {
        Entry::Message(message) => match &message.message {
            AgentMessage::Custom(custom) if custom.role == NOTICE_ROLE => Some(Content::text_only(&custom.content, "\n")),
            _ => None,
        },
        _ => None,
    }
}

pub fn carries_goal_or_handover(text: &str) -> bool {
    text.starts_with("goal set by ") || text.starts_with("goal cleared by ") || (text.starts_with("task ") && text.contains("handed to "))
}

fn calls_of(window: &[Entry]) -> HashMap<String, usize> {
    let mut calls = HashMap::new();
    let mut call = 0usize;
    for entry in window {
        let Entry::Message(message) = entry else { continue };
        let AgentMessage::Assistant(assistant) = &message.message else { continue };
        call += 1;
        for content in &assistant.content {
            if let Content::ToolCall(tool) = content {
                calls.insert(tool.id.clone(), call);
            }
        }
    }
    calls
}

fn protected_notice(entry: &Entry) -> bool {
    notice_text(entry).is_some_and(|text| carries_goal_or_handover(&text))
}

fn protected(entry: &Entry, calls: &HashMap<String, usize>, last_call: usize) -> bool {
    match entry {
        Entry::Custom(custom) => custom.custom_type == HISTORY_ENTRY_TYPE,
        Entry::Message(message) => {
            if protected_notice(entry) {
                return true;
            }
            let AgentMessage::ToolResult(result) = &message.message else { return false };
            calls.get(result.tool_call_id.as_str()).is_some_and(|call| *call > last_call.saturating_sub(OLD_CALLS))
        }
        _ => false,
    }
}

fn stub_entries(window: &[Entry]) -> (Vec<Entry>, Stubs) {
    let indexes: Vec<usize> = window.iter().enumerate().filter_map(|(i, entry)| matches!(entry, Entry::Message(_)).then_some(i)).collect();
    let messages: Vec<AgentMessage> = indexes.iter().map(|&i| match &window[i] {
        Entry::Message(message) => message.message.clone(),
        _ => unreachable!(),
    }).collect();
    let before = messages.clone();
    let (stubbed, stubs) = stub_through(messages);
    let mut out = window.to_vec();
    for (at, &i) in indexes.iter().enumerate() {
        if stubbed[at] != before[at] {
            if let Entry::Message(message) = &mut out[i] {
                message.message = stubbed[at].clone();
            }
        }
    }
    (out, stubs)
}

pub fn select(entries: &[Entry], policy: &HistoryPolicy, frame: Frame) -> (Selection, Vec<Entry>) {
    let budget = SESSION_BUDGET_TOKENS;
    let target = frame.select_target();
    let plan = history::plan(entries, policy);
    let mut window = history::window_entries(entries, policy);
    let carried: Vec<Entry> = entries[..plan.cut.min(entries.len())]
        .iter()
        .filter(|entry| protected_notice(entry) && !history::dropped_ids(entries).contains(entry.id()))
        .cloned()
        .collect();
    if !carried.is_empty() {
        let at = window.iter().position(|entry| !matches!(entry, Entry::Custom(c) if c.custom_type == HISTORY_ENTRY_TYPE)).unwrap_or(window.len());
        let mut with = Vec::with_capacity(window.len() + carried.len());
        with.extend(window.drain(..at));
        with.extend(carried);
        with.extend(window);
        window = with;
    }
    if let Some(pin) = &frame.pin {
        let kept_set: HashSet<&str> = pin.kept.iter().map(String::as_str).collect();
        let positions: HashMap<&str, usize> = entries.iter().enumerate().map(|(i, entry)| (entry.id(), i)).collect();
        let through_pos = positions.get(pin.through.as_str()).copied();
        window.retain(|entry| {
            kept_set.contains(entry.id()) || match (positions.get(entry.id()), through_pos) {
                (Some(at), Some(until)) => *at > until,
                _ => false,
            }
        });
    }
    let mut stubs = Stubs::default();
    let mut dropped_turns = 0usize;
    let mut raw = frame.fixed_tokens.saturating_add(history_tokens(&window));
    let mut estimate = frame.estimate(raw);
    let drop_trigger = if frame.pin.is_some() { target + (budget - target) / 3 } else { target };
    let mut keep_stubs = frame.pin.as_ref().is_some_and(|pin| pin.stubbed);
    if estimate > drop_trigger || keep_stubs {
        let (stubbed, taken) = stub_entries(&window);
        let took = taken.count();
        if took > 0 || keep_stubs {
            window = stubbed;
            raw = frame.fixed_tokens.saturating_add(history_tokens(&window));
            estimate = frame.estimate(raw);
            stubs = taken;
        }
        if took > 0 {
            keep_stubs = true;
        }
    }
    let mut stopped_at_protected = false;
    if estimate > drop_trigger {
        let calls = calls_of(&window);
        let last_call = calls.values().copied().max().unwrap_or(0);
        let turns = turns_of(&window);
        let whole = window.clone();
        let droppable: Vec<bool> = turns
            .iter()
            .enumerate()
            .map(|(k, turn)| k + 1 < turns.len() && !(turn.first..turn.end).any(|i| protected(&window[i], &calls, last_call)))
            .collect();
        let mut kept: Vec<bool> = vec![true; turns.len()];
        while estimate > target {
            let Some(k) = (0..turns.len()).find(|&k| droppable[k] && kept[k]) else { break };
            kept[k] = false;
            dropped_turns += 1;
            window = turns.iter().enumerate().filter(|(j, _)| kept[*j]).flat_map(|(_, turn)| whole[turn.first..turn.end].iter().cloned()).collect();
            raw = frame.fixed_tokens.saturating_add(history_tokens(&window));
            estimate = frame.estimate(raw);
        }
        let present: HashSet<&str> = window.iter().filter_map(|entry| match entry {
            Entry::Message(message) => match &message.message {
                AgentMessage::ToolResult(result) => Some(result.tool_call_id.as_str()),
                _ => None,
            },
            _ => None,
        }).collect();
        stubs = stubs.retained(|id| present.contains(id));
        stopped_at_protected = estimate > target;
    }
    let pin = SelectionPin { kept: window.iter().map(|entry| entry.id().to_owned()).collect(), through: entries.last().map(|entry| entry.id().to_owned()).unwrap_or_default(), stubbed: keep_stubs };
    (Selection { fixed_tokens: frame.fixed_tokens, calibration_milli: (frame.calibration * 1_000.0).round() as i64, measured: frame.measured, raw_estimate: raw, estimate, budget, target, cut: plan.cut, stubs, dropped_turns, stopped_at_protected, pin }, window)
}

pub fn transform_for(frame: Frame, policy: HistoryPolicy) -> rpi_harness::session::context::ContextEntryTransform {
    Arc::new(move |entries: &[Entry]| select(entries, &policy, frame.clone()).1)
}

pub fn projection_with(frame: Frame, policy: HistoryPolicy) -> SessionContextBuildOptions {
    SessionContextBuildOptions { entry_transforms: vec![transform_for(frame, policy)], entry_projectors: history::entry_projectors() }
}

pub fn projection_of(prefix: &[Entry], policy: HistoryPolicy) -> SessionContextBuildOptions {
    match latest_frame(prefix) {
        Some(frame) => projection_with(frame, policy),
        None => history::plain_projection(policy),
    }
}

pub fn project(window: &[Entry]) -> Vec<AgentMessage> {
    rpi_harness::session::context::build_session_context(window, &plain_options()).messages
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::HistoryPolicy;
    use crate::transcript::{CONTEXT_ENTRY_TYPE, NOTICE_ROLE, context_projector};
    use rpi_agent::message::CustomMessage;
    use rpi_ai::types::{Api, AssistantMessage, StopReason, ToolCall, ToolCallType, ToolResultMessage, ToolResultRole, UserContent, UserMessage};

    fn base(id: &str) -> rpi_harness::session::types::EntryBase {
        rpi_harness::session::types::EntryBase { entry_type: "message".into(), id: id.into(), seq: 0, parent_id: None, timestamp: 0 }
    }

    fn sized(tokens: usize) -> String {
        "x".repeat(tokens * 4)
    }

    fn user(id: &str, tokens: usize) -> Entry {
        Entry::Message(rpi_harness::session::types::MessageEntry { base: base(id), message: AgentMessage::User(UserMessage::new(UserContent::Text(sized(tokens)), 0)), terminate: None })
    }

    fn assistant(id: &str, tokens: usize) -> Entry {
        let mut message = AssistantMessage::empty(Api::OpenaiCompletions, "gateway", "model", 0);
        message.content = vec![Content::text(sized(tokens))];
        message.stop_reason = StopReason::Stop;
        Entry::Message(rpi_harness::session::types::MessageEntry { base: base(id), message: AgentMessage::Assistant(Box::new(message)), terminate: None })
    }

    fn context(id: &str) -> Entry {
        Entry::Custom(rpi_harness::session::types::CustomEntry { base: base(id), custom_type: CONTEXT_ENTRY_TYPE.into(), data: Some(json!({"summary": "app: clean"})) })
    }

    fn notice(id: &str, text: &str) -> Entry {
        Entry::Message(rpi_harness::session::types::MessageEntry {
            base: base(id),
            message: AgentMessage::Custom(CustomMessage { role: NOTICE_ROLE.into(), content: vec![Content::text(text)], data: json!({"text": text}), timestamp: 0 }),
            terminate: None,
        })
    }

    fn call(id: &str, name: &str, arguments: Value, tokens: usize) -> Entry {
        let mut message = AssistantMessage::empty(Api::OpenaiCompletions, "gateway", "model", 0);
        message.content = vec![Content::text(sized(tokens)), Content::ToolCall(ToolCall { id: id.into(), kind: ToolCallType, name: name.into(), arguments, thought_signature: None, namespace: None, recorded: None })];
        message.stop_reason = StopReason::ToolUse;
        Entry::Message(rpi_harness::session::types::MessageEntry { base: base(id), message: AgentMessage::Assistant(Box::new(message)), terminate: None })
    }

    fn result(id: &str, text: &str) -> Entry {
        Entry::Message(rpi_harness::session::types::MessageEntry {
            base: base(id),
            message: AgentMessage::ToolResult(Box::new(ToolResultMessage {
                role: ToolResultRole, tool_call_id: id.into(), tool_name: "bash".into(), content: vec![Content::text(text)], details: None, usage: None, added_tool_names: Vec::new(), is_error: false, timestamp: 0,
            })),
            terminate: None,
        })
    }

    fn ids(window: &[Entry]) -> Vec<&str> {
        window.iter().map(Entry::id).collect()
    }

    fn history(turns: usize, tokens_each: usize) -> Vec<Entry> {
        let mut entries = Vec::new();
        for t in 0..turns {
            entries.push(context(&format!("ctx-{t}")));
            entries.push(user(&format!("u-{t}"), tokens_each / 2));
            entries.push(assistant(&format!("a-{t}"), tokens_each / 2));
        }
        entries
    }

    fn entry<'a>(window: &'a [Entry], id: &str) -> &'a Entry {
        window.iter().find(|e| e.id() == id).unwrap_or_else(|| panic!("{id} is in the window: {:?}", ids(window)))
    }

    #[test]
    fn a_session_turn_keeps_its_whole_request_within_the_budget() {
        let mut entries = history(10, 20_000);
        entries.insert(1, notice("goal", "goal set by host: keep the fault suite green"));
        entries.insert(5, notice("handover", "task 261204-abCD: handed to you by host"));
        let policy = HistoryPolicy::default();
        let (selection, window) = select(&entries, &policy, Frame::of(60_000, None));
        assert_eq!(selection.fixed_tokens, 60_000);
        assert!(selection.estimate <= SESSION_BUDGET_TOKENS, "the whole request: {}", selection.estimate);
        assert_eq!(selection.raw_estimate, selection.estimate, "calibration 1: the corrected estimate is the raw one");
        assert!(ids(&window).contains(&"goal") && ids(&window).contains(&"handover"), "the goal and a hand-over never go: {:?}", ids(&window));
        assert!(ids(&window).contains(&"ctx-9") && ids(&window).contains(&"u-9") && ids(&window).contains(&"a-9"), "the newest turn is there");
        assert!(window.iter().position(|e| e.id() == "goal").unwrap() < window.iter().position(|e| e.id() == "ctx-9").unwrap(), "oldest kept first, newest last");
        assert_eq!(selection.stopped_at_protected, false);
        assert!(selection.dropped_turns > 0, "ten turns of 20k and a 60k fixed part are over the budget: {:?}", selection.data());
    }

    #[test]
    fn the_budget_counts_the_whole_request_not_the_history_alone() {
        let entries = history(10, 20_000);
        let policy = HistoryPolicy::default();
        let (small, small_window) = select(&entries, &policy, Frame::of(60_000, None));
        let (large, large_window) = select(&entries, &policy, Frame::of(100_000, None));
        assert!(large_window.len() < small_window.len(), "a 100k fixed part keeps less history than 60k: {} vs {} entries", large_window.len(), small_window.len());
        assert!(large.dropped_turns > small.dropped_turns, "{} vs {} turns dropped", large.dropped_turns, small.dropped_turns);
        assert!(small.estimate <= SESSION_BUDGET_TOKENS && large.estimate <= SESSION_BUDGET_TOKENS, "both are within the budget: {} and {}", small.estimate, large.estimate);
        let tail = ids(&small_window)[ids(&small_window).len() - ids(&large_window).len()..].to_vec();
        assert_eq!(ids(&large_window), tail, "what the larger fixed part keeps is the newest tail of what the smaller keeps");
    }

    #[test]
    fn the_estimate_is_the_provider_s_count_of_its_last_request_moved_by_the_change_since() {
        let entries = history(6, 20_000);
        let policy = HistoryPolicy::default();
        let (plain, plain_window) = select(&entries, &policy, Frame::of(0, None));
        assert_eq!((plain.dropped_turns, plain.stubs.count()), (0, 0), "a raw 120k the provider has not counted is within the budget: untouched");
        assert!(plain.raw_estimate >= 120_000, "{}", plain.raw_estimate);
        assert_eq!(plain_window.len(), entries.len(), "nothing is dropped");
        let (doubled, doubled_window) = select(&entries, &policy, Frame::of(0, Some(2.0)));
        assert_eq!(doubled.calibration(), 2.0);
        assert!(doubled.estimate <= SESSION_BUDGET_TOKENS, "the estimate in the provider's terms selects to the budget: {}", doubled.estimate);
        assert!(doubled.raw_estimate <= 75_000, "half the history goes: {}", doubled.raw_estimate);
        assert!(doubled.dropped_turns > 0 && doubled_window.len() < entries.len());
        assert!(!doubled.stopped_at_protected, "it reached the budget: {}", doubled.data());
        let (sparse, _) = select(&entries, &policy, Frame::of(0, Some(0.5)));
        assert_eq!(sparse.calibration(), 0.5, "where the provider counts half the estimate its count stands: the budget is its tokens");
        assert_eq!((sparse.dropped_turns, sparse.estimate), (0, plain.raw_estimate.div_ceil(2)), "nothing goes for a budget the provider counts at half");
        let (dense, _) = select(&entries, &policy, Frame::of(0, Some(9.0)));
        assert_eq!(dense.calibration(), 9.0, "and where it counts nine times, nine");
        let (kept, _) = select(&history(3, 20_000), &policy, Frame::of(0, Some(2.0)));
        assert_eq!(kept.dropped_turns, 0, "a raw 60k at calibration 2 is 120k: within the budget, untouched");
        assert_eq!((kept.raw_estimate, kept.estimate), (60_085, 120_170), "a raw 60k at calibration 2 is a corrected 120k: within the budget, untouched");
    }

    #[test]
    fn a_frame_anchored_on_an_answered_request_says_its_count_and_moved_by_the_change_since() {
        let answered = Answered::new(204_771, 78_682).unwrap();
        let frame = Frame::of(8_192, None).anchored(answered);
        assert_eq!((frame.calibration, frame.measured), (answered.density(), Some(204_771)));
        assert_eq!(frame.estimate(78_682), 204_771, "the request the provider counted is its count, to the token");
        let moved = |raw: usize| (raw as f64 * answered.density()).ceil() as usize;
        assert_eq!(frame.estimate(78_682 - 20_000), moved(58_682), "what went since is taken off as the provider counted that request");
        assert_eq!(frame.estimate(78_682 + 20_000), moved(98_682), "and what came since is added the same way");
        let read = Frame::of_data(Some(&json!({ "budget": frame.data() }))).unwrap();
        assert_eq!((read.fixed_tokens, read.calibration, read.measured), (8_192, answered.density(), Some(204_771)), "the frame reads back with its anchor");
        let (selection, _) = select(&history(6, 20_000), &HistoryPolicy::default(), frame);
        assert_eq!(selection.data()["measured"], json!(204_771), "the selection says what the provider counted: {}", selection.data());
        assert!(selection.estimate <= SESSION_BUDGET_TOKENS && selection.dropped_turns > 0, "a request the provider counts at 2.6 is selected until its count plus the change fits: {}", selection.data());
        assert_eq!(Answered::new(0, 78_682), None, "a call that came back without a count anchors nothing");
        assert_eq!(Answered::new(204_771, 0), None, "nor does one whose estimate is missing");
    }

    #[test]
    fn a_request_the_provider_has_counted_one_for_is_selected_to_a_tenth_under_the_budget() {
        let entries = history(7, 20_000);
        let policy = HistoryPolicy::default();
        let frame = Frame::of(0, None).anchored(Answered::new(160_000, 100_000).unwrap());
        assert_eq!(SESSION_TARGET_TOKENS, 135_000, "the target is a tenth under the budget");
        assert_eq!(frame.select_target(), 135_000, "a frame standing on a count selects to the budget less its headroom");
        assert_eq!(Frame::of(0, None).select_target(), SESSION_BUDGET_TOKENS, "a frame standing on no count selects to the budget: nothing is known of how the provider counts");
        assert_eq!(Frame::of(0, Some(2.0)).select_target(), SESSION_BUDGET_TOKENS, "nor is a calibration handed over from before request records a count");
        let (anchored, _) = select(&entries, &policy, frame.clone());
        let (plain, _) = select(&entries, &policy, Frame::of(0, Some(1.0)));
        assert_eq!((plain.target, plain.dropped_turns), (150_000, 0), "a raw 140k the provider has not counted is within the budget: untouched");
        assert!(plain.estimate > 135_000 && plain.estimate == plain.raw_estimate, "and over the target: {}", plain.data());
        assert_eq!((anchored.budget, anchored.target, anchored.dropped_turns), (150_000, 135_000, 3), "the same request, counted 1.6 to the agent's one on the last one, gives up three turns: {}", anchored.data());
        assert!(anchored.estimate > SESSION_BUDGET_TOKENS / 2 && anchored.estimate <= 135_000, "its estimate is within the target with a turn's worth of room at most: {}", anchored.data());
        assert_eq!(anchored.estimate, frame.estimate(anchored.raw_estimate), "the estimate is the provider's terms");
        assert_eq!((anchored.data()["budget"].as_u64(), anchored.data()["target"].as_u64()), (Some(150_000), Some(135_000)), "the usage entry says both: {}", anchored.data());
        assert!(!anchored.stopped_at_protected, "it reached the target: {}", anchored.data());
    }

    #[test]
    fn stubs_come_before_dropped_turns() {
        let mut entries = vec![context("ctx-0"), user("u-0", 10)];
        for i in 0..30 {
            let name = if i % 2 == 0 { "read" } else { "bash" };
            let arguments = if name == "read" { json!({"path": "src/a.rs"}) } else { json!({"command": format!("echo {i}")}) };
            entries.push(call(&format!("c-{i}"), name, arguments, 10));
            entries.push(result(&format!("c-{i}"), &format!("output {i}\n{}", "o".repeat(4_000))));
        }
        entries.push(assistant("a-0", 10));
        let policy = HistoryPolicy::default();
        let (selection, window) = select(&entries, &policy, Frame::of(140_000, None));
        assert!(selection.stubs.superseded.bodies + selection.stubs.old.bodies > 0, "superseded and old bodies are stubbed first: {}", selection.data());
        assert!(selection.dropped_turns == 0, "there is only one turn: the stubs are what was taken, and the newest turn never goes: {}", selection.data());
        let stubbed = window.iter().filter(|e| matches!(e, Entry::Message(m) if matches!(&m.message, AgentMessage::ToolResult(r) if r.content.iter().any(|c| matches!(c, Content::Text(t) if t.text.starts_with("[tool result trimmed: ")))))).count();
        assert_eq!(stubbed, selection.stubs.superseded.bodies + selection.stubs.old.bodies, "the usage entry's counts are what the request carries: {stubbed} vs {}", selection.data());
        assert_eq!(selection.stopped_at_protected, selection.estimate > SESSION_BUDGET_TOKENS, "one protected turn: the loop stops there and says so");
        let mut two = history(2, 20_000);
        two.extend(entries.clone());
        let (selection, _) = select(&two, &policy, Frame::of(140_000, None));
        assert!(selection.stubs.count() > 0, "the stubs are taken before any turn goes: {}", selection.data());
        assert!(selection.dropped_turns >= 1, "and then the older turns go until the estimate is within the budget: {}", selection.data());
        assert_eq!(selection.stubs.count(), selection.stubs.superseded.bodies + selection.stubs.old.bodies + selection.stubs.quotations.bodies);
    }

    #[test]
    fn the_meter_shows_the_corrected_context_against_the_budget() {
        let entries = history(3, 20_000);
        let policy = HistoryPolicy::default();
        let history_only = select(&entries, &policy, Frame::of(0, Some(1.0))).0.raw_estimate;
        let (selection, _) = select(&entries, &policy, Frame::of(74_000 - history_only, Some(2.0)));
        assert_eq!(selection.raw_estimate, 74_000, "a raw 74k");
        let meter = crate::transcript::Meter::of_usage(None, Default::default(), Some(selection.estimate as i64), SESSION_BUDGET_TOKENS as i64, 0);
        assert_eq!(meter.line(), "turn 1 · this turn's tokens were not measured · context 148k of a 150k budget · the session's tokens were not measured · 0 s");
    }

    #[test]
    fn a_turn_within_the_budget_selects_what_it_selects_today() {
        let mut entries = history(3, 10_000);
        entries.insert(1, notice("goal", "goal set by host: keep the fault suite green"));
        let policy = HistoryPolicy::default();
        let (selection, window) = select(&entries, &policy, Frame::of(20_000, None));
        assert_eq!((selection.dropped_turns, selection.stubs.count(), selection.trimmed()), (0, 0, false));
        assert_eq!(ids(&window), ids(&history::window_entries(&entries, &policy)), "byte for byte what the rolling window selects today");
        assert_eq!(window, history::window_entries(&entries, &policy));
        assert_eq!(selection.raw_estimate, 20_000 + history_tokens(&window), "the fixed part plus the selected history");
    }

    #[test]
    fn a_transcript_from_before_request_records_carried_estimates_hands_over_its_last_calibration() {
        let usage = |calibration: Option<f64>| Entry::Custom(rpi_harness::session::types::CustomEntry { base: base("u"), custom_type: USAGE_ENTRY_TYPE.into(), data: Some(json!({"calibration": calibration})) });
        assert_eq!(handed_over_calibration(&[usage(None), usage(Some(2.5))]), Some(2.5), "the newest entry that carries one");
        assert_eq!(handed_over_calibration(&[usage(Some(2.5)), usage(None)]), Some(2.5), "an entry that carries none does not hide the newest one that does");
        assert_eq!(handed_over_calibration(&[usage(None)]), None);
        assert_eq!(Frame::of(1_000, None).estimate(50_000), 50_000, "a session the provider has not counted yet estimates as it is");
        assert_eq!(Frame::of(1_000, Some(0.0)).calibration, 1.0, "a zero or a missing number is no calibration");
        assert_eq!(Frame::of(1_000, Some(f64::NAN)).calibration, 1.0);
        assert_eq!(Frame::of(1_000, None).measured, None, "and nothing is measured");
        assert_eq!(Frame::of(1_000, Some(2.0)), Frame::of_data(Some(&json!({"budget": Frame::of(1_000, Some(2.0)).data()}))).unwrap(), "the frame reads back from the context entry");
        assert_eq!(Frame::of_data(Some(&json!({"budget": {"fixed_tokens": 1_000, "calibration": 0.0}}))), None, "a calibration of zero is no frame");
    }

    #[test]
    fn a_tool_result_of_the_last_ten_calls_and_the_goal_keep_their_turn_from_the_drop() {
        let mut entries = history(3, 20_000);
        entries.insert(1, notice("goal", "goal set by host: keep the fault suite green"));
        entries.push(call("c-recent", "bash", json!({"command": "ls"}), 10));
        entries.push(result("c-recent", "recent output"));
        entries.push(context("ctx-3"));
        entries.push(user("u-3", 5));
        entries.push(assistant("a-3", 5));
        let policy = HistoryPolicy::default();
        let (selection, window) = select(&entries, &policy, Frame::of(130_000, None));
        assert!(selection.stopped_at_protected, "the goal's turn and the last call's turn cannot go: {}", selection.data());
        assert!(ids(&window).contains(&"goal") && ids(&window).contains(&"c-recent"), "both stay: {:?}", ids(&window));
        assert!(!ids(&window).contains(&"ctx-1") || !ids(&window).contains(&"ctx-2"), "the turns between them go: {:?}", ids(&window));
        let _ = context_projector();
    }

    #[test]
    fn a_pinned_selection_keeps_its_window_append_only_as_the_anchored_calibration_moves() {
        let mut entries = history(12, 20_000);
        let policy = HistoryPolicy::default();
        let first_frame = Frame { fixed_tokens: 0, calibration: 3.0, measured: Some(300_000), pin: None };
        let (first, first_window) = select(&entries, &policy, first_frame);
        assert!(first.dropped_turns > 0, "the denser frame drops older turns: {}", first.data());

        entries.push(user("u-more", 10_000));
        entries.push(assistant("a-more", 10_000));
        let next_frame = Frame { fixed_tokens: 0, calibration: 2.0, measured: Some(120_000), pin: Some(first.pin.clone()) };
        let read_back = Frame::of_data(Some(&json!({ "budget": next_frame.data() }))).expect("the frame reads back");
        assert_eq!(read_back, next_frame, "the pin round-trips through the recorded budget");

        let (unpinned, unpinned_window) = select(&entries, &policy, Frame { pin: None, ..next_frame.clone() });
        let first_ids = ids(&first_window);
        let unpinned_ids = ids(&unpinned_window);
        assert!(unpinned_ids.iter().any(|id| !first_ids.contains(id)),
            "without the pin the lower calibration picks a different window: {} vs {} turns dropped", unpinned.dropped_turns, first.dropped_turns);

        let (pinned, pinned_window) = select(&entries, &policy, next_frame.clone());
        let pinned_ids = ids(&pinned_window);
        assert!(pinned_ids.starts_with(&first_ids[..]), "the second window extends the first instead of swapping older turns: {:?} vs {:?}", pinned_ids.len(), first_ids.len());
        assert!(pinned.estimate <= pinned.target, "and stays within the turn's target: {}", pinned.data());
        let (rebuilt, rebuilt_window) = select(&entries, &policy, next_frame);
        assert_eq!(rebuilt_window, pinned_window, "the recorded budget rebuilds the same window offline");
        assert_eq!(rebuilt.pin, pinned.pin);
    }

    #[test]
    fn a_pinned_main_turn_window_survives_calibration_oscillation_without_front_turn_drops() {
        let mut entries = history(9, 20_000);
        let policy = HistoryPolicy { window_tokens: 2_000_000, ..Default::default() };
        let (first, first_window) = select(&entries, &policy, Frame { fixed_tokens: 0, calibration: 1.0, measured: Some(135_000), pin: None });
        assert!(first.dropped_turns > 0 && first.estimate <= SESSION_TARGET_TOKENS, "{}", first.data());
        let mut pin = first.pin;
        let mut previous_ids: Vec<String> = first_window.iter().map(|e| e.id().to_owned()).collect();
        for (step, wanted) in [136_000usize, 139_000, 135_500, 139_500, 136_500, 139_000].into_iter().enumerate() {
            entries.push(user(&format!("u-grow-{step}"), 500));
            entries.push(assistant(&format!("a-grow-{step}"), 500));
            let (probe, _) = select(&entries, &policy, Frame { fixed_tokens: 0, calibration: 1.0, measured: Some(135_000), pin: Some(pin.clone()) });
            assert_eq!(probe.dropped_turns, 0, "the probe at calibration 1 is inside the hysteresis band");
            let calibration = wanted as f64 / probe.raw_estimate as f64;
            let (selection, window) = select(&entries, &policy, Frame { fixed_tokens: 0, calibration, measured: Some(wanted), pin: Some(pin.clone()) });
            assert_eq!(selection.dropped_turns, 0, "oscillation at {wanted} must not drop front turns: {}", selection.data());
            assert!((selection.estimate as i64 - wanted as i64).abs() <= 2, "{}", selection.data());
            assert!(selection.estimate > selection.target && selection.estimate < selection.budget);
            assert!(selection.stubs.count() == 0);
            let now_ids: Vec<String> = window.iter().map(|e| e.id().to_owned()).collect();
            assert!(now_ids.starts_with(&previous_ids), "step {step}: the window only grows at the tail");
            let (unpinned, _) = select(&entries, &policy, Frame { fixed_tokens: 0, calibration, measured: Some(wanted), pin: None });
            assert!(unpinned.dropped_turns > 0, "without hysteresis the same estimate over the target drops front turns: {}", unpinned.data());
            pin = selection.pin;
            previous_ids = now_ids;
        }
        entries.push(user("u-cross", 40_000));
        let (crossed, _) = select(&entries, &policy, Frame { fixed_tokens: 0, calibration: 1.0, measured: Some(140_000), pin: Some(pin) });
        assert!(crossed.estimate <= crossed.target && (crossed.dropped_turns > 0 || crossed.raw_estimate > SESSION_BUDGET_TOKENS), "crossing the budget still trims down to the target: {}", crossed.data());
    }

    #[test]
    fn a_pinned_tool_result_window_does_not_flip_stubs_on_small_jitter_and_keeps_stubs_once_taken() {
        let mut entries = vec![context("ctx-0"), user("u-0", 10)];
        for i in 0..36 {
            entries.push(call(&format!("c-{i}"), "read", json!({ "path": format!("src/{i}.rs") }), 5));
            entries.push(result(&format!("c-{i}"), &"o".repeat(16_000)));
        }
        entries.push(assistant("a-0", 10));
        let policy = HistoryPolicy { window_tokens: 2_000_000, ..Default::default() };
        let (_, first_window) = select(&entries, &policy, Frame { fixed_tokens: 0, calibration: 1.0, measured: Some(135_000), pin: None });
        let pin = SelectionPin { kept: first_window.iter().map(|e| e.id().to_owned()).collect(), through: entries.last().unwrap().id().to_owned(), stubbed: false };
        let (probe, _) = select(&entries, &policy, Frame { fixed_tokens: 0, calibration: 0.5, measured: Some(135_000), pin: Some(pin.clone()) });
        let mut expected_items: Option<Vec<crate::request::Item>> = None;
        for wanted in [136_000usize, 134_600, 137_200, 135_100] {
            let calibration = wanted as f64 / probe.raw_estimate as f64;
            let (selection, window) = select(&entries, &policy, Frame { fixed_tokens: 0, calibration, measured: Some(wanted), pin: Some(pin.clone()) });
            assert_eq!((selection.stubs.count(), selection.dropped_turns), (0, 0), "pre-stub estimate {wanted} is inside the band: {}", selection.data());
            let items = crate::request::items_of(&window, &plain_options());
            if let Some(expected) = &expected_items {
                assert_eq!(&items, expected, "same stays {}", expected.len());
            } else {
                expected_items = Some(items);
            }
        }

        let (stubbed, stubbed_window) = select(&entries, &policy, Frame { fixed_tokens: 0, calibration: 141_500.0 / probe.raw_estimate as f64, measured: Some(141_500), pin: Some(pin.clone()) });
        assert!(stubbed.stubs.count() > 0 && stubbed.pin.stubbed && stubbed.dropped_turns == 0, "crossing the band trims via stubs and latches the pin: {}", stubbed.data());
        let pre_stub = SelectionPin { stubbed: false, ..stubbed.pin.clone() };
        let back_calibration = 136_000.0 / probe.raw_estimate as f64;
        let (latched, latched_window) = select(&entries, &policy, Frame { fixed_tokens: 0, calibration: back_calibration, measured: Some(136_000), pin: Some(stubbed.pin.clone()) });
        assert_eq!(latched.stubs.count(), stubbed.stubs.count(), "a latched pin does not un-stub on the way back into the band: {}", latched.data());
        assert_eq!(crate::request::items_of(&latched_window, &plain_options()), crate::request::items_of(&stubbed_window, &plain_options()));
        let (unlatched, unlatched_window) = select(&entries, &policy, Frame { fixed_tokens: 0, calibration: back_calibration, measured: Some(136_000), pin: Some(pre_stub) });
        assert_eq!(unlatched.stubs.count(), 0, "without the latch the same estimate un-stubs: {}", unlatched.data());
        assert_ne!(crate::request::items_of(&unlatched_window, &plain_options()), crate::request::items_of(&latched_window, &plain_options()));
    }

    #[test]
    fn a_pinned_frame_without_an_anchor_still_has_a_hysteresis_band_below_the_budget() {
        let entries = history(12, 20_000);
        let policy = HistoryPolicy { window_tokens: 2_000_000, ..Default::default() };
        let (pin, _) = {
            let (_, window) = select(&entries, &policy, Frame { fixed_tokens: 0, calibration: 1.0, measured: Some(135_000), pin: None });
            (SelectionPin { kept: window.iter().map(|e| e.id().to_owned()).collect(), through: entries.last().unwrap().id().to_owned(), stubbed: false }, window)
        };
        let (raw_probe, _) = select(&entries, &policy, Frame { fixed_tokens: 0, calibration: 1.0, measured: None, pin: Some(pin.clone()) });
        let (selection, _) = select(&entries, &policy, Frame { fixed_tokens: 0, calibration: 138_000.0 / raw_probe.raw_estimate as f64, measured: None, pin: Some(pin) });
        assert_eq!(selection.target, SESSION_TARGET_TOKENS);
        assert!((selection.estimate as i64 - 138_000).abs() <= 2 && selection.estimate < selection.budget, "{}", selection.data());
        assert_eq!(selection.dropped_turns, 0, "a handed-over calibration with a pin still rides out the band: {}", selection.data());
        assert_eq!(Frame { fixed_tokens: 0, calibration: 1.0, measured: None, pin: None }.select_target(), SESSION_BUDGET_TOKENS);
    }
}
