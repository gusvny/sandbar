    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_old_chat_session_migrates_its_rows_into_a_transcript_and_marks_the_path() {
        let data = test_dir("sessions-migration");
        let store = Store::open(&data).unwrap();
        let id = "251202-migr";
        let s = session(id, "demo", "Orca", false);
        store.insert_session(&s).unwrap();
        store.insert_session_message(&SessionMessageRow { meter: None, session_id: id.into(), history_cap: None, history_dropped: None, ..msg(0, "user", "hello") }).unwrap();
        let mut usage = json!({"input": 10, "output": 2, "cached": 5, "turns": 1});
        usage["token_id"] = json!("tok-old");
        store.insert_session_message(&SessionMessageRow { meter: None,
            id: 0, session_id: id.into(), at: sandbar_ctl::store::now(), role: "assistant".into(), text: "hi".into(),
            source: None, model: Some("deepseek-v4-flash".into()), status: Some("done".into()), usage: Some(usage),
            turns: Some(1), context: None, history_cap: None, history_dropped: None, attachments: None, tool_calls: None, permission: None,
        }).unwrap();
        let path = migrate_session(&store, &data, &info(&s)).await.unwrap();
        assert_eq!(path, chat_transcript_path(&data, "demo", id));
        assert!(path.is_file(), "the migration writes Pi's JSONL file");
        let fell_asleep = store.session(id).unwrap().unwrap();
        assert_eq!(fell_asleep.path.as_deref(), Some(path.to_string_lossy().as_ref()));
        let rows = session_messages_read(&store, &fell_asleep).await.unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].role.as_str(), rows[0].text.as_str()), ("user", "hello"));
        assert_eq!((rows[1].role.as_str(), rows[1].text.as_str()), ("assistant", "hi"));
        assert_eq!(rows[1].model.as_deref(), Some("deepseek-v4-flash"));
        assert_eq!(rows[1].usage.as_ref().unwrap()["input"], 10);
        assert_eq!(rows[1].usage.as_ref().unwrap()["output"], 2);
        assert_eq!(migrate_legacy_sessions(&store, &data).await.unwrap(), 0, "the path is marked, so a second start does not migrate again");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn transcript_usage_entries_keep_every_turns_gateway_token_for_revocation() {
        let data = test_dir("sessions-token-ids");
        let id = "251202-t0k3";
        let path = chat_transcript_path(&data, "demo", id);
        let ws = data.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        create_transcript(&path, id, &ws).await.unwrap();
        let storage = JsonlSessionStorage::load(
            transcript_fs(&ws), &path.to_string_lossy(), Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new()),
        ).await.unwrap();
        let hs = HarnessSession::new(Arc::new(storage), None);
        hs.append_custom_entry(USAGE_ENTRY_TYPE, Some(json!({"token_id": "tok-1"}))).await.unwrap();
        hs.append_custom_entry(USAGE_ENTRY_TYPE, Some(json!({"token_id": "tok-2"}))).await.unwrap();
        drop(hs);
        assert_eq!(transcript_token_ids(&path).await, vec!["tok-1".to_owned(), "tok-2".to_owned()]);

        let store = Store::open(&data).unwrap();
        let mut s = session(id, "demo", "Orca", false);
        s.path = Some(path.to_string_lossy().into_owned());
        s.gateway_token_id = Some("tok-3".into());
        store.insert_session(&s).unwrap();
        assert_eq!(session_token_ids(&store, id).await, vec!["tok-1".to_owned(), "tok-2".to_owned(), "tok-3".to_owned()]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn reading_a_transcript_returns_messages_tool_calls_model_and_usage() {
        let data = test_dir("sessions-read-transcript");
        let path = chat_transcript_path(&data, "demo", "251202-r3ad");
        let workspace = data.join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        create_transcript(&path, "251202-r3ad", &workspace).await.unwrap();
        let storage = JsonlSessionStorage::load(
            transcript_fs(&workspace), &path.to_string_lossy(), Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new()),
        ).await.unwrap();
        let hs = HarnessSession::new(Arc::new(storage), None);
        hs.append_message(rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text("read hello.txt".into()), 1_000))).await.unwrap();
        let mut first = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "deepseek-v4-flash", 1_001);
        first.content = vec![Content::text("Reading."), Content::tool_call("call-1", "read", json!({"path": "hello.txt"}))];
        first.usage = Usage { input: 11, output: 7, cache_read: 3, total_tokens: 18, ..Usage::zero() };
        first.stop_reason = StopReason::ToolUse;
        hs.append_message(rpi_agent::AgentMessage::Assistant(Box::new(first))).await.unwrap();
        let result = rpi_ai::types::ToolResultMessage {
            role: Default::default(), tool_call_id: "call-1".into(), tool_name: "read".into(),
            content: vec![Content::text("hi\n")], details: None, usage: None,
            added_tool_names: vec![], is_error: false, timestamp: 1_002,
        };
        hs.append_message(rpi_agent::AgentMessage::ToolResult(Box::new(result))).await.unwrap();
        let mut last = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "deepseek-v4-flash", 1_003);
        last.content = vec![Content::text("The file says hi.")];
        last.usage = Usage { input: 9, output: 5, cache_read: 4, total_tokens: 14, ..Usage::zero() };
        last.stop_reason = StopReason::Stop;
        hs.append_message(rpi_agent::AgentMessage::Assistant(Box::new(last))).await.unwrap();

        let rows = read_transcript(&path).await.unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].role.as_str(), rows[0].text.as_str()), ("user", "read hello.txt"));
        let assistant = &rows[1];
        assert_eq!(assistant.role, "assistant");
        assert!(assistant.text.contains("Reading.") && assistant.text.contains("The file says hi."), "{}", assistant.text);
        assert_eq!(assistant.model.as_deref(), Some("deepseek-v4-flash"));
        assert_eq!(assistant.status.as_deref(), Some("done"));
        assert_eq!(assistant.turns, Some(2));
        let usage = assistant.usage.as_ref().unwrap();
        assert_eq!((usage["input"].as_i64(), usage["output"].as_i64(), usage["cached"].as_i64()), (Some(20), Some(12), Some(7)));
        let calls = assistant.tool_calls.as_ref().and_then(Value::as_array).unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["name"], "read");
        assert_eq!(calls[0]["arguments"]["path"], "hello.txt");
        assert_eq!(calls[0]["result"], "hi\n");
        assert_eq!(calls[0]["is_error"], false);
    }

    async fn a_broken_long_transcript(path: &Path, workspace: &Path, id: &str, turns: usize, answer: &str) {
        create_transcript(path, id, workspace).await.unwrap();
        let storage =
            JsonlSessionStorage::load(transcript_fs(workspace), &path.to_string_lossy(), Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new()))
                .await
                .unwrap();
        let hs = HarnessSession::new(Arc::new(storage), None);
        for n in 0..turns {
            let at = 1_000 + 2 * n as i64;
            let question = format!("question {n}: {}", "the same words again and again ".repeat(60));
            hs.append_message(rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text(question), at))).await.unwrap();
            let mut reply = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "deepseek-v4-flash", at + 1);
            reply.content = vec![Content::text(format!("answer {n}"))];
            reply.stop_reason = StopReason::Stop;
            hs.append_message(rpi_agent::AgentMessage::Assistant(Box::new(reply))).await.unwrap();
        }
        hs.append_message(rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text("the last question".into()), 9_000))).await.unwrap();
        let mut last = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "deepseek-v4-flash", 9_001);
        last.content = vec![Content::text(answer)];
        last.stop_reason = StopReason::Stop;
        hs.append_message(rpi_agent::AgentMessage::Assistant(Box::new(last))).await.unwrap();
        drop(hs);
        let text = std::fs::read_to_string(path).unwrap();
        let mut lines: Vec<&str> = text.lines().collect();
        lines.insert(lines.len() / 2, "the writer died here: this line is not an entry");
        let mut broken = lines.join("\n");
        broken.push_str("\n{\"kind\":\"entry\",\"seq\":9999999,\"type\":\"message\"");
        std::fs::write(path, broken).unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_tail_read_names_the_last_message_of_a_broken_long_transcript_and_reads_only_its_tail() {
        let data = test_dir("sessions-transcript-tail");
        let workspace = data.join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        let path = chat_transcript_path(&data, "demo", "261210-t41l");
        a_broken_long_transcript(&path, &workspace, "261210-t41l", 150, "the last answer, in the tail").await;
        let size = std::fs::metadata(&path).unwrap().len();
        assert!(size > PREVIEW_TAIL_BYTES * 2, "the fixture is longer than one tail read: {size} bytes");

        let tail = read_transcript_tail(&path).await.unwrap();
        assert_eq!(tail.rows.last().map(|m| (m.role.as_str(), m.text.as_str())), Some(("assistant", "the last answer, in the tail")), "the last whole message, past the broken line in the middle and the torn line at the end");
        assert!(tail.bytes_read <= PREVIEW_TAIL_MAX_BYTES, "a tail read is bounded: {} bytes", tail.bytes_read);
        assert!(tail.bytes_read < size / 2, "the tail read {} of the transcript's {size} bytes", tail.bytes_read);
        assert_eq!(transcript_last_message(&path).await.unwrap().map(|m| sandbar_ctl::sessions::preview_of(&m)), Some("assistant: the last answer, in the tail".to_owned()));

        let whole = read_transcript(&path).await.unwrap();
        assert_eq!(whole.len(), 2 * 150 + 3, "a whole-file read of the same file keeps every whole message and adds one report: {whole:?}");
        assert_eq!(whole[whole.len() - 2].text, "the last answer, in the tail");
        let unreadable: Vec<usize> = std::fs::read_to_string(&path).unwrap().lines().enumerate().filter(|(_, line)| !line.ends_with('}')).map(|(at, _)| at + 1).collect();
        assert_eq!(unreadable.len(), 2, "the broken line in the middle and the torn line at the end: {unreadable:?}");
        assert_eq!(
            whole.last().unwrap().text,
            format!("Lines {} and {} of this conversation's transcript could not be read and they were left out.", unreadable[0], unreadable[1]),
            "those two lines cost themselves and nothing else"
        );
        assert!(read_transcript_tail(&data.join("no-such-transcript.jsonl")).await.unwrap().rows.is_empty(), "a session with no transcript has no preview and no error");
        let _ = std::fs::remove_dir_all(&data);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_tail_read_grows_until_the_turns_opening_message_is_in_it() {
        let data = test_dir("sessions-transcript-tail-grows");
        let workspace = data.join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        let path = chat_transcript_path(&data, "demo", "261210-gr0w");
        create_transcript(&path, "261210-gr0w", &workspace).await.unwrap();
        let storage = JsonlSessionStorage::load(
            transcript_fs(&workspace), &path.to_string_lossy(), Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new()),
        ).await.unwrap();
        let hs = HarnessSession::new(Arc::new(storage), None);
        hs.append_message(rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text("read the big file".into()), 1_000))).await.unwrap();
        let mut call = AssistantMessage::empty(Api::OpenaiCompletions, "sandbar-gateway", "deepseek-v4-flash", 1_001);
        call.content = vec![Content::text("Reading it."), Content::tool_call("call-1", "read", json!({"path": "big.txt"}))];
        call.stop_reason = StopReason::ToolUse;
        hs.append_message(rpi_agent::AgentMessage::Assistant(Box::new(call))).await.unwrap();
        let big = rpi_ai::types::ToolResultMessage {
            role: Default::default(), tool_call_id: "call-1".into(), tool_name: "read".into(),
            content: vec![Content::text("a line of the big file\n".repeat(20_000))], details: None, usage: None,
            added_tool_names: vec![], is_error: false, timestamp: 1_002,
        };
        hs.append_message(rpi_agent::AgentMessage::ToolResult(Box::new(big))).await.unwrap();
        drop(hs);
        let size = std::fs::metadata(&path).unwrap().len();
        assert!(size > PREVIEW_TAIL_BYTES * 2, "the turn's own tool result is longer than one tail read: {size} bytes");

        let tail = read_transcript_tail(&path).await.unwrap();
        assert!(tail.bytes_read > PREVIEW_TAIL_BYTES && tail.bytes_read <= PREVIEW_TAIL_MAX_BYTES, "the read grew past the first step but stayed bounded: {} bytes", tail.bytes_read);
        assert_eq!(tail.rows.last().map(|m| (m.role.as_str(), m.text.as_str())), Some(("assistant", "Reading it.")), "the turn's assistant row, not an empty preview from a tail that began inside the tool result");
        assert_eq!(read_transcript(&path).await.unwrap().last().map(|m| m.text.clone()), Some("Reading it.".to_owned()), "the whole-file read agrees: the growing tail names the same row");
        let _ = std::fs::remove_dir_all(&data);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn deleting_a_chat_session_removes_its_directory_but_keeps_task_and_agent_transcripts() {
        let data = test_dir("sessions-delete-files");
        let store = Store::open(&data).unwrap();
        let id = "251202-d3l3";
        let mut s = session(id, "demo", "Orca", false);
        let path = chat_transcript_path(&data, "demo", id);
        create_transcript(&path, id, &data).await.unwrap();
        s.path = Some(path.to_string_lossy().into_owned());
        store.insert_session(&s).unwrap();
        let dir = path.parent().unwrap().to_path_buf();
        std::fs::create_dir_all(dir.join("attachments")).unwrap();
        remove_session_files(&data, &info(&s)).unwrap();
        assert!(!dir.exists(), "a deleted chat session takes its transcript and attachments");

        for kind in ["task", "agent"] {
            let mut other = session("251202-k33p", "demo", "Manta", false);
            other.kind = kind.into();
            let dir = if kind == "task" { data.join("sessions/tasks/2025/12/251202-k33p") } else { data.join("sessions/agent/demo/251202-k33p") };
            std::fs::create_dir_all(&dir).unwrap();
            other.path = Some(dir.join("transcript.jsonl").to_string_lossy().into_owned());
            remove_session_files(&data, &info(&other)).unwrap();
            assert!(dir.exists(), "{kind} transcripts are kept for later pruning");
        }
        let _ = std::fs::remove_dir_all(&data);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn deleting_a_bot_session_removes_the_directory_its_transcript_is_read_from() {
        let data = test_dir("sessions-delete-bot-files");
        let store = Store::open(&data).unwrap();
        let read = "251205-5EgR";
        let mut bot = session(read, "sandbar", "Orca", true);
        bot.kind = "bot".into();
        bot.bot_name = Some("Orca".into());
        store.insert_session(&bot).unwrap();
        ensure_session_transcript(&store, &data, &info(&bot)).await.unwrap();
        let read_row = store.blocking().session(read).await.unwrap().unwrap();
        let read_path = PathBuf::from(read_row.path.as_deref().unwrap());
        let read_dir = read_path.parent().unwrap().to_path_buf();
        assert_eq!(read_dir, session_transcript_dir(&data, "bot", "sandbar", read), "a bot's transcript lives in the chat tree, where the reader looks");
        assert!(read_path.is_file(), "the reader's path is a file the reader reads");
        std::fs::create_dir_all(read_dir.join("attachments")).unwrap();
        let state = session_control_dir(&data, read);
        std::fs::create_dir_all(&state).unwrap();
        remove_session_files(&data, &info(&read_row)).unwrap();
        assert!(!read_dir.exists(), "a deleted bot takes the directory its transcript is read from, attachments with it");
        assert!(state.exists(), "the sandbox state is another removal's, not the transcript's");

        let unread = "251205-nEvR";
        let mut never_read = session(unread, "sandbar", "Manta", true);
        never_read.kind = "bot".into();
        std::fs::create_dir_all(chat_transcript_path(&data, "sandbar", unread)).unwrap();
        remove_session_files(&data, &info(&never_read)).unwrap();
        assert!(!session_transcript_dir(&data, "chat", "sandbar", unread).exists(), "a bot that was never read has no path yet: the directory the reader would open goes");

        let mut elsewhere = session("251205-0thR", "sandbar", "Krill", true);
        elsewhere.kind = "bot".into();
        elsewhere.path = Some(data.join("sessions/chat/sandbar/2025/12/keep/transcript.jsonl").to_string_lossy().into_owned());
        std::fs::create_dir_all(data.join("sessions/chat/sandbar/2025/12/keep")).unwrap();
        let refused = remove_session_files(&data, &info(&elsewhere)).unwrap_err().to_string();
        assert!(refused.contains("is not the directory of session 251205-0thR"), "a path that is not the session's own directory removes nothing: {refused}");
        assert!(data.join("sessions/chat/sandbar/2025/12/keep").is_dir());
        let _ = std::fs::remove_dir_all(&data);
    }
