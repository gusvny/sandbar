    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_steered_message_stands_once_in_order_with_status_steered() {
        let data = test_dir("sessions-steered-row");
        let path = chat_transcript_path(&data, "demo", "251202-st33");
        let workspace = data.join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        create_transcript(&path, "251202-st33", &workspace).await.unwrap();
        let storage = JsonlSessionStorage::load(
            transcript_fs(&workspace), &path.to_string_lossy(), Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new()),
        ).await.unwrap();
        let hs = HarnessSession::new(Arc::new(storage), None);
        hs.append_message(rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text("start".into()), 1_000))).await.unwrap();
        let mut work = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "deepseek-v4-flash", 1_001);
        work.content = vec![Content::tool_call("call-1", "bash", json!({"command": "sleep 5"}))];
        work.stop_reason = StopReason::ToolUse;
        hs.append_message(rpi_agent::AgentMessage::Assistant(Box::new(work))).await.unwrap();
        hs.append_custom_entry(STEER_ENTRY_TYPE, Some(json!({"entry_id": "e-steer", "text": "go left"}))).await.unwrap();
        use rpi_harness::session::types::{ProvisionedEntry, ProvisionedKind};
        hs.append_entry(
            ProvisionedEntry {
                id: "e-steer".into(),
                kind: ProvisionedKind::Message {
                    message: rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text("go left".into()), 1_002)),
                    terminate: None,
                },
            },
            "main",
        ).await.unwrap();
        let mut after = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "deepseek-v4-flash", 1_003);
        after.content = vec![Content::text("went left")];
        after.stop_reason = StopReason::Stop;
        hs.append_message(rpi_agent::AgentMessage::Assistant(Box::new(after))).await.unwrap();

        let rows = read_transcript(&path).await.unwrap();
        let user_texts: Vec<&str> = rows.iter().filter(|r| r.role == "user").map(|r| r.text.as_str()).collect();
        assert_eq!(user_texts, vec!["start", "go left"], "the steered message appears once, where it was sent");
        let steered = rows.iter().find(|r| r.text == "go left").unwrap();
        assert_eq!(steered.status.as_deref(), Some("steered"), "the row keeps the state it was stored with");
        let at = rows.iter().position(|r| r.text == "go left").unwrap();
        assert!(at > 0 && rows[at - 1].role == "assistant", "it follows the step that was running when it was sent");
        assert_eq!(rows.last().map(|r| r.text.as_str()), Some("went left"), "the turn's next step follows it");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_turn_ending_right_after_its_steered_message_keeps_its_usage_and_meter_on_its_reply_row() {
        let data = test_dir("sessions-steer-last");
        let path = chat_transcript_path(&data, "demo", "251202-st34");
        let workspace = data.join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        create_transcript(&path, "251202-st34", &workspace).await.unwrap();
        let storage = JsonlSessionStorage::load(
            transcript_fs(&workspace), &path.to_string_lossy(), Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new()),
        ).await.unwrap();
        let hs = HarnessSession::new(Arc::new(storage), None);
        hs.append_message(rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text("start".into()), 1_000))).await.unwrap();
        let mut work = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "deepseek-v4-flash", 1_001);
        work.content = vec![Content::text("working")];
        work.stop_reason = StopReason::Stop;
        hs.append_message(rpi_agent::AgentMessage::Assistant(Box::new(work))).await.unwrap();
        hs.append_custom_entry(STEER_ENTRY_TYPE, Some(json!({"entry_id": "e-steer", "text": "go left"}))).await.unwrap();
        use rpi_harness::session::types::{ProvisionedEntry, ProvisionedKind};
        hs.append_entry(
            ProvisionedEntry {
                id: "e-steer".into(),
                kind: ProvisionedKind::Message {
                    message: rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text("go left".into()), 1_002)),
                    terminate: None,
                },
            },
            "main",
        ).await.unwrap();
        hs.append_custom_entry(USAGE_ENTRY_TYPE, Some(json!({"token_id": "tok-1", "usage": {"prompt_tokens": 11, "completion_tokens": 7, "cache_read_tokens": 3}}))).await.unwrap();
        let meter = Meter { turn: 1, input_tokens: Some(11), cached_tokens: Some(3), output_tokens: Some(7), measured_turns: 1, session_input_tokens: Some(11), session_cached_tokens: Some(3), session_output_tokens: Some(7), elapsed_s: 2, ..Default::default() };
        hs.append_custom_entry(METER_ENTRY_TYPE, Some(json!(meter))).await.unwrap();
        hs.storage().release_writer_lease();
        drop(hs);
        remove_transcript_lock(&path);

        let rows = read_transcript(&path).await.unwrap();
        assert_eq!(rows.iter().map(|r| r.role.as_str()).collect::<Vec<_>>(), vec!["user", "assistant", "user"], "the delivered steer is the turn's last row: {rows:?}");
        assert_eq!(rows[2].status.as_deref(), Some("steered"), "{rows:?}");
        let usage = rows[1].usage.as_ref().expect("the turn's reply row carries the gateway's usage");
        assert_eq!((usage["input"].as_u64(), usage["output"].as_u64(), usage["cached"].as_u64()), (Some(11), Some(7), Some(3)), "{usage}");
        assert_eq!(rows[1].meter.as_ref().map(|m| m["line"].clone()), Some(json!("turn 1 · this turn 11 in (3 cached) · 7 out · session 11 in (3 cached) · 7 out · 2 s")), "the line stays on the turn's reply row: {rows:?}");
        assert!(rows[0].meter.is_none() && rows[2].meter.is_none(), "and nowhere else: {rows:?}");
        let _ = std::fs::remove_dir_all(data);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_steer_a_restart_left_undelivered_is_queued_at_serve_start_and_delivered_by_the_next_turn() {
        let (ws, store, s, _) = fake_turn_setup("sessions-steer-restart").await;
        let data = ws.join("data");
        let path = PathBuf::from(s.path.clone().unwrap());
        {
            let storage = JsonlSessionStorage::load(
                transcript_fs(&ws), &path.to_string_lossy(), Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new()),
            ).await.unwrap();
            let hs = HarnessSession::new(Arc::new(storage), None);
            hs.append_message(rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text("start".into()), 1_000))).await.unwrap();
            let mut work = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "deepseek-v4-flash", 1_001);
            work.content = vec![Content::tool_call("call-1", "bash", json!({"command": "sleep 5"}))];
            work.stop_reason = StopReason::ToolUse;
            hs.append_message(rpi_agent::AgentMessage::Assistant(Box::new(work))).await.unwrap();
            hs.append_custom_entry(STEER_ENTRY_TYPE, Some(json!({"entry_id": "e-killed", "text": "go left"}))).await.unwrap();
            hs.storage().release_writer_lease();
            drop(hs);
            remove_transcript_lock(&path);
        }
        let rows = read_transcript(&path).await.unwrap();
        assert_eq!(rows.iter().find(|r| r.text == "go left").unwrap().status.as_deref(), Some("steered"), "the raw transcript has no end-of-turn record");

        assert_eq!(queue_leftover_steers(&data).await, 1, "the leftover steer is queued");
        let rows = session_messages_read(&store, &s).await.unwrap();
        let queued = rows.iter().find(|r| r.text == "go left").expect("the message stands in the conversation");
        assert_eq!(queued.status.as_deref(), Some("queued"), "GET /v1/sessions/:id shows it as an ordinary queued message after a restart: {rows:?}");
        let at = rows.iter().position(|r| r.text == "go left").unwrap();
        assert!(at > 0 && rows[at - 1].role == "assistant", "it still stands where the person sent it");
        assert_eq!(queue_leftover_steers(&data).await, 0, "a second serve start queues nothing more");
        assert_eq!(read_transcript(&path).await.unwrap().iter().filter(|r| r.text == "go left").count(), 1, "the message stands once");

        let (url, _calls, bodies) = fake_gateway_recording(0).await;
        let gateway = Gateway::with_proxy(&url, &url);
        let turns = RunningTurns::default();
        let _r = turns.claim(&s.id, "demo").await.unwrap();
        let next = fake_input(&s, &ws, "now continue", "clean");
        let outcome = within_budget("the next turn ends", run_turn(&store, &gateway, &turns, &info(&s), &ws, &next, Vec::new(), |_| {})).await;
        assert_eq!(outcome.status, "done", "{:?}", outcome.error);
        let request = bodies.lock().unwrap().last().expect("the next model request").to_string();
        assert!(request.contains("go left"), "the queued steer reached the next turn: {request}");
        let rows = session_messages_read(&store, &s).await.unwrap();
        let user: Vec<&SessionMessageRow> = rows.iter().filter(|r| r.role == "user" && r.text == "go left").collect();
        assert_eq!(user.len(), 1, "the delivered message appears once: {rows:?}");
        assert_eq!(user[0].status, None, "it is an ordinary message now: {rows:?}");
        turns.release(&s.id).await;
        let _ = std::fs::remove_dir_all(ws);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_progress_sidecar_beside_a_session_transcript_is_never_walked_as_one() {
        assert!(is_steerable_transcript(Path::new("sessions/agent/demo/261208-nhKl/transcript.jsonl")));
        assert!(is_steerable_transcript(Path::new("sessions/tasks/2026/12/261208-nhKl/agent-2.jsonl")));
        assert!(!is_steerable_transcript(Path::new("sessions/chat/demo/2026/12/261208-nhKl/transcript.jsonl.progress.jsonl")));
        assert!(!is_steerable_transcript(Path::new("sessions/tasks/2026/12/261208-nhKl/agent-2.jsonl.progress.jsonl")));
        assert!(!is_steerable_transcript(Path::new("sessions/tasks/2026/12/261208-nhKl/review-2.jsonl")));
        assert!(!is_steerable_transcript(Path::new("sessions/chat/demo/2026/12/261208-nhKl/notes.jsonl")));

        let ws = test_dir("sessions-steer-sidecar");
        let data = ws.join("data");
        let id = "261208-nhKl";
        let path = chat_transcript_path(&data, "demo", id);
        create_transcript(&path, id, &ws).await.unwrap();
        let sidecar = PathBuf::from(format!("{}.progress.jsonl", path.to_string_lossy()));
        let sidecar_before = std::fs::read(&sidecar).unwrap();
        assert_eq!(queue_undelivered_steers(&sidecar).await.unwrap(), 0, "the checkpoint a session's own sidecar starts with is no session header, and nothing in it is a steer: nothing is queued");
        assert_eq!(std::fs::read(&sidecar).unwrap(), sidecar_before, "a read that finds no steer writes nothing");
        let storage = JsonlSessionStorage::load(
            transcript_fs(&ws), &path.to_string_lossy(), Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new()),
        ).await.unwrap();
        let hs = HarnessSession::new(Arc::new(storage), None);
        hs.append_custom_entry(STEER_ENTRY_TYPE, Some(json!({"entry_id": "e-left", "text": "go left"}))).await.unwrap();
        hs.storage().release_writer_lease();
        drop(hs);
        remove_transcript_lock(&path);

        let decoy = data.join("sessions/chat/demo/2026/12/261208-nhKm/transcript.jsonl.progress.jsonl");
        create_transcript(&decoy, "261208-nhKm", &ws).await.unwrap();
        let storage = JsonlSessionStorage::load(
            transcript_fs(&ws), &decoy.to_string_lossy(), Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new()),
        ).await.unwrap();
        let hs = HarnessSession::new(Arc::new(storage), None);
        hs.append_custom_entry(STEER_ENTRY_TYPE, Some(json!({"entry_id": "e-decoy", "text": "a decoy left"}))).await.unwrap();
        hs.storage().release_writer_lease();
        drop(hs);
        remove_transcript_lock(&decoy);
        let decoy_before = std::fs::read(&decoy).unwrap();

        assert_eq!(queue_leftover_steers(&data).await, 1, "the walk holds the session's own transcript and nothing beside it");
        assert_eq!(std::fs::read(&decoy).unwrap(), decoy_before, "a sidecar-named file is not read, written or reported");
        assert_eq!(std::fs::read(&sidecar).unwrap(), sidecar_before, "the harness's own sidecar is untouched too");
        assert_eq!(queue_undelivered_steers(&path).await.unwrap(), 0, "the transcript's steer is queued now");
        assert_eq!(queue_undelivered_steers(&decoy).await.unwrap(), 1, "the decoy is a readable transcript holding a steer: its name alone keeps it out");
        let _ = std::fs::remove_dir_all(ws);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_queued_steer_delivered_before_a_message_keeps_the_message_s_images_on_its_own_row() {
        let (ws, store, s, _) = fake_turn_setup("sessions-steer-attachments").await;
        let path = PathBuf::from(s.path.clone().unwrap());
        {
            let storage = JsonlSessionStorage::load(
                transcript_fs(&ws), &path.to_string_lossy(), Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new()),
            ).await.unwrap();
            let hs = HarnessSession::new(Arc::new(storage), None);
            hs.append_message(rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text("start".into()), 1_000))).await.unwrap();
            let mut work = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "deepseek-v4-flash", 1_001);
            work.content = vec![Content::tool_call("call-1", "read", json!({"path": "hello.txt"}))];
            work.stop_reason = StopReason::ToolUse;
            hs.append_message(rpi_agent::AgentMessage::Assistant(Box::new(work))).await.unwrap();
            hs.append_custom_entry(STEER_ENTRY_TYPE, Some(json!({"entry_id": "e-held", "text": "go left", "status": "queued"}))).await.unwrap();
            hs.storage().release_writer_lease();
            drop(hs);
            remove_transcript_lock(&path);
        }

        let (url, _calls, _bodies) = fake_gateway_recording(0).await;
        let gateway = Gateway::with_proxy(&url, &url);
        let turns = RunningTurns::default();
        let _r = turns.claim(&s.id, "demo").await.unwrap();
        let mut next = fake_input(&s, &ws, "now continue", "clean");
        next.attachments = vec!["att-1".into(), "att-2".into()];
        next.vision = true;
        let outcome = within_budget("the next turn ends", run_turn(&store, &gateway, &turns, &info(&s), &ws, &next, Vec::new(), |_| {})).await;
        assert_eq!(outcome.status, "done", "{:?}", outcome.error);

        let rows = session_messages_read(&store, &s).await.unwrap();
        let steer = rows.iter().find(|r| r.text == "go left").expect("the delivered steer stands in the conversation");
        assert_eq!(steer.attachments, None, "the queued steer was sent without images: {rows:?}");
        let prompt = rows.iter().find(|r| r.text == "now continue").expect("the new message stands in the conversation");
        assert_eq!(prompt.attachments.as_deref(), Some(&["att-1".to_string(), "att-2".to_string()][..]), "GET /v1/sessions/:id keeps the message's images on its own row: {rows:?}");
        assert!(rows.iter().position(|r| r.text == "go left") < rows.iter().position(|r| r.text == "now continue"), "the steer still comes first: {rows:?}");
        turns.release(&s.id).await;
        let _ = std::fs::remove_dir_all(ws);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_steer_left_at_the_end_of_a_turn_is_queued_then_delivered_by_the_next_turn() {
        let (ws, store, s, _) = fake_turn_setup("sessions-steer-queued").await;
        let (url, calls, bodies) = scripted_gateway_recording_with_slow(
            vec![sse_text("first answer", "stop") + "data: [DONE]\n\n", sse_text("next answer", "stop") + "data: [DONE]\n\n"],
            1,
            30,
        )
        .await;
        let gateway = Gateway::with_proxy(&url, &url);
        let turns = RunningTurns::default();
        let running = turns.claim(&s.id, "demo").await.unwrap();
        let input = fake_input(&s, &ws, "start the slow turn", "first context");
        let (tx, mut rx) = mpsc::unbounded_channel();
        let turn_running = turns.clone();
        let turn_session = s.clone();
        let turn_ws = ws.clone();
        let handle = tokio::spawn({
            let store = store.reopen().unwrap();
            let gateway = gateway.clone();
            let input = input.clone();
            async move {
                run_turn(&store, &gateway, &turn_running, &info(&turn_session), &turn_ws, &input, Vec::new(), move |ev| {
                    let _ = tx.send(ev);
                })
                .await
            }
        });
        wait_until("the first model request started", || calls.load(Ordering::SeqCst) > 0).await;
        assert!(running.steer("queued please".into(), Vec::new()).await.unwrap().is_some(), "the running turn took the steer");
        assert!(stop_turn(&turns, &s.id).await, "the turn is running");
        let stopped = within_budget("the stop ends the turn", handle).await.unwrap();
        assert_eq!(stopped.status, "stopped", "{:?}", stopped.error);
        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }
        assert!(
            events.iter().any(|e| matches!(e, StreamEvent::Queued(t) if t == "queued please")),
            "the stream says the steer is queued, so the status line stops saying Steering…: {events:?}"
        );

        let rows = session_messages_read(&store, &store.session(&s.id).unwrap().unwrap()).await.unwrap();
        let queued = rows.iter().find(|r| r.text == "queued please").expect("the steer stands in the transcript");
        assert_eq!(queued.status.as_deref(), Some("queued"), "the session view shows it as queued: {rows:?}");
        let path = PathBuf::from(s.path.clone().unwrap());
        let first_meter = stopped.meter.as_ref().expect("the stopped turn hands the done frame the entry it wrote").row();
        let meters = meter_entries(&path).await;
        assert_eq!(meters.len(), 1, "the turn leaves one meter entry, after the steer it ended under: {meters:?}");
        assert_eq!(meters[0]["turn"], 1, "{}", meters[0]);
        let first_row = rows.iter().find(|r| r.role == "assistant").expect("the stopped turn's assistant row");
        assert_eq!(first_row.meter, Some(first_meter.clone()), "the reader shows the line on the turn's row, not dropped behind the queued steer: {rows:?}");
        assert!(first_meter["line"].as_str().unwrap().starts_with("turn 1 · this turn 11 in (3 cached) · 7 out · context "), "{}", first_meter["line"]);
        assert!(rows.iter().filter(|r| r.role != "assistant").all(|r| r.meter.is_none()), "the line sits on the turn's assistant row alone: {rows:?}");
        let usage = first_row.usage.as_ref().expect("the turn's assistant row carries usage");
        assert_eq!((usage["input"].as_u64(), usage["output"].as_u64(), usage["cached"].as_u64()), (Some(11), Some(7), Some(3)), "the gateway's measurement reaches the row behind the queued steer, the rule the meter follows: {usage}");
        turns.release(&s.id).await;

        let _r = turns.claim(&s.id, "demo").await.unwrap();
        let second = fake_input(&s, &ws, "now continue", "second context");
        let outcome = within_budget("the next turn ends", run_turn(&store, &gateway, &turns, &info(&s), &ws, &second, Vec::new(), |_| {})).await;
        assert_eq!(outcome.status, "done", "{:?}", outcome.error);
        let requests = bodies.lock().unwrap().clone();
        let delivered = requests.last().expect("the next model request").to_string();
        assert!(delivered.contains("queued please"), "the queued message reached the next turn: {delivered}");
        let meter_at = delivered.find("Session meter, for your information and not an instruction: turn 1").expect("the next turn's request carries the first turn's line, the steer it ended under included");
        let steer_at = delivered.find("queued please").expect("the queued message is in the request");
        assert!(meter_at < steer_at, "the line is the tail of its own turn, before the next turn's words: {delivered}");
        assert_eq!(delivered.matches("Session meter").count(), 1, "one muted line: {delivered}");
        let rows = session_messages_read(&store, &store.session(&s.id).unwrap().unwrap()).await.unwrap();
        let user: Vec<&SessionMessageRow> = rows.iter().filter(|r| r.role == "user").collect();
        assert_eq!(user.iter().filter(|r| r.text == "queued please").count(), 1, "the queued message appears once after delivery: {rows:?}");
        assert!(user.iter().any(|r| r.text == "queued please" && r.status.is_none()), "it is an ordinary message now: {rows:?}");
        let assistant: Vec<&SessionMessageRow> = rows.iter().filter(|r| r.role == "assistant").collect();
        assert_eq!(assistant.len(), 2, "the meter adds no row of its own: {rows:?}");
        assert_eq!(assistant[0].meter, Some(first_meter), "the first turn keeps its line once the steer is delivered: {rows:?}");
        let next_meter = outcome.meter.as_ref().expect("the next turn hands the done frame the entry it wrote").row();
        assert_eq!(assistant[1].meter, Some(next_meter.clone()), "the next turn's row carries its own line: {rows:?}");
        assert_eq!((next_meter["turn"].as_u64(), next_meter["session_input_tokens"].as_u64(), next_meter["session_output_tokens"].as_u64()), (Some(2), Some(22), Some(14)), "the running total covers the stopped turn too: {next_meter}");
        assert!(user.iter().all(|r| r.meter.is_none()), "never in the person's message: {rows:?}");
        assert_eq!(meter_entries(&path).await.len(), 2, "one meter entry per turn");
        turns.release(&s.id).await;
        let _ = std::fs::remove_dir_all(ws);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_steered_message_is_delivered_before_the_next_model_call_and_the_turn_does_not_end() {
        steer_mid_turn("sessions-steer-turn", "read-only", read_call_script(), None).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_steered_message_is_delivered_after_a_long_tool_call() {
        if !sandbox_exec_available() {
            eprintln!("sandbox-exec is unavailable on this host; skipping the long-command steering test");
            return;
        }
        let first = format!(
            "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
            json!({"id": "chat-1", "choices": [{"delta": {"content": "Running a command."}, "finish_reason": null}]}),
            json!({"choices": [{"delta": {"tool_calls": [{
                "index": 0, "id": "call-1",
                "function": {"name": "bash", "arguments": "{\"command\":\"sleep 2\"}"}
            }]}, "finish_reason": "tool_calls"}]}),
        );
        steer_mid_turn("sessions-steer-long-tool", "workspace-write", first, Some("bash")).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_steer_after_the_turn_ended_is_not_queued() {
        let (ws, store, s, _) = fake_turn_setup("sessions-steer-after-end").await;
        let (url, _calls) = fake_gateway(false).await;
        let gateway = Gateway::with_proxy(&url, &url);
        let turns = RunningTurns::default();
        let running = turns.claim(&s.id, "demo").await.unwrap();
        let input = fake_input(&s, &ws, "read hello.txt", "clean");
        let outcome = within_budget("the turn ends", run_turn(&store, &gateway, &turns, &info(&s), &ws, &input, Vec::new(), |_| {})).await;
        assert_eq!(outcome.status, "done", "{:?}", outcome.error);
        assert_eq!(running.steer("too late".into(), Vec::new()).await.unwrap(), None);
        turns.release(&s.id).await;
        assert!(turns.claim(&s.id, "demo").await.is_ok(), "an ordinary turn can start after the released one");
        let _ = std::fs::remove_dir_all(ws);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_steer_that_arrives_before_the_agent_waits_and_is_not_refused() {
        let turns = RunningTurns::default();
        let running = turns.claim("sessions-steer-startup", "demo").await.unwrap();
        let ended = running.clone();
        let finisher = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            ended.finished.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        let started = std::time::Instant::now();
        assert_eq!(
            running.steer("go left".into(), Vec::new()).await.unwrap(),
            None,
            "the turn ended before it had an agent: the caller sends it as an ordinary message"
        );
        finisher.await.unwrap();
        assert!(started.elapsed() < Duration::from_secs(2), "the wait follows the turn instead of giving up after three seconds: {:?}", started.elapsed());
    }
