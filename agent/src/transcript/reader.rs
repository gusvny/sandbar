use super::writer::{Damage, damage_of};
use super::*;
use rpi_harness::session::jsonl::parse_mutation;
use rpi_harness::session::types::SessionMutation;

pub const TRANSCRIPT_NOTE: &str = "transcript";

pub async fn read_transcript(path: &Path) -> anyhow::Result<Vec<SessionMessageRow>> {
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let (entries, notes) = transcript_entries(path).await?;
    let at = at_from_ms(entries.last().map(|entry| entry.base().timestamp).unwrap_or_else(now_ms));
    let mut rows = messages_of(entries);
    for (seen, note) in notes.into_iter().enumerate() {
        rows.push(SessionMessageRow {
            meter: None,
            id: rows.len() as i64 + seen as i64 + 1,
            session_id: String::new(),
            at: at.clone(),
            role: "system".into(),
            text: note,
            source: None,
            model: None,
            status: Some(TRANSCRIPT_NOTE.into()),
            usage: None,
            turns: None,
            context: None,
            history_cap: None,
            history_dropped: None,
            attachments: None,
            tool_calls: None,
            permission: None,
        });
    }
    Ok(rows)
}

pub(crate) async fn transcript_entries(path: &Path) -> anyhow::Result<(Vec<Entry>, Vec<String>)> {
    if !path.is_file() {
        return Ok((Vec::new(), Vec::new()));
    }
    match harness_entries(path).await {
        Ok(entries) => Ok((entries, Vec::new())),
        Err(refused) => salvage(path, &refused.to_string()).await,
    }
}

async fn harness_entries(path: &Path) -> anyhow::Result<Vec<Entry>> {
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
    Ok(session.find_entries(&EntryQuery { order: Some(EntryOrder::OldestFirst), ..Default::default() }).await?)
}

async fn salvage(path: &Path, refused: &str) -> anyhow::Result<(Vec<Entry>, Vec<String>)> {
    let lines = lines_of(path).await?;
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let damage = damage_of(&lines);
    let mut entries = Vec::new();
    let mut unreadable = Vec::new();
    for (at, line) in lines.iter().enumerate().skip(usize::from(!damage.no_header)) {
        if damage.conflicting.contains(&(at + 1)) {
            continue;
        }
        match parse_mutation(line) {
            Ok(SessionMutation::Entry { entry, .. }) => entries.push(entry),
            Ok(_) => {}
            Err(_) => unreadable.push(at + 1),
        }
    }
    let notes = notes_of(&damage, &unreadable, &lines, refused);
    eprintln!("[sessions] {}: {}", path.display(), notes.join(" "));
    Ok((entries, notes))
}

fn lines_list(lines: &[usize]) -> String {
    let words = |at: &[usize]| at.iter().map(usize::to_string).collect::<Vec<_>>().join(", ");
    let mut list = match lines.len() {
        1 => format!("line {}", lines[0]),
        2 => format!("lines {} and {}", lines[0], lines[1]),
        n if n <= 4 => format!("lines {} and {}", words(&lines[..n - 1]), lines[n - 1]),
        n => format!("lines {} and {} more", words(&lines[..4]), n - 4),
    };
    if let Some(first) = list.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    list
}

fn notes_of(damage: &Damage, unreadable: &[usize], lines: &[&str], refused: &str) -> Vec<String> {
    let mut notes = Vec::new();
    if damage.no_header {
        let begins = lines.first().and_then(|line| parse_mutation(line).ok()).map(|mutation| format!(" (it begins with entry {})", mutation.seq())).unwrap_or_default();
        notes.push(format!("This conversation's transcript lost its beginning: the file does not start with its header{begins}, so nothing before it can be shown. Sending a message here starts the transcript afresh and keeps the old file beside it."));
    }
    if !damage.conflicting.is_empty() {
        let one = damage.conflicting.len() == 1;
        notes.push(format!(
            "{} of this conversation's transcript repeat{} a sequence number an earlier line already used, so {} left out and everything else is shown; the next turn takes {} out of the file.",
            lines_list(&damage.conflicting),
            if one { "s" } else { "" },
            if one { "it was" } else { "they were" },
            if one { "it" } else { "them" }
        ));
    }
    if !unreadable.is_empty() {
        notes.push(format!("{} of this conversation's transcript could not be read and {} left out.", lines_list(unreadable), if unreadable.len() == 1 { "it was" } else { "they were" }));
    }
    if notes.is_empty() {
        notes.push(format!("This conversation's transcript could not be read whole ({}); what could be read is shown.", refused.rsplit(": ").next().unwrap_or(refused)));
    }
    notes
}

fn messages_of(entries: Vec<Entry>) -> Vec<SessionMessageRow> {
    let mut rows: Vec<SessionMessageRow> = Vec::new();
    let mut next_id = 1i64;
    let mut pending_attachments: Option<Vec<String>> = None;
    let mut turn_attachments: Option<Vec<String>> = None;
    let mut turn_attachments_row: Option<usize> = None;
    let mut current_context: Option<String> = None;
    let mut current_permission: Option<String> = None;
    let mut turn_open = false;
    let mut steer_status: BTreeMap<String, String> = BTreeMap::new();
    let mut delivered: BTreeSet<String> = BTreeSet::new();
    for entry in &entries {
        match entry {
            Entry::Custom(entry) if entry.custom_type == STEER_ENTRY_TYPE => {
                let data = entry.data.as_ref();
                let id = data.and_then(|d| d.get("entry_id")).and_then(Value::as_str).unwrap_or("");
                if !id.is_empty() {
                    let status = data.and_then(|d| d.get("status")).and_then(Value::as_str).unwrap_or("steered");
                    steer_status.insert(id.to_owned(), status.to_owned());
                }
            }
            Entry::Message(entry) if matches!(entry.message, rpi_agent::AgentMessage::User(_)) => {
                delivered.insert(entry.base.id.clone());
            }
            _ => {}
        }
    }
    let mut steered_rows: BTreeSet<String> = BTreeSet::new();
    let mut shown_steers: BTreeSet<String> = BTreeSet::new();
    let mut current_assistant: Option<usize> = None;
    let mut job_rows: BTreeSet<String> = BTreeSet::new();
    let mut jobs_shown: BTreeSet<u64> = BTreeSet::new();
    let mut pending_wake: Option<Value> = None;
    let mut wake_row: Option<usize> = None;

    for entry in entries {
        match entry {
            Entry::Custom(entry) if entry.custom_type == METER_ENTRY_TYPE => {
                let Some(meter) = Meter::of(entry.data.as_ref()) else { continue };
                if let Some(row) = current_assistant.and_then(|index| rows.get_mut(index)).filter(|r| r.role == "assistant") {
                    row.meter = Some(meter.row());
                }
            }
            Entry::Custom(entry) if entry.custom_type == JOB_ENTRY_TYPE => {
                let Some(data) = entry.data.as_ref() else { continue };
                let id = data.get("id").and_then(Value::as_u64).unwrap_or(0);
                if let Some(entry_id) = data.get("entry_id").and_then(Value::as_str).filter(|e| !e.is_empty()) {
                    job_rows.insert(entry_id.to_owned());
                }
                if !jobs_shown.insert(id) {
                    continue;
                }
                let state = match data.get("job_status").and_then(Value::as_str).unwrap_or("") {
                    "timed_out" => data.get("reason").and_then(Value::as_str).unwrap_or("timed out").to_owned(),
                    "stopped" => format!("stopped · {}", data.get("reason").and_then(Value::as_str).unwrap_or("")),
                    _ => match data.get("exit_code").and_then(Value::as_i64) {
                        Some(code) => format!("finished · exit {code}"),
                        None => "finished · exit unknown".to_owned(),
                    },
                };
                let text = data.get("text").and_then(Value::as_str).map(str::to_owned).unwrap_or_else(|| format!("job {id} {state}"));
                let failed = data.get("exit_code").and_then(Value::as_i64).is_some_and(|c| c != 0)
                    || matches!(data.get("job_status").and_then(Value::as_str), Some("stopped" | "timed_out"));
                let command = data.get("command").and_then(Value::as_str).unwrap_or("").to_owned();
                if let Some(row) = current_assistant.and_then(|index| rows.get_mut(index)).filter(|r| r.role == "assistant") {
                    let list = row.tool_calls.get_or_insert_with(|| json!([]));
                    if let Some(calls) = list.as_array_mut() {
                        calls.push(json!({ "id": format!("job-{id}"), "name": format!("job {id}"), "arguments": { "command": command }, "result": text, "is_error": failed }));
                    }
                }
            }
            Entry::Custom(entry) if entry.custom_type == WAKE_ENTRY_TYPE => {
                if let Some(source) = entry.data.as_ref().filter(|d| is_wake_source(d)) {
                    pending_wake = Some(source.clone());
                    wake_row = None;
                }
            }
            Entry::Custom(entry) if entry.custom_type == CONTEXT_ENTRY_TYPE => {
                let data = entry.data.as_ref();
                let intro = data.and_then(|d| d.get("intro")).and_then(Value::as_str).unwrap_or(CONTEXT_INTRO);
                let summary = data.and_then(|d| d.get("summary")).and_then(Value::as_str).unwrap_or("");
                current_context = Some(format!("{intro}\n\n{summary}"));
                current_permission = data.and_then(|d| d.get("permission")).and_then(Value::as_str).map(str::to_owned);
                turn_attachments = attachment_ids(data);
                turn_attachments_row = None;
            }
            Entry::Custom(entry) if entry.custom_type == ATTACHMENT_ENTRY_TYPE => {
                let id = entry.data.as_ref().and_then(|d| d.get("id")).and_then(Value::as_str).unwrap_or("");
                if id.is_empty() {
                    continue;
                }
                if let Some(row) = current_assistant.and_then(|index| rows.get_mut(index)).filter(|r| r.role == "assistant") {
                    let ids = row.attachments.get_or_insert_with(Vec::new);
                    if !ids.iter().any(|a| a == id) {
                        ids.push(id.to_owned());
                    }
                }
            }
            Entry::Custom(entry) if entry.custom_type == USER_META_ENTRY_TYPE => {
                pending_attachments = attachment_ids(entry.data.as_ref());
            }
            Entry::Custom(entry) if entry.custom_type == STEER_ENTRY_TYPE => {
                let data = entry.data.as_ref();
                let text = data.and_then(|d| d.get("text")).and_then(Value::as_str).unwrap_or("");
                let entry_id = data.and_then(|d| d.get("entry_id")).and_then(Value::as_str).unwrap_or("");
                let status = data.and_then(|d| d.get("status")).and_then(Value::as_str).unwrap_or("steered");
                let final_status = if entry_id.is_empty() { status } else { steer_status.get(entry_id).map(String::as_str).unwrap_or(status) };
                if status != final_status {
                    continue;
                }
                if final_status == "delivered" || (final_status == "queued" && !entry_id.is_empty() && delivered.contains(entry_id)) {
                    continue;
                }
                if !entry_id.is_empty() && !shown_steers.insert(entry_id.to_owned()) {
                    continue;
                }
                if !text.is_empty() {
                    rows.push(SessionMessageRow {
                        meter: None,
                        id: next_id, session_id: String::new(), at: at_from_ms(entry.base.timestamp), role: "user".into(),
                        text: text.to_owned(), source: None, model: None, status: Some(final_status.into()), usage: None, turns: None,
                        context: None, history_cap: None, history_dropped: None, attachments: None, tool_calls: None, permission: None,
                    });
                    if final_status == "steered" && !entry_id.is_empty() {
                        steered_rows.insert(entry_id.to_owned());
                    }
                    next_id += 1;
                    turn_open = true;
                }
            }
            Entry::Custom(entry) if entry.custom_type == USAGE_ENTRY_TYPE => {
                let Some(index) = current_assistant else { continue };
                let Some(data) = entry.data.as_ref() else { continue };
                let Some(fields) = data.get("usage").and_then(gateway_usage_fields) else {
                    if data.get("usage").is_some_and(Value::is_null) {
                        rows[index].usage = None;
                    }
                    continue;
                };
                let turns = rows[index].turns.unwrap_or(1);
                let mut usage = fields;
                usage["turns"] = json!(turns);
                for key in ["sources", "moved_from", "classes", "usage_disagreement"] {
                    if let Some(kept) = data.get(key) {
                        usage[key] = kept.clone();
                    }
                }
                rows[index].usage = Some(usage);
            }
            Entry::Custom(entry) if entry.custom_type == NOTICE_ROLE => {
                let text = custom_data_text(entry.data.as_ref());
                if !text.is_empty() {
                    rows.push(SessionMessageRow {
                        meter: None,
                        id: next_id, session_id: String::new(), at: at_from_ms(entry.base.timestamp), role: "system".into(),
                        text, source: None, model: None, status: None, usage: None, turns: None, context: None,
                        history_cap: None, history_dropped: None, attachments: None, tool_calls: None, permission: None,
                    });
                    next_id += 1;
                }
            }
            Entry::ModelChange(entry) => {
                rows.push(SessionMessageRow {
                    meter: None,
                    id: next_id, session_id: String::new(), at: at_from_ms(entry.base.timestamp), role: "system".into(),
                    text: model_change_message(&entry.model_id), source: None, model: Some(entry.model_id.clone()), status: None,
                    usage: None, turns: None, context: None, history_cap: None, history_dropped: None,
                    attachments: None, tool_calls: None, permission: None,
                });
                next_id += 1;
            }
            Entry::Message(entry) => {
                if steered_rows.contains(&entry.base.id) {
                    if matches!(entry.message, rpi_agent::AgentMessage::User(_)) {
                        turn_open = true;
                        continue;
                    }
                }
                if job_rows.contains(&entry.base.id) && matches!(entry.message, rpi_agent::AgentMessage::User(_)) {
                    turn_open = true;
                    continue;
                }
                match entry.message {
                rpi_agent::AgentMessage::User(user) => {
                    let text = text_of_user(&user.content);
                    let mut attachments = pending_attachments.take();
                    let mut from_turn = false;
                    if attachments.is_none() {
                        if turn_attachments.is_some() {
                            if let Some(index) = turn_attachments_row.take() {
                                rows[index].attachments = None;
                            }
                            attachments = turn_attachments.clone();
                            from_turn = true;
                        }
                    }
                    let source = pending_wake.clone();
                    let source_row = source.is_some().then_some(rows.len());
                    if let (Some(previous), Some(_)) = (wake_row.take(), source.as_ref()) {
                        rows[previous].source = None;
                    }
                    rows.push(SessionMessageRow {
                        meter: None,
                        id: next_id, session_id: String::new(), at: at_from_ms(user.timestamp), role: "user".into(),
                        text, source, model: None, status: None, usage: None, turns: None, context: None,
                        history_cap: None, history_dropped: None, attachments, tool_calls: None, permission: None,
                    });
                    if let Some(index) = source_row {
                        wake_row = Some(index);
                    }
                    if from_turn {
                        turn_attachments_row = Some(rows.len() - 1);
                    }
                    next_id += 1;
                    turn_open = true;
                    current_assistant = None;
                }
                rpi_agent::AgentMessage::Assistant(assistant) => {
                    pending_wake = None;
                    wake_row = None;
                    turn_attachments = None;
                    turn_attachments_row = None;
                    let text = Content::text_only(&assistant.content, "\n");
                    let calls: Vec<Value> = assistant.content.iter().filter_map(|c| match c {
                        Content::ToolCall(call) => Some(json!({"id": call.id, "name": call.name, "arguments": call.arguments})),
                        _ => None,
                    }).collect();
                    if turn_open {
                        if let Some(last) = rows.last_mut().filter(|r| r.role == "assistant") {
                            if !text.trim().is_empty() {
                                if !last.text.is_empty() {
                                    last.text.push_str("\n\n");
                                }
                                last.text.push_str(&text);
                            }
                            if !calls.is_empty() {
                                let list = last.tool_calls.get_or_insert_with(|| json!([]));
                                if let Some(a) = list.as_array_mut() {
                                    a.extend(calls);
                                }
                            }
                            last.model = Some(assistant.model.clone());
                            let mut usage = usage_from_row(last.usage.as_ref());
                            usage.add(&assistant.usage);
                            let turns = last.turns.unwrap_or(0) + 1;
                            last.usage = Some(json!({"input": usage.input, "output": usage.output, "cached": usage.cache_read, "turns": turns}));
                            last.turns = Some(turns);
                            last.status = Some(match assistant.stop_reason {
                                StopReason::Aborted => "stopped",
                                StopReason::Error => "error",
                                _ => "done",
                            }.into());
                            current_assistant = Some(rows.len() - 1);
                            continue;
                        }
                    }
                    let usage = &assistant.usage;
                    rows.push(SessionMessageRow {
                        meter: None,
                        id: next_id, session_id: String::new(), at: at_from_ms(assistant.timestamp), role: "assistant".into(),
                        text, source: None, model: Some(assistant.model.clone()), status: Some(match assistant.stop_reason {
                            StopReason::Aborted => "stopped",
                            StopReason::Error => "error",
                            _ => "done",
                        }.into()), usage: Some(json!({"input": usage.input, "output": usage.output, "cached": usage.cache_read, "turns": 1})),
                        turns: Some(1), context: current_context.clone(), history_cap: None, history_dropped: None,
                        attachments: None, tool_calls: (!calls.is_empty()).then(|| json!(calls)), permission: current_permission.clone(),
                    });
                    current_assistant = Some(rows.len() - 1);
                    next_id += 1;
                }
                rpi_agent::AgentMessage::ToolResult(result) => {
                    let text = Content::text_only(&result.content, "\n");
                    if let Some(row) = rows.iter_mut().rev().find(|r| r.role == "assistant") {
                        if let Some(list) = row.tool_calls.as_mut().and_then(Value::as_array_mut) {
                            if let Some(call) = list.iter_mut().find(|c| c.get("id").and_then(Value::as_str) == Some(result.tool_call_id.as_str())) {
                                call["result"] = json!(text);
                                call["is_error"] = json!(result.is_error);
                            }
                        }
                    }
                }
                rpi_agent::AgentMessage::Custom(message) => {
                    let text = if message.content.is_empty() {
                        custom_data_text(Some(&message.data))
                    } else {
                        Content::text_only(&message.content, "\n")
                    };
                    if !text.is_empty() {
                        rows.push(SessionMessageRow {
                            meter: None,
                            id: next_id, session_id: String::new(), at: at_from_ms(message.timestamp), role: "system".into(),
                            text, source: None, model: None, status: None, usage: None, turns: None, context: None,
                            history_cap: None, history_dropped: None, attachments: None, tool_calls: None, permission: None,
                        });
                        next_id += 1;
                    }
                }
                }
            },
            _ => {}
        }
    }
    rows
}

pub const PREVIEW_TAIL_BYTES: u64 = 128 * 1024;

pub const PREVIEW_TAIL_MAX_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, Default)]
pub struct TranscriptTail {
    pub rows: Vec<SessionMessageRow>,
    pub bytes_read: u64,
}

pub async fn transcript_last_message(path: &Path) -> anyhow::Result<Option<SessionMessageRow>> {
    Ok(read_transcript_tail(path).await?.rows.pop())
}

pub async fn read_transcript_tail(path: &Path) -> anyhow::Result<TranscriptTail> {
    let mut budget = PREVIEW_TAIL_BYTES;
    loop {
        let chunk = read_tail_chunk(path, budget).await?;
        let entries = tail_entries(&chunk.text);
        let turn_started = entries.iter().any(|entry| matches!(entry, Entry::Message(message) if matches!(message.message, rpi_agent::AgentMessage::User(_))));
        if chunk.truncated && !turn_started && budget < PREVIEW_TAIL_MAX_BYTES {
            budget = (budget * 4).min(PREVIEW_TAIL_MAX_BYTES);
            continue;
        }
        return Ok(TranscriptTail { rows: messages_of(entries), bytes_read: chunk.bytes_read });
    }
}

struct TailChunk {
    text: String,
    truncated: bool,
    bytes_read: u64,
}

async fn read_tail_chunk(path: &Path, budget: u64) -> anyhow::Result<TailChunk> {
    let mut file = match tokio::fs::File::open(path).await {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(TailChunk { text: String::new(), truncated: false, bytes_read: 0 }),
        Err(e) => return Err(anyhow::anyhow!("cannot read transcript {}: {e}", path.display())),
    };
    let len = file.metadata().await.map_err(|e| anyhow::anyhow!("cannot read transcript {}: {e}", path.display()))?.len();
    let start = len.saturating_sub(budget);
    if start > 0 {
        file.seek(SeekFrom::Start(start)).await.map_err(|e| anyhow::anyhow!("cannot read transcript {}: {e}", path.display()))?;
    }
    let mut bytes = Vec::with_capacity((len - start) as usize);
    file.read_to_end(&mut bytes).await.map_err(|e| anyhow::anyhow!("cannot read transcript {}: {e}", path.display()))?;
    let bytes_read = bytes.len() as u64;
    let truncated = start > 0;
    if truncated {
        if let Some(at) = bytes.iter().position(|b| *b == b'\n') {
            bytes.drain(..=at);
        } else {
            bytes.clear();
        }
    }
    Ok(TailChunk { text: String::from_utf8_lossy(&bytes).into_owned(), truncated, bytes_read })
}

fn tail_entries(text: &str) -> Vec<Entry> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() {
                return None;
            }
            match rpi_harness::session::jsonl::parse_mutation(line) {
                Ok(rpi_harness::session::types::SessionMutation::Entry { entry, .. }) => Some(entry),
                _ => None,
            }
        })
        .collect()
}
