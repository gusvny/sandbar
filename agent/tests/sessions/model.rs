    #[test]
    fn the_model_entry_takes_the_limit_the_gateway_catalogue_declares_and_keeps_384000_without_one() {
        let v = serde_json::json!({"object": "list", "data": [
            {"id": "glm-5.3-flash", "object": "model", "owned_by": "zai-coding-cn", "vision": false, "max_output_tokens": 131072,
             "thinking_format": "zai", "reasoning_efforts": {"low": "high", "medium": "high", "high": "high", "max": "max"}},
            {"id": "deepseek-v4-pro", "object": "model", "owned_by": "deepseek", "vision": false, "max_output_tokens": null,
             "thinking_format": "deepseek", "reasoning_efforts": null}
        ]});
        let catalog = sandbar_ctl::gateway::model_catalog_from_value(&v).unwrap();
        let settings = sandbar_ctl::gateway::model_settings(&catalog, "glm-5.3-flash");
        assert_eq!(settings.max_output_tokens, 131_072);
        assert_eq!(settings.thinking_format.as_deref(), Some("zai"));
        assert_eq!(settings.reasoning_efforts["medium"], "high");
        let zai = gateway_model("glm-5.3-flash", "http://127.0.0.1:8793", false, &settings);
        assert_eq!(zai.max_tokens, 131_072, "the provider's declared limit is the request's max_tokens");
        assert_eq!(zai.context_window, sandbar_agent::model::DEFAULT_CONTEXT_WINDOW, "the context window the session view reads does not move with the output limit");
        assert_eq!(zai.thinking_level_map.as_ref().and_then(|m| m.get(&rpi_ai::ThinkingLevel::Medium)), Some(&Some("high".to_owned())), "the provider's effort map reaches the model entry");
        let settings = sandbar_ctl::gateway::model_settings(&catalog, "deepseek-v4-pro");
        let deepseek = gateway_model("deepseek-v4-pro", "http://127.0.0.1:8793", false, &settings);
        assert_eq!(deepseek.max_tokens, 384_000, "a model whose provider declares no limit keeps today's value");
        assert_eq!(deepseek.context_window, sandbar_agent::model::DEFAULT_CONTEXT_WINDOW);
        assert!(deepseek.thinking_level_map.is_none(), "a provider that declares no map keeps the caller's default mapping");
    }

    #[test]
    fn adapter_lines_still_become_stream_events_and_frames() {
        let t = adapter_line_to_event(r#"{"type":"text","delta":"hi"}"#).unwrap();
        assert!(matches!(t, StreamEvent::Text(_)));
        assert_eq!(t.frame(), "event: text\ndata: \"hi\"\n\n");
        let tool = adapter_line_to_event(r#"{"type":"tool","phase":"start","name":"bash","summary":"ls"}"#).unwrap();
        assert_eq!(tool.frame(), "event: tool\ndata: {\"name\":\"bash\",\"phase\":\"start\",\"summary\":\"ls\"}\n\n");
        let described = adapter_line_to_event(r#"{"type":"tool","phase":"start","name":"bash","summary":"ls","description":"List the files","arguments":{"command":"ls -la\n  | head"}}"#).unwrap();
        assert_eq!(described.frame(), "event: tool\ndata: {\"name\":\"bash\",\"phase\":\"start\",\"summary\":\"ls\",\"description\":\"List the files\",\"arguments\":{\"command\":\"ls -la\\n  | head\"}}\n\n", "a call's description and whole arguments travel the stream");
        let done = adapter_line_to_event(r#"{"type":"result","status":"done","text":"ok","turns":2}"#).unwrap();
        assert_eq!(done.frame(), "event: done\ndata: {\"type\":\"result\",\"status\":\"done\",\"text\":\"ok\",\"turns\":2}\n\n");
        let steered = StreamEvent::Steered("go left".into());
        assert_eq!(steered.frame(), "event: steered\ndata: {\"text\":\"go left\"}\n\n", "the stream says when a steered message reached the loop");
        let queued = StreamEvent::Queued("go left".into());
        assert_eq!(queued.frame(), "event: queued\ndata: {\"text\":\"go left\"}\n\n", "a steer left at the turn's end clears the status line as a queued message");
        assert_eq!(StreamEvent::Thinking("weighing".into()).frame(), "event: thinking\ndata: \"weighing\"\n\n", "thinking reaches the view before any text");
        let context = StreamEvent::Context(ContextUsage { used_tokens: 60_183, window_tokens: 1_000_000, turns: 3, summarised_tokens: 0 });
        assert_eq!(context.frame(), "event: context\ndata: {\"used_tokens\":60183,\"window_tokens\":1000000,\"turns\":3,\"summarised_tokens\":0}\n\n", "the figure the chat keeps while the turn runs");
        assert!(adapter_line_to_event("not json").is_none());
        assert!(adapter_line_to_event(r#"{"type":"turn_start"}"#).is_none(), "lines the UI does not need are dropped");
    }

    #[test]
    fn a_result_line_yields_the_outcome() {
        let o = outcome_from_result(&json!({"status": "done", "text": "the answer", "session": "uuid-1", "turns": 3}));
        assert_eq!((o.status.as_str(), o.text.as_str(), o.agent_session.as_deref(), o.turns), ("done", "the answer", Some("uuid-1"), 3));
    }

    #[test]
    fn the_gateway_sees_a_session_token_as_session_colon_id() {
        assert_eq!(gateway_task_id("251130-aB3d"), "session:251130-aB3d");
    }

    #[test]
    fn history_assembly_keeps_newest_messages_first_and_counts_the_drop() {
        let rows = vec![
            msg(1, "system", "renamed from Orca to Manta"),
            msg(2, "user", &"a".repeat(40)),
            msg(3, "assistant", &"b".repeat(40)),
            msg(4, "user", &"c".repeat(40)),
        ];
        let all = assemble_history(&rows, 1_000);
        assert_eq!(all.messages.len(), 3, "system rows are not chat messages");
        assert_eq!(all.messages.iter().map(|m| m.id).collect::<Vec<_>>(), vec![2, 3, 4], "kept messages stay chronological");
        assert_eq!(all.dropped, 0);
        assert_eq!(all.cap_tokens, 1_000);

        let tight = assemble_history(&rows, 25);
        assert_eq!(tight.messages.iter().map(|m| m.id).collect::<Vec<_>>(), vec![3, 4]);
        assert_eq!(tight.dropped, 1);
        assert_eq!(tight.kept_tokens, 20);
        assert_eq!(tight.cap_tokens, 25);
    }

    #[test]
    fn history_assembly_always_keeps_the_person_s_current_message() {
        let rows = vec![msg(1, "user", &"x".repeat(400)), msg(2, "assistant", &"y".repeat(400)), msg(3, "user", "now")];
        let picked = assemble_history(&rows, 2);
        assert_eq!(picked.messages.iter().map(|m| m.id).collect::<Vec<_>>(), vec![3], "the current instruction is never dropped");
        assert_eq!(picked.dropped, 2);
    }

    #[test]
    fn history_messages_carry_the_context_and_images_as_content_blocks() {
        let data = test_dir("sessions-history-images");
        let store = Store::open(&data).unwrap();
        let id = "251201-img0";
        store.insert_session(&session(id, "demo", "Orca", false)).unwrap();
        let bytes = b"\x89PNG\r\n\x1a\n";
        sandbar_ctl::attachments::save(&data, "chat", "", id, "251201-aaaa", "image/png", bytes).unwrap();
        store.insert_session_attachment(&sandbar_ctl::store::AttachmentRow {
            id: "251201-aaaa".into(), session_id: id.into(), name: "dot.png".into(),
            media_type: "image/png".into(), bytes: bytes.len() as i64, created_at: sandbar_ctl::store::now(),
            from: sandbar_ctl::attachments::PERSON.to_owned(), note: None, source: None,
        }).unwrap();
        let rows = vec![
            SessionMessageRow { meter: None, attachments: Some(vec!["251201-aaaa".into()]), ..msg(1, "user", "what is this?") },
            msg(2, "assistant", "a dot"),
            msg(3, "user", "and now?"),
        ];
        let selection = assemble_history(&rows, 1_000);
        let input = SessionTurnInput {
            session: id.into(), role: "assistant".into(), model: "deepseek-v4-flash".into(),
            user_message_id: 3, text: "and now?".into(), source: None, context: "No uncommitted changes in app.".into(),
            attachments: vec![],
            workspace: PathBuf::from("/tmp/ws"), role_prompt: None, preamble: String::new(),
            permission: "read-only".into(), readonly_git: Vec::new(), vision: true, thinking: "medium".into(), bash_timeout_s: sandbar_agent::types::DEFAULT_SESSION_BASH_TIMEOUT_S, job_wait_s: sandbar_agent::types::DEFAULT_SESSION_JOB_WAIT_S, stall_s: sandbar_agent::types::DEFAULT_SESSION_STALL_S,

            history: sandbar_agent::history::HistoryPolicy::default(),
        };
        let messages = sandbar_agent::turn::history_messages(&store, &data, &input, &selection);
        assert_eq!(messages.len(), 3);
        let rpi_agent::AgentMessage::User(first) = &messages[0] else { panic!("first message is the user's") };
        let UserContent::Blocks(blocks) = &first.content else { panic!("blocks") };
        assert!(matches!(&blocks[0], Content::Text(t) if t.text == "what is this?"));
        assert!(matches!(&blocks[1], Content::Image(i) if i.mime_type == "image/png" && !i.data.is_empty()));
        let rpi_agent::AgentMessage::User(last) = &messages[2] else { panic!("last message is the user's") };
        let UserContent::Blocks(blocks) = &last.content else { panic!("blocks") };
        assert!(matches!(&blocks[0], Content::Text(t) if t.text.starts_with(CONTEXT_INTRO) && t.text.ends_with("and now?")));
    }
