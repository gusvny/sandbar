    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_transient_failed_attempt_is_retried_before_the_turn_ends() {
        let (ws, store, s, _) = fake_turn_setup("sessions-retry-turn").await;
        let first = sse_text("working", "null") + &format!("data: {}\n\n", json!({"error": {"message": "provider returned error 503"}}));
        let (url, calls) = scripted_gateway(vec![first, sse_text("The second attempt answered.", "stop") + "data: [DONE]\n\n"]).await;
        let gateway = Gateway::with_proxy(&url, &url);
        let turns = RunningTurns::default();
        let _r = turns.claim(&s.id, "demo").await.unwrap();
        let input = fake_input(&s, &ws, "answer after a retry", "clean");
        let outcome = within_budget("the turn ends after the retry", run_turn(&store, &gateway, &turns, &info(&s), &ws, &input, Vec::new(), |_| {})).await;
        assert_eq!(outcome.status, "done", "{:?}", outcome.error);
        assert_eq!(outcome.text, "The second attempt answered.", "the retry's answer is the turn's");
        assert_eq!(calls.load(Ordering::SeqCst), 2, "the harness retried inside the same turn");
        turns.release(&s.id).await;
        let _ = std::fs::remove_dir_all(ws);
    }

    async fn steer_mid_turn(tag: &str, permission: &str, first: String, wait_for_tool: Option<&str>) {
        let (ws, store, s, user_id) = fake_turn_setup(tag).await;
        let (url, calls, bodies) = scripted_gateway_recording_with_slow(vec![first, sse_text("done after steering.", "stop") + "data: [DONE]\n\n"], 1, 1).await;
        let gateway = Gateway::with_proxy(&url, &url);
        let turns = RunningTurns::default();
        let running = turns.claim(&s.id, "demo").await.unwrap();
        let input = SessionTurnInput {
            session: s.id.clone(), role: s.role.clone(), model: s.model.clone(), user_message_id: user_id,
            text: "run the slow step".into(), source: None, context: "No uncommitted changes in app.".into(),
            attachments: vec![], workspace: ws.clone(), role_prompt: None,
            preamble: session_preamble(&ws.to_string_lossy()), permission: permission.into(), readonly_git: Vec::new(), vision: false, thinking: "medium".into(), bash_timeout_s: sandbar_agent::types::DEFAULT_SESSION_BASH_TIMEOUT_S, job_wait_s: sandbar_agent::types::DEFAULT_SESSION_JOB_WAIT_S, stall_s: sandbar_agent::types::DEFAULT_SESSION_STALL_S,

            history: sandbar_agent::history::HistoryPolicy::default(),
        };
        let (tx, mut rx) = mpsc::unbounded_channel();
        let turn_running = turns.clone();
        let turn_session = s.clone();
        let turn_ws = ws.clone();
        let handle = tokio::spawn({
            let store = store.reopen().unwrap();
            let gateway = gateway.clone();
            let input = input.clone();
            async move { run_turn(&store, &gateway, &turn_running, &info(&turn_session), &turn_ws, &input, Vec::new(), move |ev| { let _ = tx.send(ev); }).await }
        });
        let mut events = Vec::new();
        wait_until("the first model call started", || {
            while let Ok(ev) = rx.try_recv() {
                events.push(ev);
            }
            calls.load(Ordering::SeqCst) >= 1
        })
        .await;
        if let Some(name) = wait_for_tool {
            wait_until("the step's tool started", || {
                while let Ok(ev) = rx.try_recv() {
                    events.push(ev);
                }
                events.iter().any(|e| matches!(e, StreamEvent::Tool { phase, name: n, .. } if phase == "start" && n == name))
            })
            .await;
        }
        let entry = running.steer("change of plan: report instead".into(), Vec::new()).await.expect("the steer is queued into the running loop");
        assert!(entry.is_some(), "the running turn took the message as steering");

        let outcome = within_budget("the steered turn ends", handle).await.unwrap();
        assert_eq!(outcome.status, "done", "{:?}", outcome.error);
        assert_eq!(outcome.text, "done after steering.", "the turn went on after the steer");
        assert!(outcome.turns >= 2, "the turn called the model again after the tool result: {}", outcome.turns);
        while let Ok(ev) = rx.try_recv() { events.push(ev); }
        assert!(events.iter().any(|e| matches!(e, StreamEvent::Tool { phase, .. } if phase == "start")), "the step's tool ran: {events:?}");
        assert!(events.iter().any(|e| matches!(e, StreamEvent::Tool { phase, .. } if phase == "end")), "the step's tool returned before the steer was delivered: {events:?}");

        let steered_at = events.iter().position(|e| matches!(e, StreamEvent::Steered(t) if t == "change of plan: report instead"));
        assert!(steered_at.is_some(), "the stream carries a steered event: {events:?}");
        let answered_at = events.iter().rposition(|e| matches!(e, StreamEvent::Text(t) if t == "done after steering."));
        assert!(answered_at.is_some_and(|at| steered_at < Some(at)), "the steered event comes before the continuation's answer: {events:?}");

        let requests = bodies.lock().unwrap().clone();
        assert_eq!(requests.len(), 2, "two model calls: the tool round and the continuation");
        assert!(!requests[0].to_string().contains("change of plan"), "the first call could not see the later message");
        assert!(requests[1].to_string().contains("change of plan: report instead"), "the message is delivered before the next model call: {}", requests[1]);

        let rows = session_messages_read(&store, &store.session(&s.id).unwrap().unwrap()).await.unwrap();
        let user: Vec<&SessionMessageRow> = rows.iter().filter(|r| r.role == "user").collect();
        assert_eq!(user.len(), 2, "the first message and the steered one: {rows:?}");
        assert_eq!(user[1].text, "change of plan: report instead");
        assert_eq!(user[1].status.as_deref(), Some("steered"), "the transcript marks how it was sent");
        assert!(!rows.iter().any(|r| r.role == "user" && r.text == "change of plan: report instead" && r.status.is_none()), "the delivered copy does not add a second row");
        let steered_at = rows.iter().position(|r| r.text == "change of plan: report instead").unwrap();
        let answered_at = rows.iter().rposition(|r| r.role == "assistant").unwrap();
        assert!(steered_at < answered_at, "the person's message stands before the reply it steered: {rows:?}");
        assert!(rows[answered_at].text.contains("done after steering."), "the turn's continuation is the reply: {rows:?}");
        turns.release(&s.id).await;
        let _ = std::fs::remove_dir_all(ws);
    }

    struct NoticeTool {
        schema: Tool,
        store: Store,
        data_dir: PathBuf,
        session: SessionInfo,
    }

    #[async_trait]
    impl rpi_agent::AgentTool for NoticeTool {
        fn schema(&self) -> &Tool {
            &self.schema
        }

        fn label(&self) -> &str {
            "notice"
        }

        async fn execute(
            &self,
            _tool_call_id: &str,
            _params: serde_json::Value,
            _signal: CancellationToken,
            _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
        ) -> Result<AgentToolResult, AgentError> {
            append_notice(&self.store, &self.data_dir, &self.session, "a line written from inside the turn")
                .await
                .map_err(|e| AgentError::tool(format!("{e:#}")))?;
            Ok(AgentToolResult::text("the line was written"))
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_tool_call_inside_a_running_turn_appends_its_line_in_order() {
        let (ws, store, s, _) = fake_turn_setup("sessions-in-turn-notice").await;
        let first = format!(
            "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
            json!({"id": "chat-1", "choices": [{"delta": {"content": "Writing the line."}, "finish_reason": null}]}),
            json!({"choices": [{"delta": {"tool_calls": [{
                "index": 0, "id": "call-1",
                "function": {"name": "notice", "arguments": "{}"}
            }]}, "finish_reason": "tool_calls"}]}),
        );
        let (url, _calls) = scripted_gateway(vec![first, sse_text("The line stands.", "stop") + "data: [DONE]\n\n"]).await;
        let gateway = Gateway::with_proxy(&url, &url);
        let turns = running().clone();
        let _r = turns.claim(&s.id, "demo").await.unwrap();
        let input = fake_input(&s, &ws, "write the line", "clean");
        let tool = Arc::new(NoticeTool {
            schema: Tool {
                name: "notice".into(),
                description: "Writes a quiet line into the session's transcript.".into(),
                parameters: Schema::new(json!({"type": "object", "properties": {}})),
                constrained_sampling: None,
            },
            store: store.clone(),
            data_dir: ws.join("data"),
            session: info(&s),
        });
        let outcome = within_budget("the fake turn ends", run_turn(&store, &gateway, &turns, &info(&s), &ws, &input, vec![tool], |_| {})).await;
        assert_eq!(outcome.status, "done", "{:?}", outcome.error);
        let rows = session_messages_read(&store, &store.session(&s.id).unwrap().unwrap()).await.unwrap();
        let line_at = rows.iter().position(|r| r.role == "system" && r.text == "a line written from inside the turn")
            .unwrap_or_else(|| panic!("the turn's writer took the line: {rows:?}"));
        let reply_at = rows.iter().rposition(|r| r.role == "assistant").expect("the turn's reply");
        assert!(line_at < reply_at, "the line stands in order, before the reply the call led to: {rows:?}");
        let call = rows.iter().filter_map(|r| r.tool_calls.as_ref().and_then(Value::as_array)).flatten()
            .find(|c| c["name"] == "notice").expect("the transcript keeps the call");
        assert_eq!(call["result"], "the line was written", "the tool is not told its record failed");
        turns.release(&s.id).await;
        let _ = std::fs::remove_dir_all(ws);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_hung_tool_call_past_the_stall_threshold_stops_the_turn_with_the_named_reason() {
        let (ws, store, s, _) = fake_turn_setup("sessions-stall-tool").await;
        let first = format!(
            "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
            json!({"id": "chat-1", "choices": [{"delta": {"content": "Calling the hung tool."}, "finish_reason": null}]}),
            json!({"choices": [{"delta": {"tool_calls": [{
                "index": 0, "id": "call-1",
                "function": {"name": "hang", "arguments": "{}"}
            }]}, "finish_reason": "tool_calls"}]}),
        );
        let (url, calls) = scripted_gateway(vec![first, sse_text("should not be reached", "stop") + "data: [DONE]\n\n"]).await;
        let gateway = Gateway::with_proxy(&url, &url);
        let turns = RunningTurns::default();
        let _r = turns.claim(&s.id, "demo").await.unwrap();
        let mut input = fake_input(&s, &ws, "call the hung tool", "clean");
        input.stall_s = 1;
        let hung_from = StdMutex::new(None::<std::time::Instant>);
        let outcome = within_budget("the stall detector stops the turn", run_turn(&store, &gateway, &turns, &info(&s), &ws, &input, vec![hang_tool()], |ev| {
            if matches!(&ev, StreamEvent::Tool { phase, name, .. } if phase == "start" && name == "hang") {
                *hung_from.lock().unwrap() = Some(std::time::Instant::now());
            }
        }))
        .await;
        assert_eq!(outcome.status, "stopped", "{:?}", outcome.error);
        assert_eq!(outcome.error.as_deref(), Some("stalled for 1 s: no model call or tool result"));
        let hung = hung_from.into_inner().unwrap().expect("the hung tool started");
        assert!(hung.elapsed() < Duration::from_secs(8), "the turn stopped at its stall deadline: {:?}", hung.elapsed());
        assert_eq!(calls.load(Ordering::SeqCst), 1, "the model was not called again after the stall");
        turns.release(&s.id).await;
        let _ = std::fs::remove_dir_all(ws);
    }
