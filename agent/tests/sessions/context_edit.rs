async fn a_turn_of_tool_results(ws: &Path, s: &mut SessionRow, steps: usize, tokens: usize) -> Vec<Entry> {
    let path = chat_transcript_path(&ws.join("data"), "demo", &s.id);
    create_transcript(&path, &s.id, ws).await.unwrap();
    let storage = JsonlSessionStorage::load(transcript_fs(ws), &path.to_string_lossy(), Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new())).await.unwrap();
    let session = HarnessSession::new(Arc::new(storage), None);
    session.append_message(rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text("read the notes".into()), 0))).await.unwrap();
    for i in 0..steps {
        let mut call = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "deepseek-v4-flash", 0);
        call.content = vec![Content::ToolCall(rpi_ai::types::ToolCall {
            id: format!("call-{i}"),
            kind: rpi_ai::types::ToolCallType,
            name: "bash".into(),
            arguments: json!({"command": format!("cat notes-{i}")}),
            thought_signature: None,
            namespace: None,
            recorded: None,
        })];
        call.stop_reason = StopReason::ToolUse;
        session.append_message(rpi_agent::AgentMessage::Assistant(Box::new(call))).await.unwrap();
        session.append_message(rpi_agent::AgentMessage::ToolResult(Box::new(rpi_ai::types::ToolResultMessage {
            role: rpi_ai::types::ToolResultRole,
            tool_call_id: format!("call-{i}"),
            tool_name: "bash".into(),
            content: vec![Content::text(format!("step-marker-{i} {}", sized_text(tokens)))],
            details: None,
            usage: None,
            added_tool_names: Vec::new(),
            is_error: false,
            timestamp: 0,
        }))).await.unwrap();
    }
    drop(session);
    s.path = Some(path.to_string_lossy().into_owned());
    sandbar_agent::history::transcript_entries(&path).await.unwrap()
}

fn result_ids(entries: &[Entry]) -> Vec<String> {
    entries
        .iter()
        .filter_map(|entry| match entry {
            Entry::Message(message) => matches!(message.message, rpi_agent::AgentMessage::ToolResult(_)).then(|| message.base.id.clone()),
            _ => None,
        })
        .collect()
}

fn sse_calls(calls: &[(&str, &str, &str)]) -> String {
    let tool_calls: Vec<Value> = calls.iter().enumerate().map(|(index, (id, name, arguments))| json!({
        "index": index, "id": id, "function": { "name": name, "arguments": arguments }
    })).collect();
    let frame = json!({"id": "chat", "choices": [{"delta": {"tool_calls": tool_calls}, "finish_reason": "tool_calls"}]});
    format!("data: {frame}\n\ndata: [DONE]\n\n")
}

fn sse_text_round(text: &str) -> String {
    format!("data: {}\n\ndata: [DONE]\n\n", json!({"id": "chat", "choices": [{"delta": {"content": text}, "finish_reason": "stop"}]}))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_that_calls_context_edit_sends_a_smaller_request_and_the_transcript_replays_it() {
    use sandbar_agent::request;
    let ws = test_dir("sessions-context-edit");
    std::fs::create_dir_all(&ws).unwrap();
    let store = Store::open(&ws.join("data")).unwrap();
    let mut s = session("261209-edt1", "demo", "Orca", false);
    let entries = a_turn_of_tool_results(&ws, &mut s, 6, 10_000).await;
    store.insert_session(&s).unwrap();
    let ids = result_ids(&entries);
    assert_eq!(ids.len(), 6);
    let path = PathBuf::from(s.path.clone().unwrap());

    let listing = sse_calls(&[("call-list", "context_edit", "{}")]);
    let first_cut = format!(r#"{{"ids":["{}","{}"],"reason":"the first two reads are done with"}}"#, ids[0], ids[1]);
    let edit = sse_calls(&[("call-edit", "context_edit", &first_cut)]);
    let (url, calls, bodies) = raw_gateway(vec![listing, edit, sse_text_round("kept the rest of the work")]).await;
    let outcome = a_windowed_turn(&ws, &store, &s, &url, "and now the question", sandbar_agent::history::HistoryPolicy::default()).await;
    assert_eq!(outcome.status, "done", "{:?}", outcome.error);
    assert_eq!(calls.load(Ordering::SeqCst), 3, "the listing, the edit, then the answer");

    let raws: Vec<String> = bodies.lock().unwrap().iter().map(|body| String::from_utf8_lossy(body).into_owned()).collect();
    let bodies: Vec<Value> = bodies.lock().unwrap().iter().map(|body| serde_json::from_slice::<Value>(body).unwrap()).collect();
    assert_eq!(bodies.len(), 3);
    let listing_text = raws[1].clone();
    assert!(listing_text.contains("you may cut"), "the model is shown what it may cut: {}", &listing_text[..listing_text.len().min(400)]);
    assert!(listing_text.contains(&ids[0]) && listing_text.contains(&ids[1]), "the listing names the ids it may cut");
    assert!(listing_text.contains("role-prompt") && listing_text.contains("the person's message"), "and names what it must keep, with the reason");
    assert!(listing_text.contains("in tool results") || listing_text.contains("of it tool results"), "the window's tool-result spend is on the meter's side of the story");

    let entries = sandbar_agent::history::transcript_entries(&path).await.unwrap();
    let recorded = sandbar_agent::history::edits(&entries);
    assert_eq!(recorded.len(), 1, "the edit is recorded in the transcript: {recorded:?}");
    let edit = &recorded[0];
    let mut group = vec![ids[0].clone(), ids[1].clone()];
    group.sort();
    assert_eq!(edit.dropped.len(), 4, "a step and its tool result go together: {:?}", edit.dropped);
    assert!(group.iter().all(|id| edit.dropped.contains(id)), "the ids it named are among them: {:?}", edit.dropped);
    assert!(edit.what.contains("older tool results"), "{}", edit.what);
    assert_eq!(edit.reason, "the first two reads are done with");
    assert_eq!(edit.against.len(), 64, "the edit carries the transcript hash it was made against: {}", edit.against);
    assert!(edit.tokens_after < edit.tokens_before);
    let claimed = edit.tokens_before - edit.tokens_after;

    let before = request_tokens(&bodies[1]);
    let after = request_tokens(&bodies[2]);
    assert!(before.saturating_sub(after) >= claimed, "the next call is smaller by the claimed {claimed}: {before} -> {after}");
    let sent = raws[2].clone();
    assert!(!sent.contains("step-marker-0 ") && !sent.contains("step-marker-1 "), "the dropped ids' text is gone from the request");
    assert!(sent.contains("step-marker-2 ") && sent.contains("step-marker-5 "), "the results it kept are still sent");
    assert!(sent.contains("context edited: 2 older tool results folded"), "the request carries the edit's own row: {}", &sent[..sent.len().min(600)]);

    let whole = sandbar_agent::history::transcript_entries(&path).await.unwrap();
    let texts: Vec<String> = whole.iter().filter_map(|entry| match entry {
        Entry::Message(message) => match &message.message {
            rpi_agent::AgentMessage::ToolResult(result) => Some(Content::text_only(&result.content, "\n")),
            _ => None,
        },
        _ => None,
    }).collect();
    assert!(texts.iter().any(|text| text.contains("step-marker-0 ")), "the transcript still holds every dropped message");
    assert!(texts.iter().any(|text| text.contains("step-marker-1 ")));

    let report = request::verify(&whole, sandbar_agent::history::HistoryPolicy::default()).await;
    assert_eq!(report, request::Report { requests: 3, matched: 3, not_rebuilt: vec![], differs: None }, "a replay from the transcript builds the same requests, byte for byte: {}", report.text());
    let third = request::shown(&whole, sandbar_agent::history::HistoryPolicy::default(), 3).await.unwrap();
    assert!(third.matches(), "{}", third.note());
    assert_eq!(third.rebuilt.body, bodies[2], "the rebuilt request is the body the provider received after the edit");

    let rows = read_transcript(&path).await.unwrap();
    let shown: Vec<&Value> = rows.iter().filter(|row| row.role == "assistant").filter_map(|row| row.tool_calls.as_ref().and_then(Value::as_array)).flatten().filter(|call| call["name"] == "context_edit").collect();
    assert_eq!(shown.len(), 2, "the listing and the edit each stand once: {} rows", rows.len());
    let edits: Vec<&Value> = shown.iter().copied().filter(|call| call["arguments"].get("reason").and_then(Value::as_str) == Some("the first two reads are done with")).collect();
    assert_eq!(edits.len(), 1, "the recorded edit is drawn once, not again as a row of its own: {shown:?}");
    assert_eq!(edits[0]["id"], "call-edit", "the edit row is the tool call itself");
    assert!(edits[0]["arguments"]["ids"].as_array().is_some_and(|named| named.iter().any(|id| id.as_str() == Some(ids[0].as_str()))), "the edit row keeps the ids it named: {}", edits[0]["arguments"]);
    assert!(edits[0]["result"].as_str().unwrap().starts_with("context edited: 2 older tool results folded"), "{}", edits[0]["result"]);
    assert!(!shown.iter().any(|call| call["id"].as_str().is_some_and(|id| id.starts_with("edit-"))), "the recorded entry does not add a second row");

    let meter = outcome.meter.as_ref().expect("the turn wrote its meter");
    assert!(meter.tool_result_tokens.unwrap_or(0) > 0, "the meter says what the window spends on tool results: {meter:?}");
    assert!(meter.line().contains("in tool results"), "{}", meter.line());
    let _ = std::fs::remove_dir_all(ws);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_context_edit_records_nothing_and_the_model_reads_why() {
    let ws = test_dir("sessions-context-edit-refused");
    std::fs::create_dir_all(&ws).unwrap();
    let store = Store::open(&ws.join("data")).unwrap();
    let mut s = session("261209-edt2", "demo", "Orca", false);
    a_turn_of_tool_results(&ws, &mut s, 6, 10_000).await;
    store.insert_session(&s).unwrap();
    let path = PathBuf::from(s.path.clone().unwrap());

    let named_prompt = sse_calls(&[("call-bad", "context_edit", r#"{"ids":["role-prompt"],"reason":"shrink"}"#)]);
    let named_unknown = sse_calls(&[("call-bad2", "context_edit", r#"{"ids":["not-in-the-transcript"],"reason":"shrink"}"#)]);
    let (url, _calls, bodies_bytes) = raw_gateway(vec![named_prompt, named_unknown, sse_text_round("carrying on")]).await;
    let outcome = a_windowed_turn(&ws, &store, &s, &url, "and now the question", sandbar_agent::history::HistoryPolicy::default()).await;
    assert_eq!(outcome.status, "done", "{:?}", outcome.error);
    let bodies: Vec<Value> = bodies_bytes.lock().unwrap().iter().map(|body| serde_json::from_slice::<Value>(body).unwrap()).collect();
    let raws: Vec<String> = bodies_bytes.lock().unwrap().iter().map(|body| String::from_utf8_lossy(body).into_owned()).collect();
    assert_eq!(bodies.len(), 3);
    let prompt_refusal = raws[1].clone();
    let unknown_refusal = raws[2].clone();
    assert!(prompt_refusal.contains("the role prompt cannot be dropped"), "the refusal names the role prompt: {}", &prompt_refusal[prompt_refusal.len().saturating_sub(300)..]);
    assert!(prompt_refusal.contains("who you are in this session"), "and says why");
    assert!(unknown_refusal.contains("no entry with id `not-in-the-transcript`"), "the unknown id is named: {}", &unknown_refusal[unknown_refusal.len().saturating_sub(300)..]);
    let entries = sandbar_agent::history::transcript_entries(&path).await.unwrap();
    assert!(sandbar_agent::history::edits(&entries).is_empty(), "a refused edit records nothing");
    assert!(request_tokens(&bodies[2]) >= request_tokens(&bodies[0]), "nothing was cut, so the last request is not smaller");
    let _ = std::fs::remove_dir_all(ws);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_that_grows_over_the_window_is_given_a_call_to_trim_before_it_ends() {
    let ws = test_dir("sessions-context-trim");
    std::fs::create_dir_all(&ws).unwrap();
    let big: String = (0..120).map(|line| format!("{line} {}\n", "y".repeat(900))).collect();
    std::fs::write(ws.join("big.txt"), big).unwrap();
    let store = Store::open(&ws.join("data")).unwrap();
    let mut s = session("261209-edt4", "demo", "Orca", false);
    let entries = a_turn_of_tool_results(&ws, &mut s, 6, 8_000).await;
    store.insert_session(&s).unwrap();
    let ids = result_ids(&entries);
    let policy = sandbar_agent::history::HistoryPolicy { context_window: 140_000, ..sandbar_agent::history::HistoryPolicy::default() };
    let trim_window = 140_000 - sandbar_agent::history::CONTEXT_TRIM_RESERVE_TOKENS;

    let reads = sse_calls(&[
        ("call-read-a", "read", r#"{"path":"big.txt"}"#),
        ("call-read-b", "read", r#"{"path":"big.txt"}"#),
        ("call-read-c", "read", r#"{"path":"big.txt"}"#),
        ("call-read-d", "read", r#"{"path":"big.txt"}"#),
        ("call-read-e", "read", r#"{"path":"big.txt"}"#),
        ("call-read-f", "read", r#"{"path":"big.txt"}"#),
        ("call-read-g", "read", r#"{"path":"big.txt"}"#),
    ]);
    let cut = format!(
        r#"{{"ids":["{}","{}","{}","{}","{}"],"reason":"the first five reads are done with"}}"#,
        ids[0], ids[1], ids[2], ids[3], ids[4]
    );
    let trim = sse_calls(&[("call-trim", "context_edit", &cut)]);
    let (url, calls, bodies) = raw_gateway(vec![reads, trim, sse_text_round("finished within the window")]).await;
    let outcome = a_windowed_turn(&ws, &store, &s, &url, "and now the question", policy).await;
    assert_eq!(outcome.status, "done", "the turn trims and carries on: {:?}", outcome.error);
    assert_eq!(calls.load(Ordering::SeqCst), 3, "the reads, the call that trims, then the answer: {calls:?}");
    let bodies = bodies.lock().unwrap();
    let raws: Vec<String> = bodies.iter().map(|body| String::from_utf8_lossy(body).into_owned()).collect();
    let parsed: Vec<Value> = bodies.iter().map(|body| serde_json::from_slice::<Value>(body).unwrap()).collect();
    assert!(request_tokens(&parsed[0]) < trim_window, "the turn starts under the trim window: {}", request_tokens(&parsed[0]));
    assert!(request_tokens(&parsed[1]) > trim_window && request_tokens(&parsed[1]) <= 140_000, "the turn grows into the reserve and is still given a legal call to trim with: {} of {trim_window}", request_tokens(&parsed[1]));
    assert!(raws[1].contains("step-marker-0 "), "the trimming call is sent the context that grew over the window: {}", &raws[1][raws[1].len().saturating_sub(300)..]);
    assert!(!raws[2].contains("step-marker-0 ") && !raws[2].contains("step-marker-4 "), "the answer is sent the context after the trim");
    let _ = std::fs::remove_dir_all(ws);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_inside_the_reserve_is_trimmed_and_the_hard_limited_gateway_still_answers() {
    let ws = test_dir("sessions-context-reserve");
    std::fs::create_dir_all(&ws).unwrap();
    let store = Store::open(&ws.join("data")).unwrap();
    let mut s = session("261209-rsv1", "demo", "Orca", false);
    let entries = a_turn_of_tool_results(&ws, &mut s, 7, 10_000).await;
    store.insert_session(&s).unwrap();
    let ids = result_ids(&entries);
    let policy = sandbar_agent::history::HistoryPolicy { context_window: 80_000, ..sandbar_agent::history::HistoryPolicy::default() };
    let cut = format!(r#"{{"ids":["{}","{}"],"reason":"the first two reads are done with"}}"#, ids[0], ids[1]);
    let trim = sse_calls(&[("call-trim", "context_edit", &cut)]);
    let (url, calls, bodies) = raw_gateway_with_limit(vec![trim, sse_text_round("trimmed and answered")], Some(80_000)).await;
    let outcome = a_windowed_turn(&ws, &store, &s, &url, "and now the question", policy).await;
    assert_eq!(outcome.status, "done", "the grace call is inside the hard limit, it trims, and the turn carries on: {:?}", outcome.error);
    assert_eq!(calls.load(Ordering::SeqCst), 2, "the grace call trims and the answer follows");
    let bodies = bodies.lock().unwrap();
    let parsed: Vec<Value> = bodies.iter().map(|body| serde_json::from_slice::<Value>(body).unwrap()).collect();
    assert_eq!(parsed.len(), 2, "no request beyond the trimming call and the answer");
    let trim_window = 80_000 - sandbar_agent::history::CONTEXT_TRIM_RESERVE_TOKENS;
    assert!(request_tokens(&parsed[0]) > trim_window, "the turn starts inside the reserve, over the trim window: {} of {trim_window}", request_tokens(&parsed[0]));
    assert!(request_tokens(&parsed[0]) <= 80_000, "the grace call is still a legal request: {}", request_tokens(&parsed[0]));
    assert!(request_tokens(&parsed[1]) <= trim_window, "after the trim the next call is inside the trim window: {}", request_tokens(&parsed[1]));
    let path = PathBuf::from(s.path.clone().unwrap());
    let edits = sandbar_agent::history::edits(&sandbar_agent::history::transcript_entries(&path).await.unwrap());
    assert_eq!(edits.len(), 1);
    assert!(edits[0].line().contains("one full-price cache write"), "the trim's cost is on its row: {}", edits[0].line());
    let _ = std::fs::remove_dir_all(ws);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_inside_the_reserve_that_does_not_trim_ends_context_full() {
    let ws = test_dir("sessions-context-reserve-no-trim");
    std::fs::create_dir_all(&ws).unwrap();
    let store = Store::open(&ws.join("data")).unwrap();
    let mut s = session("261209-rsv2", "demo", "Orca", false);
    a_turn_of_tool_results(&ws, &mut s, 7, 10_000).await;
    store.insert_session(&s).unwrap();
    let policy = sandbar_agent::history::HistoryPolicy { context_window: 80_000, ..sandbar_agent::history::HistoryPolicy::default() };
    let (url, calls, bodies) = raw_gateway_with_limit(vec![sse_text_round("answered without trimming")], Some(80_000)).await;
    let outcome = a_windowed_turn(&ws, &store, &s, &url, "and now the question", policy).await;
    assert_eq!(outcome.status, "context_full", "the grace call was spent on an answer, so the turn says the context is full: {:?}", outcome.error);
    let said = outcome.error.clone().unwrap_or_default();
    assert!(said.contains("the context is full"), "{said}");
    assert!(said.contains("you cut nothing this turn"), "{said}");
    assert_eq!(calls.load(Ordering::SeqCst), 1, "one legal call inside the reserve, no over-limit request");
    let trimmed = 80_000 - sandbar_agent::history::CONTEXT_TRIM_RESERVE_TOKENS;
    let sent = request_tokens(&serde_json::from_slice::<Value>(&bodies.lock().unwrap()[0]).unwrap());
    assert!(sent > trimmed && sent <= 80_000, "the call was inside the reserve, not over the hard limit: {sent}");
    let _ = std::fs::remove_dir_all(ws);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_context_that_still_does_not_fit_after_the_edit_ends_the_turn_context_full() {
    let ws = test_dir("sessions-context-full");
    std::fs::create_dir_all(&ws).unwrap();
    let big: String = (0..120).map(|line| format!("{line} {}\n", "y".repeat(900))).collect();
    std::fs::write(ws.join("big.txt"), big).unwrap();
    let store = Store::open(&ws.join("data")).unwrap();
    let mut s = session("261209-edt3", "demo", "Orca", false);
    let entries = a_turn_of_tool_results(&ws, &mut s, 12, 13_000).await;
    store.insert_session(&s).unwrap();
    let ids = result_ids(&entries);
    let path = PathBuf::from(s.path.clone().unwrap());
    let policy = sandbar_agent::history::HistoryPolicy { window_tokens: 1_000_000, context_window: 200_000, ..sandbar_agent::history::HistoryPolicy::default() };

    let cut = format!(r#"{{"ids":["{}"],"reason":"the first read is done with"}}"#, ids[0]);
    let step = sse_calls(&[
        ("call-cut", "context_edit", &cut),
        ("call-read-a", "read", r#"{"path":"big.txt"}"#),
        ("call-read-b", "read", r#"{"path":"big.txt"}"#),
        ("call-read-c", "read", r#"{"path":"big.txt"}"#),
        ("call-read-d", "read", r#"{"path":"big.txt"}"#),
        ("call-read-e", "read", r#"{"path":"big.txt"}"#),
        ("call-read-f", "read", r#"{"path":"big.txt"}"#),
    ]);
    let (url, calls, bodies) = raw_gateway(vec![step, sse_text_round("still here"), sse_text_round("resumed")]).await;
    let outcome = a_windowed_turn(&ws, &store, &s, &url, "and now the question", policy).await;
    assert_eq!(outcome.status, "context_full", "{:?}", outcome.error);
    let said = outcome.error.clone().unwrap_or_default();
    assert!(said.contains("the context is full"), "{said}");
    assert!(said.contains("you cut 1 (context edited: 1 older tool result folded"), "it names what the model cut: {said}");
    assert!(said.contains("`continue`"), "and what to do next: {said}");
    assert!(said.contains("nothing was truncated"));
    assert_eq!(calls.load(Ordering::SeqCst), 2, "over the window, the model is given a call to trim with instead of being stopped before it: {calls:?}");
    assert_eq!(bodies.lock().unwrap().len(), 2, "the trimming call is the last one sent; nothing goes out after the context is still full");
    assert!(!sandbar_agent::history::edits(&sandbar_agent::history::transcript_entries(&path).await.unwrap()).is_empty(), "the cut the model made is recorded even though the turn ended");

    let resumed = policy;
    let after = sandbar_agent::history::transcript_entries(&path).await.unwrap();
    let inv = sandbar_agent::history::inventory(&after, &resumed, resumed.keep_results, 0);
    let results = result_ids(&after);
    let mut cuttable: Vec<String> = Vec::new();
    let mut left = inv.tokens;
    for item in inv.items.iter().filter(|item| item.kept.is_none() && item.group.iter().any(|id| results.contains(id))) {
        if left <= 85_000 {
            break;
        }
        left = left.saturating_sub(item.tokens);
        cuttable.extend(item.group.clone());
    }
    assert!(left < resumed.context_window && left > resumed.min_tokens, "the resumed turn can cut enough to fit and leave an instruction: {left} of a {} window", resumed.context_window);
    let cut_more = json!({"ids": cuttable, "reason": "the earlier reads are done with"}).to_string();
    let step = sse_calls(&[("call-more", "context_edit", &cut_more)]);
    let (url, calls, _bodies) = raw_gateway(vec![step, sse_text_round("resumed")]).await;
    let outcome = a_windowed_turn(&ws, &store, &s, &url, "continue", resumed).await;
    assert_eq!(outcome.status, "done", "{:?}", outcome.error);
    assert_eq!(calls.load(Ordering::SeqCst), 2, "the continued turn reaches the model, trims, and answers: {calls:?}");
    let _ = std::fs::remove_dir_all(ws);
}
