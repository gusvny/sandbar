    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_wake_source_is_on_the_rounds_user_row_and_the_model_reads_the_marker() {
        let data = test_dir("sessions-wake-source");
        let path = chat_transcript_path(&data, "demo", "261207-w4ke");
        let workspace = data.join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        create_transcript(&path, "261207-w4ke", &workspace).await.unwrap();
        let storage = JsonlSessionStorage::load(
            transcript_fs(&workspace), &path.to_string_lossy(), Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new()),
        ).await.unwrap();
        let hs = HarnessSession::new(Arc::new(storage), None);
        let source = json!({"kind": "time", "subscription": "261207-sub1", "condition": "interval", "coalesced": 2});
        hs.append_custom_entry(WAKE_ENTRY_TYPE, Some(source.clone())).await.unwrap();
        hs.append_message(rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text("⏰ fault-suite\nthe suite is green".into()), 1_000))).await.unwrap();
        let mut answer = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "deepseek-v4-flash", 1_001);
        answer.content = vec![Content::text("on it")];
        answer.stop_reason = StopReason::Stop;
        hs.append_message(rpi_agent::AgentMessage::Assistant(Box::new(answer))).await.unwrap();
        drop(hs);

        let rows = read_transcript(&path).await.unwrap();
        assert!(rows[0].text.contains("⏰ fault-suite\nthe suite is green"), "the prompt's text is unchanged: {:?}", rows[0]);
        assert_eq!(rows[0].source.as_ref(), Some(&source), "the row carries the subscription, its condition and its count");
        assert!(rows[1].source.is_none(), "only the wake-up's own row carries the source");

        let entries = sandbar_agent::history::transcript_entries(&path).await.unwrap();
        let entry = entries.iter().find(|e| matches!(e, Entry::Custom(c) if c.custom_type == WAKE_ENTRY_TYPE)).expect("the wake entry is in the file");
        let Entry::Custom(custom) = entry else { panic!("a custom entry") };
        let messages = wake_projector()(custom, 0, &entries);
        assert_eq!(messages.len(), 1);
        let rpi_agent::AgentMessage::User(message) = &messages[0] else { panic!("a user message") };
        let marker = text_of_user(&message.content);
        assert!(marker.contains("not an instruction from the person") && marker.contains("261207-sub1") && marker.contains("2 fires"), "{marker}");
        assert!(!marker.contains("the suite is green"), "the marker is added before the text, not in place of it: {marker}");
        assert!(sandbar_agent::history::entry_projectors().contains_key(WAKE_ENTRY_TYPE));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn context_usage_is_the_last_model_calls_prompt_against_the_window() {
        let data = test_dir("sessions-context-usage");
        let path = chat_transcript_path(&data, "demo", "251202-c0nt");
        let workspace = data.join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        create_transcript(&path, "251202-c0nt", &workspace).await.unwrap();
        let storage = JsonlSessionStorage::load(
            transcript_fs(&workspace), &path.to_string_lossy(), Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new()),
        ).await.unwrap();
        let hs = HarnessSession::new(Arc::new(storage), None);
        hs.append_message(rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text("first".into()), 1_000))).await.unwrap();
        let mut first = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "deepseek-v4-flash", 1_001);
        first.content = vec![Content::tool_call("call-1", "read", json!({"path": "a"}))];
        first.usage = Usage { input: 11, output: 7, cache_read: 30, cache_write: 2, total_tokens: 50, ..Usage::zero() };
        first.stop_reason = StopReason::ToolUse;
        hs.append_message(rpi_agent::AgentMessage::Assistant(Box::new(first))).await.unwrap();
        let mut last = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "deepseek-v4-flash", 1_003);
        last.content = vec![Content::text("done")];
        last.usage = Usage { input: 9, output: 5, cache_read: 4, cache_write: 1, total_tokens: 19, ..Usage::zero() };
        last.stop_reason = StopReason::Stop;
        hs.append_message(rpi_agent::AgentMessage::Assistant(Box::new(last))).await.unwrap();

        let context = read_context(&path, 1_000_000).await.unwrap();
        assert_eq!(context.used_tokens, 14, "the last model call's prompt tokens: 9 uncached + 4 cached + 1 written");
        assert_eq!(context.window_tokens, 1_000_000);
        assert_eq!(context.turns, 2, "both model calls of the conversation are counted");
        assert_eq!(context.view(), json!({"used_tokens": 14, "window_tokens": 1_000_000, "turns": 2, "summarised_tokens": 0}), "nothing has fallen out of this short conversation: nothing summarised");

        let custom = read_context(&path, 200_000).await.unwrap();
        assert_eq!(custom.window_tokens, 200_000, "a catalogue window is passed through");

        let empty = read_context(&data.join("no-such-transcript.jsonl"), 1_000_000).await.unwrap();
        assert_eq!(empty, ContextUsage { used_tokens: 0, window_tokens: 1_000_000, turns: 0, summarised_tokens: 0 });
        assert_eq!(ContextUsage::from_call(&Usage::zero(), 0, 1_000), ContextUsage { used_tokens: 0, window_tokens: 1_000, turns: 0, summarised_tokens: 0 });
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_context_meter_reports_the_whole_conversation_not_the_windowed_request() {
        let data = test_dir("sessions-context-windowed");
        let path = chat_transcript_path(&data, "demo", "251202-c0n2");
        let workspace = data.join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        create_transcript(&path, "251202-c0n2", &workspace).await.unwrap();
        let storage = JsonlSessionStorage::load(
            transcript_fs(&workspace), &path.to_string_lossy(), Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new()),
        ).await.unwrap();
        let hs = HarnessSession::new(Arc::new(storage), None);
        hs.append_message(rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text("first".into()), 1_000))).await.unwrap();
        let mut last = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "deepseek-v4-flash", 1_001);
        last.content = vec![Content::text("done")];
        last.usage = Usage { input: 149_000, output: 5, cache_read: 1_000, cache_write: 0, total_tokens: 150_005, ..Usage::zero() };
        last.stop_reason = StopReason::Stop;
        hs.append_message(rpi_agent::AgentMessage::Assistant(Box::new(last))).await.unwrap();
        hs.append_custom_entry(sandbar_agent::history::HISTORY_ENTRY_TYPE, Some(json!({
            "summary": "the earlier conversation",
            "summarised_tokens": 254_000,
            "upto": "a-0",
        }))).await.unwrap();

        let context = read_context(&path, 1_000_000).await.unwrap();
        assert_eq!(context.summarised_tokens, 254_000);
        assert_eq!(context.used_tokens, 404_000, "the conversation (150k window + 254k summarised), not the 150k windowed request: {}", context.used_tokens);
        assert_eq!(context.view(), json!({"used_tokens": 404_000, "window_tokens": 1_000_000, "turns": 1, "summarised_tokens": 254_000}));
        let _ = std::fs::remove_dir_all(data);
    }

    fn measured_call(text: &str, finish_reason: &str, prompt_tokens: i64, cached_tokens: i64) -> String {
        let frame = json!({"id": "chat", "choices": [{"delta": {"content": text}, "finish_reason": finish_reason}], "usage": {"prompt_tokens": prompt_tokens, "completion_tokens": 5, "prompt_tokens_details": {"cached_tokens": cached_tokens}}});
        format!("data: {frame}\n\ndata: [DONE]\n\n")
    }

    fn measured_tool_call(name: &str, arguments: &str, prompt_tokens: i64, cached_tokens: i64) -> String {
        let tool = json!({"id": "chat", "choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call-1", "function": {"name": name, "arguments": arguments}}]}, "finish_reason": "tool_calls"}]});
        let usage = json!({"id": "chat", "choices": [], "usage": {"prompt_tokens": prompt_tokens, "completion_tokens": 5, "prompt_tokens_details": {"cached_tokens": cached_tokens}}});
        format!("data: {tool}\n\ndata: {usage}\n\ndata: [DONE]\n\n")
    }

    async fn a_transcript_whose_turn_measured_nothing(path: &Path, workspace: &Path) {
        let storage = JsonlSessionStorage::load(
            transcript_fs(workspace), &path.to_string_lossy(), Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new()),
        )
        .await
        .unwrap();
        let hs = HarnessSession::new(Arc::new(storage), None);
        hs.append_message(rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text("first".into()), 1_000))).await.unwrap();
        for at in [1_001, 1_002] {
            let mut failed = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "deepseek-v4-flash", at);
            failed.content = vec![Content::text("HTTP 502")];
            failed.stop_reason = StopReason::Error;
            hs.append_message(rpi_agent::AgentMessage::Assistant(Box::new(failed))).await.unwrap();
        }
    }

    async fn a_turn_streaming(ws: &Path, store: &Store, s: &SessionRow, script: Vec<String>) -> (TurnOutcome, Vec<StreamEvent>) {
        let (url, _calls) = scripted_gateway(script).await;
        let gateway = Gateway::with_proxy(&url, &url);
        let turns = RunningTurns::default();
        let _r = turns.claim(&s.id, "demo").await.unwrap();
        let input = fake_input(s, ws, "read hello.txt", "clean");
        let mut events = Vec::new();
        let outcome = run_turn(store, &gateway, &turns, &info(s), ws, &input, Vec::new(), |ev| events.push(ev)).await;
        turns.release(&s.id).await;
        (outcome, events)
    }

    fn contexts_of(events: &[StreamEvent]) -> Vec<ContextUsage> {
        events.iter().filter_map(|e| if let StreamEvent::Context(context) = e { Some(*context) } else { None }).collect()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_running_turn_streams_its_context_after_each_model_call() {
        let (ws, store, s, _) = fake_turn_setup("sessions-context-stream").await;
        let path = PathBuf::from(s.path.clone().unwrap());
        a_transcript_whose_turn_measured_nothing(&path, &ws).await;
        assert_eq!(read_context(&path, 1_000_000).await.unwrap().used_tokens, 0, "the view cannot say what the conversation occupies: nothing was ever measured");

        let (outcome, events) = a_turn_streaming(&ws, &store, &s, vec![
            measured_tool_call("read", "{\"path\":\"hello.txt\"}", 60_183, 18_300),
            measured_call("The file says hi.", "stop", 60_400, 18_400),
        ]).await;
        assert_eq!(outcome.status, "done", "{:?}", outcome.error);

        let contexts = contexts_of(&events);
        assert_eq!(contexts.len(), 2, "one after each of the turn's two model calls: {events:?}");
        assert_eq!(contexts[0], ContextUsage { used_tokens: 60_183, window_tokens: 1_000_000, turns: 3, summarised_tokens: 0 }, "the first call's prompt, counted as the conversation's third model call");
        assert_eq!(contexts[1], ContextUsage { used_tokens: 60_400, window_tokens: 1_000_000, turns: 4, summarised_tokens: 0 });
        let first = events.iter().position(|e| matches!(e, StreamEvent::Context(_))).unwrap();
        let tool_end = events.iter().position(|e| matches!(e, StreamEvent::Tool { phase, name, .. } if phase == "end" && name == "read")).expect("the tool's end streams");
        assert!(first < tool_end, "the figure follows the model call, before the tool it asked for has returned: {events:?}");
        let frame = StreamEvent::Context(contexts[1]).frame();
        let (event, data) = frame.strip_suffix("\n\n").unwrap().split_once("\ndata: ").expect("an SSE frame");
        assert_eq!(event, "event: context");
        assert_eq!(serde_json::from_str::<Value>(data).unwrap(), contexts[1].view(), "the frame the stream carries");
        assert_eq!(read_context(&path, 1_000_000).await.unwrap(), contexts[1], "the view after the turn carries the figure the stream ended on");
        let _ = std::fs::remove_dir_all(ws);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_model_call_that_measured_nothing_sends_no_context() {
        let (ws, store, s, _) = fake_turn_setup("sessions-context-unmeasured").await;
        let (outcome, events) = a_turn_streaming(&ws, &store, &s, vec![
            measured_tool_call("read", "{\"path\":\"hello.txt\"}", 60_183, 18_300),
            sse_text("The file says hi.", "stop") + "data: [DONE]\n\n",
        ]).await;
        assert_eq!(outcome.status, "done", "{:?}", outcome.error);
        assert_eq!(contexts_of(&events), vec![ContextUsage { used_tokens: 60_183, window_tokens: 1_000_000, turns: 1, summarised_tokens: 0 }], "the measured call's figure stands over the call after it that carried none: {events:?}");
        let _ = std::fs::remove_dir_all(ws);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_running_turn_streams_the_context_with_what_its_summary_covers() {
        let (ws, store, s, _) = fake_turn_setup("sessions-context-summary").await;
        let path = PathBuf::from(s.path.clone().unwrap());
        let storage = JsonlSessionStorage::load(
            transcript_fs(&ws), &path.to_string_lossy(), Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new()),
        )
        .await
        .unwrap();
        let hs = HarnessSession::new(Arc::new(storage), None);
        hs.append_custom_entry(sandbar_agent::history::HISTORY_ENTRY_TYPE, Some(json!({"summary": "the earlier conversation", "summarised_tokens": 254_000, "upto": null}))).await.unwrap();
        drop(hs);

        let (outcome, events) = a_turn_streaming(&ws, &store, &s, vec![
            measured_tool_call("read", "{\"path\":\"hello.txt\"}", 60_183, 18_300),
            measured_call("The file says hi.", "stop", 60_400, 18_400),
        ]).await;
        assert_eq!(outcome.status, "done", "{:?}", outcome.error);
        assert_eq!(contexts_of(&events).last(), Some(&ContextUsage { used_tokens: 314_400, window_tokens: 1_000_000, turns: 2, summarised_tokens: 254_000 }), "the whole conversation: the call's prompt and what the summary covers");
        assert_eq!(read_context(&path, 1_000_000).await.unwrap(), *contexts_of(&events).last().unwrap(), "the view agrees");
        let _ = std::fs::remove_dir_all(ws);
    }

    #[test]
    fn the_turn_input_names_the_user_row_and_the_permission_it_runs_under() {
        let input = SessionTurnInput {
            session: "251201-aB3d".into(), role: "assistant".into(), model: "deepseek-v4-flash".into(),
            user_message_id: 7, text: "what is in this image?".into(), source: None, context: "clean".into(),
            attachments: vec![],
            workspace: PathBuf::from("/work/repo"), role_prompt: Some("role".into()),
            preamble: "rules".into(), permission: "workspace-write".into(), readonly_git: Vec::new(), vision: true, thinking: "medium".into(), bash_timeout_s: sandbar_agent::types::DEFAULT_SESSION_BASH_TIMEOUT_S, job_wait_s: sandbar_agent::types::DEFAULT_SESSION_JOB_WAIT_S, stall_s: sandbar_agent::types::DEFAULT_SESSION_STALL_S,

            history: sandbar_agent::history::HistoryPolicy::default(),
        };
        assert_eq!((input.user_message_id, input.permission.as_str(), input.vision), (7, "workspace-write", true));
    }


    #[test]
    fn only_the_latest_working_tree_context_entry_is_projected() {
        use rpi_harness::session::types::{CustomEntry, EntryBase};
        let context = |id: &str, summary: &str| Entry::Custom(CustomEntry {
            base: EntryBase { entry_type: "custom".into(), id: id.into(), seq: 1, parent_id: None, timestamp: 1 },
            custom_type: CONTEXT_ENTRY_TYPE.into(),
            data: Some(json!({"intro": "context intro", "summary": summary})),
        });
        let first = context("c1", "old summary");
        let second = context("c2", "new summary");
        let entries = vec![first, second];
        let (Entry::Custom(first), Entry::Custom(second)) = (&entries[0], &entries[1]) else { panic!("context entries") };
        let projector = context_projector();
        assert!(projector(first, 0, &entries).is_empty(), "an older summary is not current context");
        let projected = projector(second, 1, &entries);
        assert_eq!(projected.len(), 1);
        let rpi_agent::AgentMessage::User(message) = &projected[0] else { panic!("context is a user message") };
        let UserContent::Text(text) = &message.content else { panic!("context is text") };
        assert!(text.contains("new summary") && !text.contains("old summary"), "{text}");
    }

    #[test]
    fn the_context_intro_says_the_project_root_is_shared_and_untracked() {
        assert!(CONTEXT_INTRO.contains("The project root is shared: notes there are not tracked by git"), "{CONTEXT_INTRO}");
        assert!(CONTEXT_INTRO.contains("workspace-write role may write there"), "{CONTEXT_INTRO}");
    }
