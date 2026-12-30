fn tool_round_script() -> Vec<String> {
    let text = json!({"id": "chat-1", "choices": [{"delta": {"content": "Reading the file."}, "finish_reason": null}]});
    let tool = json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call-1", "function": {"name": "read", "arguments": "{\"path\":\"hello.txt\"}"}}]}, "finish_reason": "tool_calls"}]});
    let done = json!({"id": "chat-2", "choices": [{"delta": {"content": "The file says hi."}, "finish_reason": "stop"}]});
    vec![format!("data: {text}\n\ndata: {tool}\n\ndata: [DONE]\n\n"), format!("data: {done}\n\ndata: [DONE]\n\n")]
}

async fn traced_turn(store: &Store, s: &SessionRow, ws: &Path, url: &str, text: &str) -> TurnOutcome {
    let gateway = Gateway::with_proxy(url, url);
    let turns = RunningTurns::default();
    let _r = turns.claim(&s.id, "demo").await.unwrap();
    let input = fake_input(s, ws, text, "No uncommitted changes in app.");
    let outcome = run_turn(store, &gateway, &turns, &info(s), ws, &input, Vec::new(), |_| {}).await;
    turns.release(&s.id).await;
    outcome
}

fn item_kinds(entries: &[Entry], record: &sandbar_agent::request::Record) -> Vec<String> {
    record.items.iter().map(|item| sandbar_agent::request::describe(entries, &item.id)).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_model_call_is_recorded_with_the_hash_of_the_body_the_gateway_received() {
    use sandbar_agent::request;
    let (ws, store, s, _) = fake_turn_setup("sessions-request-trace").await;
    let path = PathBuf::from(s.path.clone().unwrap());
    let empty = request::verify(&sandbar_agent::history::transcript_entries(&path).await.unwrap(), sandbar_agent::history::HistoryPolicy::default()).await;
    assert_eq!((empty.requests, empty.matched, empty.text().as_str()), (0, 0, ""), "a session that made no call verifies clean and says nothing");

    let (url, calls, bodies) = raw_gateway(tool_round_script()).await;
    let outcome = traced_turn(&store, &s, &ws, &url, "read hello.txt").await;
    assert_eq!(outcome.status, "done", "{:?}", outcome.error);
    assert_eq!(calls.load(Ordering::SeqCst), 2, "a tool round is two model calls");

    let entries = sandbar_agent::history::transcript_entries(&path).await.unwrap();
    let (records, unreadable) = request::records(&entries);
    assert!(unreadable.is_empty(), "{unreadable:?}");
    assert_eq!(records.len(), 2, "one entry per model call");
    let bodies = bodies.lock().unwrap().clone();
    for (n, record) in records.iter().enumerate() {
        assert_eq!(record.sha256, request::sha256_hex(&bodies[n]), "request {} hashes the body the gateway received", n + 1);
        assert_eq!(record.bytes as usize, bodies[n].len());
        assert_eq!((record.call, record.kind.as_str(), record.version), (n as u64 + 1, "turn", request::REQUEST_POLICY_VERSION));
        assert!(record.turn.starts_with(&format!("chat:{}:", s.id)), "{}", record.turn);
        assert!(record.usage.is_some(), "the call's own usage is recorded: {}", record.data);
        assert_eq!(record.stop.as_deref(), Some(if n == 0 { "toolUse" } else { "stop" }));
    }
    assert_eq!(item_kinds(&entries, &records[0]), ["the sandbar.context entry", "the person's message"], "the first call sent the turn's context and the prompt");
    assert_eq!(item_kinds(&entries, &records[1]), ["the sandbar.context entry", "the person's message", "an assistant message", "a tool result"], "the second call also sent the reply and the tool result");
    assert_eq!(records[1].data.pointer("/items/same").and_then(Value::as_u64), Some(2), "a call shares the items of the call before it instead of repeating them");
    assert_eq!(records[1].through.as_deref(), records[1].items.last().map(|item| item.id.as_str()), "each record names the last entry of the transcript its request was built from: {}", records[1].data);
    assert_eq!(request::settings_hashes(&entries).len(), 1, "one settings frame serves the turn's calls");
    let frame = request::frame_before(&entries, records[0].position, &records[0].settings).expect("the frame is recorded before the call that names it");
    assert_eq!(frame.model.id, s.model);
    assert!(frame.tools.iter().any(|tool| tool["name"] == "read"), "the tool table is in the frame");
    assert!(frame.system.as_deref().is_some_and(|system| system.starts_with("You are in a sandbar session")), "the system prompt is in the frame");
    assert_eq!((frame.max_tokens, frame.thinking), (384_000, rpi_ai::types::ThinkingLevel::Medium));

    let report = request::verify(&entries, sandbar_agent::history::HistoryPolicy::default()).await;
    assert_eq!(report, request::Report { requests: 2, matched: 2, not_rebuilt: vec![], differs: None }, "{}", report.text());
    assert_eq!(report.text(), "", "an unchanged session verifies clean and prints nothing");
    let second = request::shown(&entries, sandbar_agent::history::HistoryPolicy::default(), 2).await.unwrap();
    assert!(second.matches(), "{}", second.note());
    assert_eq!(second.rebuilt.body, serde_json::from_slice::<Value>(&bodies[1]).unwrap(), "the rebuilt request is the body the gateway received");
    assert!(second.note().starts_with("request 2 (turn chat:251202-fak3:"), "{}", second.note());
    assert!(request::shown(&entries, sandbar_agent::history::HistoryPolicy::default(), 3).await.is_err(), "there is no third request");
    let _ = std::fs::remove_dir_all(ws);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_changed_projector_constant_or_window_constant_fails_the_verification_and_names_the_first_item() {
    use rpi_agent::AgentMessage;
    use rpi_harness::session::context::SessionContextBuildOptions;
    use sandbar_agent::request;
    let (ws, store, s, _) = fake_turn_setup("sessions-request-drift").await;
    let (url, calls, _bodies) = raw_gateway(tool_round_script()).await;
    assert_eq!(traced_turn(&store, &s, &ws, &url, "read hello.txt").await.status, "done");
    assert_eq!(traced_turn(&store, &s, &ws, &url, "and now?").await.status, "done");
    assert_eq!(calls.load(Ordering::SeqCst), 3, "two turns: a tool round and one answer");
    let path = PathBuf::from(s.path.clone().unwrap());
    let entries = sandbar_agent::history::transcript_entries(&path).await.unwrap();
    let policy = sandbar_agent::history::HistoryPolicy::default();
    let (records, _) = request::records(&entries);
    assert_eq!(records.len(), 3);
    assert_eq!(request::verify(&entries, policy).await.matched, 3, "unchanged, every request verifies");

    let mut projectors = sandbar_agent::history::entry_projectors();
    let context = projectors.get(CONTEXT_ENTRY_TYPE).unwrap().clone();
    projectors.insert(CONTEXT_ENTRY_TYPE.to_owned(), Arc::new(move |entry, index, entries| {
        context(entry, index, entries)
            .into_iter()
            .map(|message| match message {
                AgentMessage::User(mut user) => {
                    if let UserContent::Text(text) = &mut user.content {
                        *text = format!("{text} (a changed intro)");
                    }
                    AgentMessage::User(user)
                }
                other => other,
            })
            .collect()
    }));
    let drifted = SessionContextBuildOptions { entry_transforms: vec![sandbar_agent::history::rolling_window(policy)], entry_projectors: projectors };
    let report = request::verify_with(&entries, policy, &drifted).await;
    let differs = report.differs.expect("a changed projector constant fails the verification");
    let context_id = records[0].items[0].id.clone();
    assert!(differs.starts_with(&format!("request 1 (turn {}, call 1) differs: item 1, the sandbar.context entry `{context_id}`, differs: what it projects to changed (", records[0].turn)), "{differs}");
    assert_eq!((report.matched, report.not_rebuilt.as_slice()), (0, &[] as &[String]), "the verification stops at the first request that differs");

    let narrow = sandbar_agent::history::HistoryPolicy { window_tokens: 1, refresh_tokens: 50_000, ..sandbar_agent::history::HistoryPolicy::default() };
    let report = request::verify_with(&entries, narrow, &request::projection(narrow)).await;
    let differs = report.differs.expect("a changed window constant fails the verification");
    assert_eq!(item_kinds(&entries, &records[2]), ["the person's message", "an assistant message", "a tool result", "an assistant message", "the sandbar.meter entry", "the sandbar.context entry", "the person's message"], "the second turn's first call sent the whole conversation, the first turn's meter line among it: the first context entry no longer projects, the current one sits before the new prompt");
    let (first_question, current_context) = (records[2].items[0].id.clone(), records[2].items[5].id.clone());
    assert!(differs.starts_with(&format!("request 3 (turn {}, call 1) differs: item 1, the person's message `{first_question}`, was sent then and item 1 (the sandbar.context entry `{current_context}`) is rebuilt in its place", records[2].turn)), "{differs}");
    assert_eq!(report.matched, 2, "the first turn's calls had one turn to send either way and still verify");
    let _ = std::fs::remove_dir_all(ws);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_summary_call_is_recorded_like_any_other_call_and_rebuilds_from_the_entries_it_read() {
    use sandbar_agent::request;
    let ws = test_dir("sessions-request-summary");
    std::fs::create_dir_all(&ws).unwrap();
    let store = Store::open(&ws.join("data")).unwrap();
    let mut s = session("261205-trc1", "demo", "Orca", false);
    let path = a_long_transcript(&ws, &mut s, 40, 7_500).await;
    store.insert_session(&s).unwrap();
    let (url, calls, bodies) = raw_gateway(vec![
        sse_text("## Goal\nkeep the session going", "stop") + "data: [DONE]\n\n",
        sse_text("Answer within the window.", "stop") + "data: [DONE]\n\n",
    ])
    .await;
    let policy = sandbar_agent::history::HistoryPolicy::default();
    let outcome = a_windowed_turn(&ws, &store, &s, &url, "and now the question", policy).await;
    assert_eq!(outcome.status, "done", "{:?}", outcome.error);
    assert_eq!(calls.load(Ordering::SeqCst), 2, "one summary call and one turn call");

    let entries = sandbar_agent::history::transcript_entries(&path).await.unwrap();
    let (records, unreadable) = request::records(&entries);
    assert!(unreadable.is_empty(), "{unreadable:?}");
    assert_eq!(records.iter().map(|record| (record.call, record.kind.as_str())).collect::<Vec<_>>(), [(1, "summary"), (2, "turn")]);
    assert!(records.iter().all(|record| record.turn == records[0].turn && records[0].turn.starts_with(&format!("chat:{}:", s.id))), "both calls belong to the turn: {}", records[0].turn);
    let bodies = bodies.lock().unwrap().clone();
    for (n, record) in records.iter().enumerate() {
        assert_eq!(record.sha256, request::sha256_hex(&bodies[n]), "the {} call hashes the body the gateway received", record.kind);
        assert_eq!(record.bytes as usize, bodies[n].len());
    }
    let start = entries.iter().rposition(|entry| matches!(entry, Entry::Custom(custom) if custom.custom_type == CONTEXT_ENTRY_TYPE)).unwrap();
    let plan = sandbar_agent::history::plan(&entries[..start], &policy);
    let fallen_out = entries[plan.summarise_from..plan.cut].iter().filter(|entry| matches!(entry, Entry::Message(_))).count();
    assert!(fallen_out >= 38, "the fixture's window drops most of its forty turns: {fallen_out}");
    assert_eq!(records[0].items.len(), fallen_out, "the summary call read exactly the messages that fell out, as the turn measured them before its context entry");
    assert!(item_kinds(&entries, &records[0]).iter().all(|kind| kind == "the person's message" || kind == "an assistant message"), "the summary call sent no context entry: {:?}", item_kinds(&entries, &records[0]));
    assert!(item_kinds(&entries, &records[1]).iter().any(|kind| kind == "the sandbar.history entry"), "the turn call reads the summary the summary call wrote: {:?}", item_kinds(&entries, &records[1]));
    assert_ne!(records[0].settings, records[1].settings, "the summary call shares the session system prompt and differs in its cap and tool list");
    let summary_frame = request::frame_before(&entries, records[0].position, &records[0].settings).unwrap();
    assert_eq!(summary_frame.max_tokens, 16_000, "80% of the summary reserve, pinned");
    let frames = request::frames(&entries);
    assert_eq!(summary_frame.system, frames[1].frame.system, "the summary call reuses the session's system prompt so the provider prefix cache hits the header");
    assert!(summary_frame.tools.is_empty(), "the summary call offers no tools so the model cannot answer with a tool call");
    let sent_summary: Value = serde_json::from_slice(&bodies[0]).unwrap();
    let sent_turn: Value = serde_json::from_slice(&bodies[1]).unwrap();
    let sent_messages = sent_summary.get("messages").and_then(Value::as_array).unwrap();
    let turn_messages = sent_turn.get("messages").and_then(Value::as_array).unwrap();
    assert_eq!(sent_messages.first(), turn_messages.first(), "the first wire message (system prompt) is byte-for-byte the turn's: a shared cached prefix");
    assert!(sent_summary.get("tools").is_none() && sent_turn.get("tools").is_some(), "the summary body sends no tools while the turn sends the session's tools");
    assert_eq!(sent_messages.len(), fallen_out + 2, "system prompt, the native conversation messages, and one trailing instruction message: {sent_summary}");
    assert_eq!(sent_messages[1].get("role").and_then(Value::as_str), Some("user"), "summarized conversation messages are sent in native chat shape, not wrapped in one text block");
    let last_text = sent_messages.last().and_then(|m| m.get("content")).map(ToString::to_string).unwrap_or_default();
    assert!(last_text.contains("<summary-instruction>") && last_text.contains("The messages above are a conversation to summarize"), "the compaction instruction sits after the conversation: {last_text}");
    assert!(last_text.contains("Do NOT continue the conversation") && last_text.contains("ONLY output the structured summary"), "the trailing instruction carries the summary-only guard: {last_text}");
    assert_eq!(frames.iter().map(|used| (used.first_request, used.requests)).collect::<Vec<_>>(), [(1, 1), (2, 1)], "one frame per kind of call, each first used by its own call: {frames:?}");
    assert!(frames[0].frame.tools.is_empty() && !frames[1].frame.tools.is_empty(), "the summary call sends no tools and the turn sends the session's tools: {frames:?}");
    assert!(request::frames_listing(&frames).lines().all(|line| line.contains("thinking medium") && line.contains("max_tokens")), "{}", request::frames_listing(&frames));

    let report = request::verify(&entries, policy).await;
    assert_eq!(report, request::Report { requests: 2, matched: 2, not_rebuilt: vec![], differs: None }, "{}", report.text());
    let _ = std::fs::remove_dir_all(ws);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_recorded_under_another_policy_version_is_reported_not_rebuilt_rather_than_corrupt() {
    use sandbar_agent::request;
    let (ws, store, s, _) = fake_turn_setup("sessions-request-version").await;
    let (url, _calls, _bodies) = raw_gateway(tool_round_script()).await;
    assert_eq!(traced_turn(&store, &s, &ws, &url, "read hello.txt").await.status, "done");
    let path = PathBuf::from(s.path.clone().unwrap());
    let mut entries = sandbar_agent::history::transcript_entries(&path).await.unwrap();
    let position = request::records(&entries).0[0].position;
    if let Entry::Custom(custom) = &mut entries[position] {
        custom.data.as_mut().unwrap()["v"] = json!(request::REQUEST_POLICY_VERSION + 1);
    }
    let report = request::verify(&entries, sandbar_agent::history::HistoryPolicy::default()).await;
    assert_eq!((report.requests, report.matched, report.differs.is_none()), (2, 1, true), "{}", report.text());
    assert_eq!(report.not_rebuilt.len(), 1);
    assert!(report.not_rebuilt[0].starts_with(&format!("request 1 (turn chat:{}:", s.id)) && report.not_rebuilt[0].ends_with(&format!("was recorded under request policy v{}; this build rebuilds v{}", request::REQUEST_POLICY_VERSION + 1, request::REQUEST_POLICY_VERSION)), "{}", report.not_rebuilt[0]);
    let _ = std::fs::remove_dir_all(ws);
}

async fn stalling_proxy(delta: &str) -> (String, Arc<AtomicUsize>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let served = calls.clone();
    let frame = json!({"id": "chat-1", "choices": [{"delta": {"content": delta}, "finish_reason": null}]});
    let chunk = format!("data: {frame}\n\n");
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else { break };
            let calls = served.clone();
            let chunk = chunk.clone();
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buf = [0u8; 8192];
                let (body_at, length) = loop {
                    let Ok(n) = socket.read(&mut buf).await else { return };
                    if n == 0 { return; }
                    request.extend_from_slice(&buf[..n]);
                    if let Some(at) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&request[..at]).to_ascii_lowercase();
                        let length = head.lines().find_map(|line| line.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
                        break (at + 4, length);
                    }
                };
                while request.len() < body_at + length {
                    let Ok(n) = socket.read(&mut buf).await else { return };
                    if n == 0 { return; }
                    request.extend_from_slice(&buf[..n]);
                }
                if !request.starts_with(b"POST") || !request[..body_at].windows(17).any(|w| w == b"/chat/completions") {
                    let _ = socket.write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").await;
                    return;
                }
                calls.fetch_add(1, Ordering::SeqCst);
                let _ = socket.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n").await;
                let _ = socket.write_all(format!("{:x}\r\n{chunk}\r\n", chunk.len()).as_bytes()).await;
                let mut sink = [0u8; 1024];
                let _ = socket.read(&mut sink).await;
            });
        }
    });
    (format!("http://{addr}"), calls)
}

async fn stop_mid_turn(url_admin: &str, proxy: &str, tag: &str, text: &str, wait_for_text: bool) -> (TurnOutcome, Vec<StreamEvent>, std::path::PathBuf, std::path::PathBuf) {
    let (ws, store, s, _) = fake_turn_setup(tag).await;
    let gateway = Gateway::with_proxy(url_admin, proxy);
    let turns = RunningTurns::default();
    let _r = turns.claim(&s.id, "demo").await.unwrap();
    let input = fake_input(&s, &ws, text, "clean");
    let running = turns.clone();
    let session = s.clone();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let handle = tokio::spawn({
        let store = store.reopen().unwrap();
        let gateway = gateway.clone();
        let input = input.clone();
        let ws = ws.clone();
        async move { run_turn(&store, &gateway, &running, &info(&session), &ws, &input, Vec::new(), move |ev| { let _ = tx.send(ev); }).await }
    });
    let mut events = Vec::new();
    let deadline = std::time::Instant::now() + WAIT_BUDGET;
    while wait_for_text && !events.iter().any(|e: &StreamEvent| matches!(e, StreamEvent::Text(_))) {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        match tokio::time::timeout(left, rx.recv()).await {
            Ok(Some(ev)) => events.push(ev),
            Ok(None) => break,
            Err(_) => panic!("the fake model streamed no text before the deadline: {events:?}"),
        }
    }
    assert!(stop_turn(&turns, &s.id).await, "the turn is running");
    let outcome = within_budget("the stop ends the turn", handle).await.unwrap();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }
    turns.release(&s.id).await;
    (outcome, events, PathBuf::from(s.path.clone().unwrap()), ws)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_the_person_stopped_is_recorded_with_the_provider_s_own_end_and_still_verifies() {
    use sandbar_agent::request;
    let (url, calls) = fake_gateway(true).await;
    let (ws, store, s, _) = fake_turn_setup("sessions-request-stopped").await;
    let gateway = Gateway::with_proxy(&url, &url);
    let turns = RunningTurns::default();
    let _r = turns.claim(&s.id, "demo").await.unwrap();
    let input = fake_input(&s, &ws, "wait forever", "clean");
    let running = turns.clone();
    let session = s.clone();
    let handle = tokio::spawn({
        let store = store.reopen().unwrap();
        let gateway = gateway.clone();
        let input = input.clone();
        let ws = ws.clone();
        async move { run_turn(&store, &gateway, &running, &info(&session), &ws, &input, Vec::new(), |_| {}).await }
    });
    wait_until("the model call started", || calls.load(Ordering::SeqCst) > 0).await;
    assert!(stop_turn(&turns, &s.id).await);
    let outcome = within_budget("stop ends the turn", handle).await.unwrap();
    assert_eq!(outcome.status, "stopped", "{:?}", outcome.error);
    turns.release(&s.id).await;

    let entries = sandbar_agent::history::transcript_entries(Path::new(s.path.as_deref().unwrap())).await.unwrap();
    let (records, unreadable) = request::records(&entries);
    assert!(unreadable.is_empty(), "{unreadable:?}");
    assert_eq!(records.len(), 1, "the call the person stopped is a call: it is recorded too");
    assert_eq!(records[0].stop.as_deref(), Some("aborted"), "with the end the provider reported the call: {}", records[0].data);
    assert!(records[0].usage.is_some(), "and the usage that end carried: {}", records[0].data);
    assert_eq!(records[0].through.as_deref().map(|through| entries.iter().any(|entry| entry.id() == through)), Some(true), "the record names the entry the request was built through");
    let report = request::verify(&entries, sandbar_agent::history::HistoryPolicy::default()).await;
    assert_eq!(report, request::Report { requests: 1, matched: 1, not_rebuilt: vec![], differs: None }, "{}", report.text());
    let _ = std::fs::remove_dir_all(ws);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_stopped_after_the_model_had_answered_in_part_is_rebuilt_from_what_it_was_sent_not_from_its_own_reply() {
    use sandbar_agent::request;
    let (admin, _admin_calls) = fake_gateway(false).await;
    let (proxy, calls) = stalling_proxy("Half an answer, streamed before the person stopped the turn; the rest never came.").await;
    let (outcome, events, path, ws) = stop_mid_turn(&admin, &proxy, "sessions-request-stopped-text", "wait forever", true).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1, "one call reached the stalling model");
    assert_eq!(outcome.status, "stopped", "{:?}", outcome.error);
    assert!(outcome.text.contains("Half an answer"), "the text that arrived before the stop is the turn's: {:?}", outcome.text);
    assert!(events.iter().any(|e| matches!(e, StreamEvent::Text(t) if t.starts_with("Half an answer"))), "the text reached the stream before the stop: {events:?}");

    let entries = sandbar_agent::history::transcript_entries(&path).await.unwrap();
    let (records, unreadable) = request::records(&entries);
    assert!(unreadable.is_empty(), "{unreadable:?}");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].stop.as_deref(), Some("aborted"), "{}", records[0].data);
    let prompt = entries.iter().find(|entry| matches!(entry, Entry::Message(m) if matches!(m.message, rpi_agent::AgentMessage::User(_)))).unwrap();
    assert_eq!(records[0].through.as_deref(), Some(prompt.id()), "the request was built through the prompt, whatever the loop wrote after it and before the record");
    let report = request::verify(&entries, sandbar_agent::history::HistoryPolicy::default()).await;
    assert_eq!(report, request::Report { requests: 1, matched: 1, not_rebuilt: vec![], differs: None }, "{}", report.text());
    let _ = std::fs::remove_dir_all(ws);
}
