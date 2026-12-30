use std::collections::HashSet;
use std::sync::Arc;

use rpi_agent::{AgentMessage, AgentTool};
use rpi_ai::types::{Api, AssistantMessage, Content, StopReason, ToolCall, ToolCallType, ToolResultMessage, UserContent, UserMessage};
use rpi_harness::session::memory::{InMemorySessionStorage, SystemClock};
use rpi_harness::session::session::{DefaultIdGenerator, Session as HarnessSession};
use rpi_harness::session::types::{Entry, EntryOrder, EntryQuery, SessionMetadata};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::super::{EXIT_KEY, Exits, Ground, LISTING_ARGUMENT, NEXT_TOOL_RESULTS_TOKENS, OLD_CALLS, TRIM_ENTRY_TYPE, Trim, TrimState, before_call, before_call_with, bodies_of, estimate_of, plan_of, primary_argument};
use super::*;

const SYSTEM: usize = 10;

const EXIT_COMMAND: &str = "cargo test";

const EXIT: &str = "job 1 finished · exit 0 · last 1 line:\nok";

const BIG: u64 = 1_000_000;

const OUTPUT: u64 = 384_000;

fn user(text: &str) -> AgentMessage {
    AgentMessage::User(UserMessage::new(UserContent::Text(text.into()), 0))
}

fn assistant(content: Vec<Content>, stop: StopReason) -> AgentMessage {
    let mut message = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "glm-5.4", 0);
    message.content = content;
    message.stop_reason = stop;
    AgentMessage::Assistant(Box::new(message))
}

fn call(id: &str, name: &str, arguments: Value) -> AgentMessage {
    assistant(vec![Content::ToolCall(ToolCall { id: id.into(), kind: ToolCallType, name: name.into(), arguments, thought_signature: None, namespace: None, recorded: None })], StopReason::ToolUse)
}

fn text_step(text: &str) -> AgentMessage {
    assistant(vec![Content::text(text)], StopReason::Stop)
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

fn texts(messages: &[AgentMessage]) -> Vec<String> {
    messages.iter().map(text_of_message).collect()
}

fn tokens_of(messages: &[AgentMessage]) -> Vec<usize> {
    messages.iter().map(crate::history::message_tokens).collect()
}

const BRIEF: usize = 0;
const WRITE: usize = 1;
const READ: usize = 3;
const STEER: usize = 5;
const JOB_EXIT: usize = 6;
const TEXT: usize = 7;
const NEWEST: usize = 8;

fn round_messages() -> Vec<AgentMessage> {
    let mut messages = vec![user("the brief and the spec")];
    messages.extend(step("w1", "write", json!({"path": "src/a.rs", "content": "new"}), "wrote src/a.rs"));
    messages.extend(step("r1", "read", json!({"path": "notes.txt"}), "first line of the notes\nsecond line"));
    messages.push(user("a person's steer: do not touch the tests"));
    messages.push(user(EXIT));
    messages.push(text_step("Waiting for the job to end."));
    messages.extend(step("r2", "read", json!({"path": "calc.py"}), "def add(a, b):"));
    messages
}

fn record(messages: &[AgentMessage], job_exits: &[usize]) -> Record {
    Record {
        messages: messages.iter().enumerate().map(|(i, message)| (format!("e{i}"), message.clone())).collect(),
        exits: job_exits.iter().map(|&i| (format!("e{i}"), EXIT_COMMAND.to_owned())).collect(),
    }
}

fn the_layout(messages: &[AgentMessage], job_exits: &[usize]) -> Layout {
    let record = record(messages, job_exits);
    layout_of(messages, &ids_of(&record, messages), &record)
}

struct Live {
    state: Arc<TrimState>,
    session: HarnessSession,
    ids: Vec<String>,
}

async fn a_live_round(messages: Vec<AgentMessage>, job_exits: &[usize], window: u64, output: u64) -> Live {
    let storage = InMemorySessionStorage::new(SessionMetadata { id: "round".into(), created_at: 0, parent_session_id: None }, Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new()));
    let session = HarnessSession::new(Arc::new(storage), None);
    let mut ids = Vec::with_capacity(messages.len());
    for (at, message) in messages.iter().enumerate() {
        ids.push(session.append_message(message.clone()).await.unwrap());
        if let Some(n) = job_exits.iter().position(|&i| i == at) {
            session.append_custom_entry(crate::jobs::JOB_ENTRY_TYPE, Some(json!({ "entry_id": ids[at], "id": n + 1, "command": EXIT_COMMAND, "status": "delivered" }))).await.unwrap();
        }
    }
    let state = TrimState::new(SYSTEM, window, output);
    state.set_session(&session);
    Live { state, session, ids }
}

async fn run(tool: &dyn AgentTool, params: Value) -> String {
    let out = tool.execute("c", params, CancellationToken::new(), Arc::new(|_| {})).await.unwrap();
    out.content.iter().filter_map(|c| match c { rpi_agent::TextContentOrImage::Text(t) => Some(t.text.clone()), _ => None }).collect::<Vec<_>>().join("\n")
}

async fn trims_of(session: &HarnessSession) -> Vec<Trim> {
    let entries = session.find_entries(&EntryQuery { order: Some(EntryOrder::OldestFirst), ..Default::default() }).await.unwrap();
    entries.iter().filter_map(|entry| match entry {
        Entry::Custom(custom) if custom.custom_type == TRIM_ENTRY_TYPE => Trim::of(custom.data.as_ref()),
        _ => None,
    }).collect()
}

fn listing_line(id: &str, kind: &str, first_line: &str, tokens: usize, after: usize) -> String {
    format!("{id} · {kind} · {first_line} · {tokens} tokens · after: {after}")
}

#[test]
fn a_round_lists_only_what_it_may_drop_with_its_size_and_what_a_cut_rebills() {
    let messages = round_messages();
    let layout = the_layout(&messages, &[JOB_EXIT]);
    let listing = listing_of(&layout);
    let tokens = tokens_of(&messages);
    let after_of = |end: usize| tokens[end..].iter().sum::<usize>();
    assert_eq!(listing.listed.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(), vec!["e3", "e6", "e7"], "the read with the step that called for it, the job exit and the text-only step:\n{}", listing_text(&listing));
    assert_eq!(listing.left_out, 0);
    let read = &listing.listed[0];
    assert_eq!((read.kind, read.results, read.tokens, read.after), (Kind::ToolResult, 1, tokens[READ] + tokens[READ + 1], after_of(STEER)), "a step and its result are one entry, sized together");
    assert_eq!((listing.listed[1].kind, listing.listed[1].tokens, listing.listed[1].after), (Kind::JobExit, tokens[JOB_EXIT], after_of(TEXT)));
    assert_eq!((listing.listed[2].kind, listing.listed[2].tokens, listing.listed[2].after), (Kind::AssistantStep, tokens[TEXT], after_of(NEWEST)));
    let kept: Vec<&str> = layout.items.iter().filter_map(|item| item.kept.as_deref()).collect();
    assert_eq!(kept, [BRIEF_KEPT, "it holds the latest state of src/a.rs", PERSON_KEPT, STEP_KEPT], "the brief, the latest write of a changed file, a person's steer and the step the model is on");
    assert_eq!(layout.items.iter().find(|item| item.at == STEER).map(|item| item.kind), Some(Kind::Person));
    let text = listing_text(&listing);
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[0].starts_with(LISTING_LEAD), "{text}");
    assert_eq!(lines[1], listing_line("e3", "tool result", "first line of the notes", tokens[READ] + tokens[READ + 1], after_of(STEER)));
    assert_eq!(lines[2], listing_line("e6", "job exit", "job 1 finished · exit 0 · last 1 line:", tokens[JOB_EXIT], after_of(TEXT)));
    assert_eq!(lines[3], listing_line("e7", "assistant step", "Waiting for the job to end.", tokens[TEXT], after_of(NEWEST)));
    assert_eq!(lines.len(), 4, "{text}");
    for hidden in ["e0", "e1", "e2", "e5", "e8", "e9", "wrote src/a.rs", "person's steer", "def add"] {
        assert!(!text.contains(hidden), "protected content is never listed: {text}");
    }
    let long = "x".repeat(400);
    assert_eq!(first_line(&long).chars().count(), FIRST_LINE_CHARS, "a first line is cut at 80 characters");
    assert_eq!(first_line("\n\n  trimmed first line  \nsecond"), "trimmed first line");
    assert_eq!(first_line("\n \n"), "(no text)");

    let mut many = vec![user("the brief and the spec")];
    for i in 0..45 {
        let body = if i % 9 == 0 { "tiny".to_owned() } else { format!("output {i}\n{}", "o".repeat(400 + 4 * i)) };
        many.extend(step(&format!("s{i}"), "bash", json!({"command": format!("echo {i}")}), &body));
    }
    let layout = the_layout(&many, &[]);
    let listing = listing_of(&layout);
    let mut droppable: Vec<(usize, usize, &str)> = layout.items.iter().filter(|item| item.kept.is_none()).map(|item| (item.tokens, item.at, item.id.as_str())).collect();
    assert_eq!(droppable.len(), 44, "every step but the newest is droppable");
    droppable.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let shown: std::collections::BTreeSet<&str> = droppable[..LISTED_ENTRIES].iter().map(|(_, _, id)| *id).collect();
    let left: std::collections::BTreeSet<&str> = droppable[LISTED_ENTRIES..].iter().map(|(_, _, id)| *id).collect();
    assert_eq!(left, ["e1", "e19", "e55", "e73"].into_iter().collect(), "the four smallest of the five tiny results are left out, the first of them being the one shown");
    assert_eq!((listing.listed.len(), listing.left_out), (LISTED_ENTRIES, 4));
    assert_eq!(listing.listed.iter().map(|item| item.id.as_str()).collect::<std::collections::BTreeSet<_>>(), shown, "the 40 largest, in the order of the context");
    assert!(listing.listed.windows(2).all(|w| w[0].at < w[1].at));
    let text = listing_text(&listing);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), LISTED_ENTRIES + 2, "{text}");
    assert_eq!(lines.last(), Some(&"… and 4 smaller entries not listed"));
    let big = layout.items.iter().find(|item| item.id == "e3").unwrap();
    assert_eq!(lines[1], listing_line("e3", "tool result", "output 1", big.tokens, big.after).as_str());
    assert!(!text.contains("e89"), "the newest step is not listed: {text}");
}

#[tokio::test]
async fn a_drop_removes_the_entries_from_the_next_request_and_records_it() {
    let mut messages = vec![user("the brief and the spec")];
    for i in 0..6 {
        messages.extend(step(&format!("n{i}"), "bash", json!({"command": format!("cat notes{i}")}), &format!("notes of the round {i}\n{}", "n".repeat(4_000))));
    }
    let live = a_live_round(messages.clone(), &[], BIG, OUTPUT).await;
    let tool = live.state.context_edit();
    assert_eq!(tool.schema().name, "context_edit");
    let listing = run(tool.as_ref(), json!({})).await;
    assert!(listing.starts_with(LISTING_LEAD) && listing.contains(&format!("{} · tool result · notes of the round 4", live.ids[9])) && !listing.contains(&live.ids[11]), "the newest step is not listed:\n{listing}");
    assert!(run(tool.as_ref(), json!({"ids": [], "reason": "x"})).await.starts_with(LISTING_LEAD), "no ids is the listing, whatever else is passed");
    let reason = "the notes are read; their bodies are dead weight now";
    let answer = run(tool.as_ref(), json!({"ids": [live.ids[7].as_str(), live.ids[9].as_str()], "reason": reason})).await;
    assert!(answer.starts_with("Dropped 2 entries from your context from your next call on ("), "{answer}");
    assert!(answer.contains(&format!("`{}` (tool result: notes of the round 3)", live.ids[7])) && answer.contains(&format!("`{}` (tool result: notes of the round 4)", live.ids[9])), "{answer}");
    let out = live.state.before(messages.clone()).await;
    let kept: Vec<AgentMessage> = messages.iter().enumerate().filter(|(i, _)| !(7..=10).contains(i)).map(|(_, message)| message.clone()).collect();
    assert_eq!(out.messages, kept, "the next request lacks exactly those two, each with the step that called for it, and everything else in order");
    assert_eq!(out.estimate, estimate_of(SYSTEM, &kept));
    assert!(out.trim.is_none(), "the floor added nothing: {:?}", out.trim);
    assert_eq!(live.state.report(), json!({"count": 1, "grounds": ["self"]}), "the report counts one self trim");
    let trims = trims_of(&live.session).await;
    assert_eq!(trims.len(), 1, "one record on the transcript");
    assert_eq!(trims[0].ground, Ground::SelfTrim);
    assert_eq!(trims[0].ids, vec![live.ids[7].clone(), live.ids[8].clone(), live.ids[9].clone(), live.ids[10].clone()], "the ids dropped: the two named steps, with the results they called for");
    assert_eq!(trims[0].reason, reason);
    assert_eq!((trims[0].before, trims[0].after), (estimate_of(SYSTEM, &messages), estimate_of(SYSTEM, &messages) - tokens_of(&messages)[7..11].iter().sum::<usize>()));
    assert_eq!(trims[0].line(), format!("context trimmed by the model: {} → {}; 4 entries dropped ({}, {}, {}, {}) — {reason}", crate::history::tokens_short(trims[0].before), crate::history::tokens_short(trims[0].after), live.ids[7], live.ids[8], live.ids[9], live.ids[10]));
    let again = run(tool.as_ref(), json!({"ids": [live.ids[7].as_str()], "reason": "again"})).await;
    assert!(again.starts_with("Nothing to drop. `") && again.contains(&format!("`{}` was dropped earlier in this round, and a drop is final.", live.ids[7])), "{again}");
    let both = run(tool.as_ref(), json!({"ids": [live.ids[7].as_str(), live.ids[3].as_str()], "reason": "one more"})).await;
    assert!(both.starts_with("Dropped 1 entry") && both.ends_with(&format!("`{}` was dropped earlier in this round, and a drop is final.", live.ids[7])), "{both}");
    assert_eq!(live.state.report(), json!({"count": 2, "grounds": ["self"]}));
    let view = live.state.project(&record_of_session(&live.session).await.unwrap(), messages.clone());
    assert!(view.ids.iter().all(|id| !id.is_empty()), "every entry left in the context is still told from the transcript: {:?}", view.ids);
    assert_eq!(view.messages.len(), messages.len() - 6);
    let record = Record { messages: (0..200).map(|i| (format!("r{i}"), user(&format!("line {i}")))).collect(), exits: Default::default() };
    let sparse = vec![user("line 0"), user("line 150"), user("line 199")];
    assert_eq!(ids_of(&record, &sparse), vec!["r0", "r150", "r199"], "a context that lacks more than a screen of entries still lines up with the transcript");
    assert_eq!(ids_of(&record, &[user("line 0"), text_step("not on record"), user("line 199")]), vec!["r0", "", "r199"], "a message the transcript does not hold has no id: it is kept and never listed");
}

#[tokio::test]
async fn the_floor_estimates_what_the_model_kept() {
    let notes = |i: usize| format!("notes of the round {i}\n{}", "n".repeat(4_000));
    let mut messages = vec![user("the brief and the spec")];
    for i in 0..6 {
        messages.extend(step(&format!("n{i}"), "bash", json!({"command": "cat notes"}), &notes(i)));
    }
    let plain = before_call(SYSTEM, messages.clone(), &HashSet::new(), BIG, OUTPUT);
    assert_eq!(plain.trim.as_ref().map(|trim| trim.ground), Some(Ground::DeadWeight), "without the model's drop the floor counts the earlier reads as dead weight");
    let live = a_live_round(messages.clone(), &[], BIG, OUTPUT).await;
    let tool = live.state.context_edit();
    let ids: Vec<String> = (0..5).map(|i| live.ids[1 + 2 * i].clone()).collect();
    assert!(run(tool.as_ref(), json!({"ids": ids, "reason": "the earlier reads are superseded by the last"})).await.starts_with("Dropped 5 entries"), "a step's own id names the step with its result");
    let kept: Vec<AgentMessage> = messages[..1].iter().chain(messages[11..].iter()).cloned().collect();
    let out = live.state.before(messages.clone()).await;
    assert!(out.trim.is_none(), "the dropped entries are neither stubbed nor counted as dead weight: {:?}", out.trim.map(|trim| trim.line()));
    assert_eq!(out.messages, kept);
    assert_eq!(out.estimate, estimate_of(SYSTEM, &kept), "the estimate is of the request after the drops");
    assert!(texts(&out.messages).iter().all(|text| !text.contains("tool result trimmed")));
    assert_eq!(live.state.report(), json!({"count": 1, "grounds": ["self"]}), "the floor added no trim of its own");

    let mut messages = vec![user("the brief and the spec")];
    for i in 0..16 {
        messages.extend(step(&format!("n{i}"), "bash", json!({"command": format!("cat notes{i}")}), &notes(i)));
    }
    let (window, output) = (30_000u64, 4_000u64);
    let plain = before_call(SYSTEM, messages.clone(), &HashSet::new(), window, output);
    assert_eq!(plain.trim.as_ref().map(|trim| trim.ground), Some(Ground::Cap), "the whole request would cross the window: 16k of reads and the output allowance and the room are past 30k");
    let live = a_live_round(messages.clone(), &[], window, output).await;
    let tool = live.state.context_edit();
    let ids: Vec<String> = (0..7).map(|i| live.ids[1 + 2 * i].clone()).collect();
    run(tool.as_ref(), json!({"ids": ids, "reason": "the earlier reads are superseded by the last"})).await;
    let kept: Vec<AgentMessage> = messages[..1].iter().chain(messages[15..].iter()).cloned().collect();
    let out = live.state.before(messages.clone()).await;
    assert!(out.trim.is_none(), "what the model kept is under both grounds: {:?}", out.trim.map(|trim| trim.line()));
    assert_eq!(out.messages, kept);
    assert_eq!(out.estimate, estimate_of(SYSTEM, &kept));
    assert!(out.estimate + output as usize + NEXT_TOOL_RESULTS_TOKENS as usize <= window as usize, "under the window less the room");
}

#[test]
fn a_new_listing_supersedes_the_old_one() {
    assert_eq!(primary_argument("context_edit", &json!({})), Some(LISTING_ARGUMENT.to_owned()));
    assert_eq!(primary_argument("context_edit", &json!({"ids": [], "reason": "x"})), Some(LISTING_ARGUMENT.to_owned()), "a call with no ids asks for the listing");
    assert_eq!(primary_argument("context_edit", &json!({"ids": ["e4"], "reason": "x"})), None, "a drop is never a duplicate of another");
    let listing = format!("{LISTING_LEAD}\n{}", (0..40).map(|i| format!("e{i} · tool result · line {i} of the listing · 100 tokens · after: 1")).collect::<Vec<_>>().join("\n"));
    let mut messages = vec![user("the brief and the spec")];
    messages.extend(step("l1", "context_edit", json!({}), &listing));
    messages.extend(step("x", "bash", json!({"command": "ls"}), "one file"));
    messages.extend(step("l2", "context_edit", json!({}), &listing));
    messages.extend(step("l3", "context_edit", json!({}), &listing));
    messages.extend(step("last", "bash", json!({"command": "pwd"}), "/work"));
    let bodies = bodies_of(&messages, &Exits::default());
    let plan = plan_of(&bodies, 5);
    assert_eq!(plan.superseded.iter().map(|&i| bodies[i].id.as_str()).collect::<Vec<_>>(), vec!["l1", "l2"], "the two earlier listings are superseded by the later one, the same tool with the same argument");
    assert!(plan.old.is_empty());
    let out = before_call(SYSTEM, messages.clone(), &HashSet::new(), BIG, OUTPUT);
    let trim = out.trim.expect("the two superseded listings are more than half of the request");
    assert_eq!((trim.ground, trim.superseded.bodies), (Ground::DeadWeight, 2));
    let after = texts(&out.messages);
    assert!(after[2].starts_with("[tool result trimmed: Entries you may drop") && after[6].starts_with("[tool result trimmed: Entries you may drop"), "the floor stubs the old listings as dead weight: {:?}", &after[1..7]);
    assert_eq!(after[8], listing, "the newest listing stays whole");
    assert_eq!((after[4].as_str(), after[0].as_str()), ("one file", "the brief and the spec"));
}

#[tokio::test]
async fn a_protected_or_unknown_id_drops_nothing() {
    let messages = round_messages();
    let live = a_live_round(messages.clone(), &[JOB_EXIT], BIG, OUTPUT).await;
    let tool = live.state.context_edit();
    let brief = run(tool.as_ref(), json!({"ids": [live.ids[BRIEF].as_str()], "reason": "drop the brief"})).await;
    assert!(brief.starts_with("context_edit refused:") && brief.contains(&format!("`{}` cannot be dropped: {BRIEF_KEPT}", live.ids[BRIEF])) && brief.ends_with("nothing was dropped"), "{brief}");
    let unknown = run(tool.as_ref(), json!({"ids": ["no-such-entry"], "reason": "drop it"})).await;
    assert!(unknown.starts_with("context_edit refused:") && unknown.contains("`no-such-entry` is not an entry you may drop") && unknown.ends_with("nothing was dropped"), "{unknown}");
    let mixed = run(tool.as_ref(), json!({"ids": [live.ids[READ].as_str(), live.ids[STEER].as_str(), live.ids[WRITE].as_str(), "nope"], "reason": "drop these"})).await;
    assert!(mixed.contains(&format!("`{}` cannot be dropped: {PERSON_KEPT}", live.ids[STEER])) && mixed.contains(&format!("`{}` cannot be dropped: it holds the latest state of src/a.rs", live.ids[WRITE])) && mixed.contains("`nope` is not an entry you may drop"), "{mixed}");
    assert!(!mixed.contains(&format!("`{}`", live.ids[READ])), "a droppable id beside a protected one is not refused, but nothing goes: {mixed}");
    let no_reason = run(tool.as_ref(), json!({"ids": [live.ids[READ].as_str()]})).await;
    assert!(no_reason.starts_with("context_edit refused:") && no_reason.contains("one-line reason") && no_reason.ends_with("nothing was dropped"), "{no_reason}");
    assert!(live.state.dropped().is_empty());
    assert_eq!(live.state.report(), json!({"count": 0, "grounds": []}));
    assert!(trims_of(&live.session).await.is_empty(), "no record");
    let out = live.state.before(messages.clone()).await;
    assert_eq!(out.messages, messages, "the request is what it was");
}

#[tokio::test]
async fn a_job_exit_is_droppable_and_a_steer_is_protected() {
    let messages = round_messages();
    let live = a_live_round(messages.clone(), &[JOB_EXIT], BIG, OUTPUT).await;
    let tool = live.state.context_edit();
    let listing = run(tool.as_ref(), json!({})).await;
    assert!(listing.contains(&format!("{} · job exit · job 1 finished", live.ids[JOB_EXIT])), "a job exit is listed like a tool result:\n{listing}");
    assert!(!listing.contains(&live.ids[STEER]), "a person's steer is never listed: {listing}");
    let steer = run(tool.as_ref(), json!({"ids": [live.ids[STEER].as_str()], "reason": "the steer is spent"})).await;
    assert!(steer.starts_with("context_edit refused:") && steer.contains(&format!("`{}` cannot be dropped: {PERSON_KEPT}", live.ids[STEER])) && steer.ends_with("nothing was dropped"), "{steer}");
    assert!(live.state.dropped().is_empty() && trims_of(&live.session).await.is_empty());
    let exit = run(tool.as_ref(), json!({"ids": [live.ids[JOB_EXIT].as_str()], "reason": "the job's output is in its status result"})).await;
    assert!(exit.starts_with("Dropped 1 entry from your context") && exit.contains(&format!("`{}` (job exit: job 1 finished", live.ids[JOB_EXIT])), "{exit}");
    let out = live.state.before(messages.clone()).await;
    let kept: Vec<AgentMessage> = messages.iter().enumerate().filter(|(i, _)| *i != JOB_EXIT).map(|(_, message)| message.clone()).collect();
    assert_eq!(out.messages, kept, "the exit is gone from the next request and the steer stays byte-identical");
    assert_eq!(out.estimate, estimate_of(SYSTEM, &kept));
    let trims = trims_of(&live.session).await;
    assert_eq!((trims.len(), trims[0].ground, trims[0].ids.clone()), (1, Ground::SelfTrim, vec![live.ids[JOB_EXIT].clone()]));

    let big_exit = |n: usize| format!("job {n} finished · exit 0 · last 40 lines of 64:\n{}", "l".repeat(2_000));
    let mut long = vec![user("the brief and the spec")];
    let mut exits_at = Vec::new();
    for n in 1..=5 {
        long.extend(step(&format!("j{n}"), "bash", json!({"command": EXIT_COMMAND}), &format!("job {n} started · still running · 0 lines so far")));
        exits_at.push(long.len());
        long.push(user(&big_exit(n)));
    }
    let steer_at = long.len();
    long.push(user("a person's steer: keep going"));
    for i in 0..OLD_CALLS + 2 {
        long.extend(step(&format!("e{i}"), "bash", json!({"command": format!("echo {i}")}), "ok"));
    }
    let exits: Exits = exits_at.iter().map(|&at| (at, (format!("e{at}"), EXIT_COMMAND.to_owned()))).collect();
    let bodies = bodies_of(&long, &exits);
    let last_call = long.iter().filter(|message| matches!(message, AgentMessage::Assistant(_))).count();
    let plan = plan_of(&bodies, last_call);
    let id = |at: usize| format!("{EXIT_KEY}e{at}");
    assert!(exits_at[..4].iter().all(|&at| plan.superseded.iter().any(|&i| bodies[i].id == id(at))), "an exit is superseded by a later run of the same command: {:?}", plan);
    assert!(plan.superseded.iter().all(|&i| bodies[i].id != id(exits_at[4])) && plan.old.iter().any(|&i| bodies[i].id == id(exits_at[4])), "the last exit of the command is only old, {:?} {:?}", plan.superseded, plan.old);
    assert!(bodies.iter().all(|body| !body.text.contains("steer")), "a person's steer is not a body the floor may take");
    let out = before_call_with(SYSTEM, long.clone(), &HashSet::new(), BIG, OUTPUT, &exits);
    let trim = out.trim.expect("the superseded exits are more than half of the request");
    assert_eq!(trim.ground, Ground::DeadWeight);
    let after = texts(&out.messages);
    assert!(exits_at[..4].iter().any(|&at| after[at].starts_with("[tool result trimmed: job ")), "the floor stubs an exit like a tool result: {:?}", &after[exits_at[0]..exits_at[0] + 1]);
    assert_eq!((after[steer_at].as_str(), after[0].as_str()), ("a person's steer: keep going", "the brief and the spec"), "the steer and the brief stay byte-identical");
    let plain = before_call(SYSTEM, long.clone(), &HashSet::new(), BIG, OUTPUT);
    assert!(plain.trim.is_none(), "told by shape alone the exits are a person's messages to the old entry point, and the starts alone are not half: {}", plain.trim.map(|trim| trim.line()).unwrap_or_default());

    let big_exit = |n: usize| format!("job {n} finished · exit 0 · last 40 lines of 64:\n{}", "l".repeat(30_000));
    let mut jobs = vec![user("the brief and the spec")];
    let mut exits_at = Vec::new();
    for n in 1..=4 {
        jobs.extend(step(&format!("j{n}"), "bash", json!({"command": EXIT_COMMAND}), &format!("job {n} started · still running · 0 lines so far")));
        exits_at.push(jobs.len());
        jobs.push(user(&big_exit(n)));
    }
    let live = a_live_round(jobs.clone(), &exits_at, BIG, 1).await;
    let out = live.state.before(jobs.clone()).await;
    assert!(out.trim.is_none() && out.messages == jobs, "a round that never calls the tool is as before: its job exits are neither superseded nor old nor stubbed: {:?}", out.trim.map(|trim| trim.line()));
    assert_eq!(live.state.report(), json!({"count": 0, "grounds": []}), "no record");
    let listing = run(live.state.context_edit().as_ref(), json!({})).await;
    assert!(listing.contains(&format!("{} · job exit · job 1 finished", live.ids[exits_at[0]])), "the round's first call, a listing, offers the exits:\n{listing}");
    let out = live.state.before(jobs.clone()).await;
    let trim = out.trim.expect("from the round's first call on an exit is the floor's like any tool result: dead weight once a later run of the same command supersedes it");
    assert_eq!(trim.ground, Ground::DeadWeight);
    let after = texts(&out.messages);
    assert!(after[exits_at[0]].starts_with("[tool result trimmed: job 1 finished"), "the superseded exits go: {:?}", &after[exits_at[0]..exits_at[0] + 1]);
    assert_eq!(after[exits_at[3]], big_exit(4), "the newest exit of the command stays whole");
    assert_eq!(live.state.report(), json!({"count": 1, "grounds": ["dead weight"]}));
}

#[tokio::test]
async fn a_round_whose_transcript_cannot_be_read_sends_what_it_sent() {
    let state = TrimState::new(SYSTEM, BIG, OUTPUT);
    let tool = state.context_edit();
    let error = tool.execute("c", json!({}), CancellationToken::new(), Arc::new(|_| {})).await.unwrap_err();
    assert!(error.to_string().contains("the context is not open yet"), "{error}");
    let mut messages = vec![user("the brief and the spec")];
    for i in 0..6 {
        messages.extend(step(&format!("n{i}"), "bash", json!({"command": "cat notes"}), &format!("notes of the round {i}\n{}", "n".repeat(4_000))));
    }
    let out = state.before(messages.clone()).await;
    assert_eq!((out.trim.as_ref().map(|trim| trim.ground), out.messages), (Some(Ground::DeadWeight), before_call(SYSTEM, messages, &HashSet::new(), BIG, OUTPUT).messages), "with no transcript the floor is what it was");
}
