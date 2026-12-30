    #[derive(Clone)]
    struct PerTurnGateway {
        calls: Arc<AtomicUsize>,
        issued: Arc<StdMutex<Vec<(String, String)>>>,
        no_usage_for: Option<usize>,
        stream_usage: bool,
        bodies: Arc<StdMutex<Vec<Value>>>,
    }

    impl PerTurnGateway {
        fn issue(&self) -> (String, String) {
            let mut issued = self.issued.lock().unwrap();
            let n = issued.len() + 1;
            let id = format!("tok-{n}");
            let token = format!("test-token-{n}");
            issued.push((id.clone(), token.clone()));
            (id, token)
        }

        fn token_number(&self, id: &str) -> Option<usize> {
            let issued = self.issued.lock().unwrap();
            issued.iter().position(|(issued_id, _)| issued_id == id).map(|position| position + 1)
        }

        fn measured(&self, id: &str) -> Option<(u64, u64, u64)> {
            let n = self.token_number(id)?;
            if self.no_usage_for == Some(n) {
                return None;
            }
            Some(match n {
                1 => (100, 11, 40),
                2 => (200, 22, 80),
                _ => (300, 33, 120),
            })
        }

        fn accepts(&self, token: &str) -> bool {
            self.issued.lock().unwrap().iter().any(|(_, issued_token)| issued_token == token)
        }
    }

    async fn per_turn_issue(State(st): State<PerTurnGateway>) -> Json<Value> {
        let (id, token) = st.issue();
        Json(json!({
            "id": id, "token": token, "task_id": "session:test",
            "project": "demo", "expires_at": 4_000_000_000u64
        }))
    }

    async fn per_turn_usage(State(st): State<PerTurnGateway>, AxumPath(id): AxumPath<String>) -> Json<Value> {
        match st.measured(&id) {
            Some((prompt, completion, cached)) => Json(json!({
                "prompt_tokens": prompt, "completion_tokens": completion,
                "cache_read_tokens": cached, "requests": 1, "requests_without_usage": 0,
            })),
            None if st.token_number(&id).is_some() => Json(json!({
                "prompt_tokens": null, "completion_tokens": null, "cache_read_tokens": null,
                "requests": 1, "requests_without_usage": 1,
            })),
            None => Json(json!({"requests": 0, "requests_without_usage": 0})),
        }
    }

    async fn per_turn_chat(State(st): State<PerTurnGateway>, headers: axum::http::HeaderMap, Json(body): Json<Value>) -> Response {
        let Some(token) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")) else {
            return (axum::http::StatusCode::UNAUTHORIZED, "bad token").into_response();
        };
        if !st.accepts(token) {
            return (axum::http::StatusCode::UNAUTHORIZED, "bad token").into_response();
        }
        let n = st.calls.fetch_add(1, Ordering::SeqCst);
        st.bodies.lock().unwrap().push(body);
        let text = format!("answer {n}");
        let frame = json!({"id": format!("chat-{n}"), "choices": [{"delta": {"content": text}, "finish_reason": "stop"}]});
        let mut body = format!("data: {frame}\n\n");
        if st.stream_usage {
            let prompt = 70 + n as u64 * 20;
            let completion = 7 + n as u64 * 2;
            let cached = 20 + n as u64 * 10;
            let usage = json!({
                "id": format!("chat-{n}"), "choices": [], "usage": {
                    "prompt_tokens": prompt, "completion_tokens": completion, "total_tokens": prompt + completion,
                    "prompt_tokens_details": {"cached_tokens": cached},
                }
            });
            body.push_str(&format!("data: {usage}\n\n"));
        }
        body.push_str("data: [DONE]\n\n");
        ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
    }

    async fn per_turn_gateway_with(no_usage_for: Option<usize>, stream_usage: bool) -> (String, Arc<AtomicUsize>) {
        let (url, calls, _) = per_turn_gateway_recording(no_usage_for, stream_usage).await;
        (url, calls)
    }

    async fn per_turn_gateway_recording(no_usage_for: Option<usize>, stream_usage: bool) -> (String, Arc<AtomicUsize>, Arc<StdMutex<Vec<Value>>>) {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let bodies = Arc::new(StdMutex::new(Vec::new()));
        let st = PerTurnGateway { calls: calls.clone(), issued: Arc::new(StdMutex::new(Vec::new())), no_usage_for, stream_usage, bodies: bodies.clone() };
        let app = Router::new()
            .route("/admin/tokens", post(per_turn_issue))
            .route("/admin/tokens/{id}/usage", get(per_turn_usage))
            .route("/admin/tokens/{id}", delete(fake_revoke))
            .route("/v1/chat/completions", post(per_turn_chat))
            .with_state(st);
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
        (format!("http://{addr}"), calls, bodies)
    }

    async fn per_turn_gateway() -> (String, Arc<AtomicUsize>) {
        per_turn_gateway_with(None, false).await
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_fake_model_turn_streams_text_runs_one_tool_and_records_gateway_usage() {
        let (ws, store, s, user_id) = fake_turn_setup("sessions-fake-turn").await;
        let (url, calls) = fake_gateway(false).await;
        let gateway = Gateway::with_proxy(&url, &url);
        let turns = RunningTurns::default();
        let _r = turns.claim(&s.id, "demo").await.unwrap();
        let input = SessionTurnInput {
            session: s.id.clone(), role: s.role.clone(), model: s.model.clone(), user_message_id: user_id,
            text: "read hello.txt".into(), source: None, context: "No uncommitted changes in app.".into(),
            attachments: vec![],
            workspace: ws.clone(), role_prompt: Some("You are a test role.".into()),
            preamble: session_preamble(&ws.to_string_lossy()), permission: "read-only".into(), readonly_git: Vec::new(), vision: false, thinking: "medium".into(), bash_timeout_s: sandbar_agent::types::DEFAULT_SESSION_BASH_TIMEOUT_S, job_wait_s: sandbar_agent::types::DEFAULT_SESSION_JOB_WAIT_S, stall_s: sandbar_agent::types::DEFAULT_SESSION_STALL_S,

            history: sandbar_agent::history::HistoryPolicy::default(),
        };
        let (tx, mut rx) = mpsc::unbounded_channel();
        let turn_running = turns.clone();
        let turn_session = s.clone();
        let handle = tokio::spawn({
            let store = store.reopen().unwrap();
            let gateway = gateway.clone();
            let input = input.clone();
            async move { run_turn(&store, &gateway, &turn_running, &info(&turn_session), &ws, &input, Vec::new(), move |ev| { let _ = tx.send(ev); }).await }
        });
        let outcome = within_budget("the fake turn ends", handle).await.unwrap();
        assert_eq!(outcome.status, "done", "{:?}", outcome.error);
        assert_eq!(outcome.text, "The file says hi.");
        assert!(outcome.turns >= 2, "a tool round is at least two turns: {}", outcome.turns);
        assert!(calls.load(Ordering::SeqCst) >= 2, "the model is called again after the tool result");

        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() { events.push(ev); }
        assert!(events.iter().any(|e| matches!(e, StreamEvent::Text(t) if t.contains("Reading"))), "text deltas stream");
        assert!(events.iter().any(|e| matches!(e, StreamEvent::Tool { phase, name, .. } if phase == "start" && name == "read")), "the tool start streams");
        assert!(events.iter().any(|e| matches!(e, StreamEvent::Tool { phase, name, summary, .. } if phase == "end" && name == "read" && summary == "hi")), "the tool end streams the result's text");

        let done = finish_turn(&store, &s.id, &outcome, Some("No uncommitted changes in app."), &s.model).unwrap();
        assert_eq!(done["status"], "done");
        assert_eq!((done["usage"]["input"].as_u64(), done["usage"]["output"].as_u64(), done["usage"]["cached"].as_u64()), (Some(11), Some(7), Some(3)));
        assert!(store.session_messages(&s.id).unwrap().is_empty(), "a new turn writes no session_message rows");
        let fresh = store.session(&s.id).unwrap().unwrap();
        let rows = session_messages_read(&store, &fresh).await.unwrap();
        assert_eq!(rows.len(), 2, "the transcript has the person's message and the assistant turn: {rows:?}");
        let meters = meter_entries(&PathBuf::from(s.path.clone().unwrap())).await;
        assert_eq!(meters.len(), 1, "one meter entry follows the turn: {meters:?}");
        let meter = rows[1].meter.as_ref().expect("the assistant row carries the turn's meter");
        assert_eq!(meter["turn"], 1);
        assert_eq!((meter["input_tokens"].as_u64(), meter["cached_tokens"].as_u64(), meter["output_tokens"].as_u64()), (Some(11), Some(3), Some(7)), "the gateway's measurement of the turn: {meter}");
        assert_eq!((meter["session_input_tokens"].as_u64(), meter["window_tokens"].as_u64()), (Some(11), Some(sandbar_agent::history::WINDOW_TOKENS as u64)));
        assert!(meter["line"].as_str().unwrap().starts_with("turn 1 · this turn 11 in (3 cached) · 7 out · context "), "{}", meter["line"]);
        assert_eq!((rows[0].meter.is_none(), outcome.meter.is_some()), (true, true), "the person's row carries none, the outcome hands the done frame the entry: {rows:?}");
        assert_eq!((rows[0].role.as_str(), rows[0].text.as_str()), ("user", "read hello.txt"));
        assert_eq!(rows[1].role, "assistant");
        assert!(rows[1].text.contains("The file says hi."));
        assert_eq!(rows[1].model.as_deref(), Some(s.model.as_str()));
        let calls = rows[1].tool_calls.as_ref().and_then(Value::as_array).unwrap();
        assert_eq!(calls[0]["name"], "read");
        assert_eq!(calls[0]["result"], "hi\n");
        turns.release(&s.id).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stop_aborts_a_running_turn_and_the_row_is_stored_stopped() {
        let (ws, store, s, user_id) = fake_turn_setup("sessions-stop-turn").await;
        let (url, calls) = fake_gateway(true).await;
        let gateway = Gateway::with_proxy(&url, &url);
        let turns = RunningTurns::default();
        let _r = turns.claim(&s.id, "demo").await.unwrap();
        let input = SessionTurnInput {
            session: s.id.clone(), role: s.role.clone(), model: s.model.clone(), user_message_id: user_id,
            text: "wait forever".into(), source: None, context: "clean".into(), attachments: vec![], workspace: ws.clone(),
            role_prompt: None, preamble: session_preamble(&ws.to_string_lossy()),
            permission: "read-only".into(), readonly_git: Vec::new(), vision: false, thinking: "medium".into(), bash_timeout_s: sandbar_agent::types::DEFAULT_SESSION_BASH_TIMEOUT_S, job_wait_s: sandbar_agent::types::DEFAULT_SESSION_JOB_WAIT_S, stall_s: sandbar_agent::types::DEFAULT_SESSION_STALL_S,

            history: sandbar_agent::history::HistoryPolicy::default(),
        };
        let turn_running = turns.clone();
        let turn_session = s.clone();
        let handle = tokio::spawn({
            let store = store.reopen().unwrap();
            let gateway = gateway.clone();
            let input = input.clone();
            async move { run_turn(&store, &gateway, &turn_running, &info(&turn_session), &ws, &input, Vec::new(), |_| {}).await }
        });
        wait_until("the fake model request started", || calls.load(Ordering::SeqCst) > 0).await;
        assert!(stop_turn(&turns, &s.id).await);
        let outcome = within_budget("stop ends the turn", handle).await.unwrap();
        assert_eq!(outcome.status, "stopped", "{:?}", outcome.error);
        let done = finish_turn(&store, &s.id, &outcome, Some("clean"), &s.model).unwrap();
        assert_eq!(done["status"], "stopped");
        assert!(store.session_messages(&s.id).unwrap().is_empty(), "a stopped turn writes no session_message row");
        turns.release(&s.id).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn two_turns_in_a_row_resume_the_transcript_and_release_each_writer() {
        let (ws, store, s, _) = fake_turn_setup("sessions-two-turns").await;
        let (url, calls, bodies) = fake_gateway_recording(0).await;
        let gateway = Gateway::with_proxy(&url, &url);
        let turns = RunningTurns::default();
        let path = PathBuf::from(s.path.clone().unwrap());

        let _r = turns.claim(&s.id, "demo").await.unwrap();
        let first = fake_input(&s, &ws, "read hello.txt", "first context");
        let outcome = run_turn(&store, &gateway, &turns, &info(&s), &ws, &first, Vec::new(), |_| {}).await;
        assert_eq!(outcome.status, "done", "{:?}", outcome.error);
        assert!(!transcript_lock_path(&path).exists(), "the first turn releases its transcript lock");
        let lines_before = fs::read_to_string(&path).unwrap().lines().count();
        turns.release(&s.id).await;

        let _r = turns.claim(&s.id, "demo").await.unwrap();
        let second = fake_input(&s, &ws, "what did I ask you to read first?", "second context");
        let outcome = run_turn(&store, &gateway, &turns, &info(&s), &ws, &second, Vec::new(), |_| {}).await;
        assert_eq!(outcome.status, "done", "the second turn must open the first turn's file: {:?}", outcome.error);
        assert!(!transcript_lock_path(&path).exists(), "the second turn releases its transcript lock too");
        let lines_after = fs::read_to_string(&path).unwrap().lines().count();
        assert!(lines_after > lines_before, "the second turn appends to the transcript: {lines_before} -> {lines_after}");
        assert_eq!(calls.load(Ordering::SeqCst), 3, "two turns: a tool round plus the second answer");

        let rows = session_messages_read(&store, &store.session(&s.id).unwrap().unwrap()).await.unwrap();
        assert!(rows.iter().any(|r| r.role == "user" && r.text == "what did I ask you to read first?"), "the second question is in the transcript");
        assert!(rows.iter().any(|r| r.role == "assistant" && r.text.contains("The file says hi.")), "the first answer stays in the transcript");

        let second_request = bodies.lock().unwrap().last().cloned().unwrap().to_string();
        assert!(second_request.contains("read hello.txt"), "the first question is replayed: {second_request}");
        assert!(second_request.contains("The file says hi."), "the first answer is replayed: {second_request}");
        assert!(second_request.contains("second context"), "the current context is replayed: {second_request}");
        assert!(!second_request.contains("first context"), "an older context entry is not replayed: {second_request}");
        turns.release(&s.id).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn every_turn_of_a_resumed_session_records_its_gateway_usage() {
        let (ws, store, s, _) = fake_turn_setup("sessions-resumed-usage").await;
        let (url, calls) = per_turn_gateway().await;
        let gateway = Gateway::with_proxy(&url, &url);
        let turns = RunningTurns::default();
        let path = PathBuf::from(s.path.clone().unwrap());
        let expected = [(100u64, 11u64, 40u64), (200, 22, 80)];

        for (i, (input, output, cached)) in expected.iter().copied().enumerate() {
            let _r = turns.claim(&s.id, "demo").await.unwrap();
            let text = format!("question {i}");
            let turn_input = fake_input(&s, &ws, &text, &format!("context {i}"));
            let outcome = run_turn(&store, &gateway, &turns, &info(&s), &ws, &turn_input, Vec::new(), |_| {}).await;
            assert_eq!(outcome.status, "done", "turn {}: {:?}", i + 1, outcome.error);
            assert_eq!(outcome.token_id.as_deref(), Some(format!("tok-{}", i + 1).as_str()), "each turn carries its own gateway token");

            let done = finish_turn(&store, &s.id, &outcome, None, &s.model).unwrap();
            assert_eq!(
                (done["usage"]["input"].as_u64(), done["usage"]["output"].as_u64(), done["usage"]["cached"].as_u64()),
                (Some(input), Some(output), Some(cached)),
                "the SSE result for turn {} is the gateway's measurement: {done}",
                i + 1
            );

            let rows = session_messages_read(&store, &store.session(&s.id).unwrap().unwrap()).await.unwrap();
            let assistant = rows.iter().rev().find(|r| r.role == "assistant").expect("the turn's assistant row");
            let usage = assistant.usage.as_ref().expect("the assistant row carries usage");
            assert_eq!(
                (usage["input"].as_u64(), usage["output"].as_u64(), usage["cached"].as_u64()),
                (Some(input), Some(output), Some(cached)),
                "the message row for turn {} is the gateway's measurement: {usage}",
                i + 1
            );
            assert_eq!(usage["turns"].as_i64(), Some(1), "the row still counts the turn's model rounds");
            turns.release(&s.id).await;
        }

        assert_eq!(calls.load(Ordering::SeqCst), 2, "one model request per turn");
        assert_eq!(
            transcript_token_ids(&path).await,
            vec!["tok-1".to_owned(), "tok-2".to_owned()],
            "each turn's usage entry keeps its gateway token for revocation and accounting"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn every_turn_leaves_one_meter_entry_and_the_next_carries_the_running_total_of_both() {
        let (ws, store, s, _) = fake_turn_setup("sessions-meter").await;
        let (url, _calls, bodies) = per_turn_gateway_recording(None, false).await;
        let gateway = Gateway::with_proxy(&url, &url);
        let turns = RunningTurns::default();
        let path = PathBuf::from(s.path.clone().unwrap());
        let turns_tokens = [(100u64, 40u64, 11u64), (200, 80, 22)];
        let session_tokens = [(100u64, 40u64, 11u64), (300, 120, 33)];

        for (i, ((input, cached, output), (session_in, session_cached, session_out))) in turns_tokens.into_iter().zip(session_tokens).enumerate() {
            let _r = turns.claim(&s.id, "demo").await.unwrap();
            let turn_input = fake_input(&s, &ws, &format!("question {i}"), &format!("context of turn {i}"));
            let outcome = run_turn(&store, &gateway, &turns, &info(&s), &ws, &turn_input, Vec::new(), |_| {}).await;
            assert_eq!(outcome.status, "done", "turn {}: {:?}", i + 1, outcome.error);
            turns.release(&s.id).await;

            let meters = meter_entries(&path).await;
            assert_eq!(meters.len(), i + 1, "one entry follows each turn");
            let meter = &meters[i];
            let count = |key: &str| meter[key].as_u64();
            assert_eq!(count("turn"), Some(i as u64 + 1), "the entry names its turn: {meter}");
            assert_eq!((count("input_tokens"), count("cached_tokens"), count("output_tokens")), (Some(input), Some(cached), Some(output)), "this turn's tokens are the gateway's measurement: {meter}");
            assert_eq!((count("session_input_tokens"), count("session_cached_tokens"), count("session_output_tokens")), (Some(session_in), Some(session_cached), Some(session_out)), "the running total covers every turn so far: {meter}");
            assert_eq!((count("measured_turns"), count("window_tokens")), (Some(i as u64 + 1), Some(sandbar_agent::history::WINDOW_TOKENS as u64)), "{meter}");
            assert!(meter["elapsed_s"].as_i64().is_some_and(|s| s >= 0), "the seconds the turn took: {meter}");
            assert!(meter.get("line").is_none(), "the entry holds the numbers; its line is made from them: {meter}");
            let handed = outcome.meter.as_ref().expect("the outcome hands the done frame the entry it wrote").row();
            let line = handed["line"].as_str().unwrap();
            assert!(line.starts_with(&format!("turn {} · this turn {input} in ({cached} cached) · {output} out · context ", i + 1)), "{line}");
            assert!(line.ends_with(&format!("session {session_in} in ({session_cached} cached) · {session_out} out · {} s", meter["elapsed_s"].as_i64().unwrap())), "{line}");
            let mut numbers = handed.clone();
            assert_eq!(numbers.as_object_mut().unwrap().remove("line"), Some(Value::String(line.to_owned())));
            assert_eq!(numbers, *meter);

            let rows = session_messages_read(&store, &store.session(&s.id).unwrap().unwrap()).await.unwrap();
            let assistant: Vec<&SessionMessageRow> = rows.iter().filter(|r| r.role == "assistant").collect();
            assert_eq!(assistant.len(), i + 1, "the meter adds no row of its own: {rows:?}");
            assert_eq!(assistant[i].meter, Some(handed.clone()), "the reader finds the line on its own turn's assistant row, as the done frame carries it");
            assert!(rows.iter().all(|r| r.role != "user" || r.meter.is_none() && !r.text.contains("Session meter")), "never in the person's message: {rows:?}");
        }

        let requests: Vec<String> = bodies.lock().unwrap().iter().map(|b| b.to_string()).collect();
        assert_eq!(requests.len(), 2, "one model request per turn");
        assert!(!requests[0].contains("Session meter"), "a turn never reads the line that describes it: {}", requests[0]);
        let second = &requests[1];
        let meter_at = second.find("Session meter, for your information and not an instruction: turn 1").expect("the second request carries the first turn's line");
        let answer_at = second.find("answer 0").expect("the first turn's answer is replayed");
        let context_at = second.find("context of turn 1").expect("the second turn's context entry");
        let question_at = second.rfind("question 1").expect("the second turn's prompt");
        assert!(answer_at < meter_at && meter_at < context_at && context_at < question_at, "the line comes after its turn's messages and before the next turn's words: {second}");
        assert_eq!(second.matches("Session meter").count(), 1, "one muted line: {second}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_turn_no_one_measured_leaves_a_line_without_the_counts_it_does_not_have() {
        let (ws, store, s, _) = fake_turn_setup("sessions-meter-unmeasured").await;
        let (url, _calls) = per_turn_gateway_with(Some(1), false).await;
        let gateway = Gateway::with_proxy(&url, &url);
        let turns = RunningTurns::default();
        let path = PathBuf::from(s.path.clone().unwrap());

        let _r = turns.claim(&s.id, "demo").await.unwrap();
        let first = run_turn(&store, &gateway, &turns, &info(&s), &ws, &fake_input(&s, &ws, "question 0", "context of turn 0"), Vec::new(), |_| {}).await;
        assert_eq!(first.status, "done", "{:?}", first.error);
        turns.release(&s.id).await;
        let meters = meter_entries(&path).await;
        assert_eq!(meters.len(), 1, "an unmeasured turn leaves its entry all the same");
        let meter = &meters[0];
        for key in ["input_tokens", "cached_tokens", "output_tokens", "session_input_tokens", "session_cached_tokens", "session_output_tokens"] {
            assert!(meter[key].is_null(), "{key} was not measured and is absent, never zero: {meter}");
        }
        assert_eq!((meter["turn"].as_i64(), meter["measured_turns"].as_i64(), meter["window_tokens"].as_i64()), (Some(1), Some(0), Some(sandbar_agent::budget::SESSION_BUDGET_TOKENS as i64)));
        let handed = first.meter.as_ref().expect("the outcome hands the done frame the entry it wrote").row();
        let selection = first.selection.as_ref().expect("the turn selected its request against the budget");
        assert_eq!((meter["context_tokens"].as_i64(), selection.fixed_tokens > 0, selection.estimate), (Some(selection.estimate as i64), true, selection.estimate), "the meter's context is the corrected estimate of the whole request, the fixed part included");
        assert_eq!(handed["line"], format!("turn 1 · this turn's tokens were not measured (gateway usage missing) · context {} of a 150k budget · the session's tokens were not measured · {} s", sandbar_agent::history::tokens_short(selection.estimate), meter["elapsed_s"].as_i64().unwrap()), "the budget is stated, and so is the whole request the next turn is given, and the meter names why nothing was measured");
        let rows = session_messages_read(&store, &store.session(&s.id).unwrap().unwrap()).await.unwrap();
        let assistant = rows.iter().find(|r| r.role == "assistant").expect("the turn's assistant row");
        assert_eq!(assistant.meter, Some(handed), "the reader shows the line on the turn's row");

        let _r = turns.claim(&s.id, "demo").await.unwrap();
        let second = run_turn(&store, &gateway, &turns, &info(&s), &ws, &fake_input(&s, &ws, "question 1", "context of turn 1"), Vec::new(), |_| {}).await;
        assert_eq!(second.status, "done", "{:?}", second.error);
        turns.release(&s.id).await;
        let meters = meter_entries(&path).await;
        let meter = &meters[1];
        let count = |key: &str| meter[key].as_u64();
        assert_eq!(count("turn"), Some(2));
        assert_eq!((count("input_tokens"), count("cached_tokens"), count("output_tokens")), (Some(200), Some(80), Some(22)), "the second turn is the gateway's: {meter}");
        assert_eq!((count("session_input_tokens"), count("session_cached_tokens"), count("session_output_tokens"), count("measured_turns")), (Some(200), Some(80), Some(22), Some(1)), "the total is what was measured, and the line says over how many turns: {meter}");
        let handed = second.meter.as_ref().expect("the second turn's meter").row();
        assert!(handed["line"].as_str().unwrap().contains("session 200 in (80 cached) · 22 out (1 of 2 turns measured)"), "{}", handed["line"]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_turn_the_gateway_could_not_measure_leaves_its_usage_absent_and_never_shows_the_harness_figures() {
        let (ws, store, s, _) = fake_turn_setup("sessions-resumed-null-usage").await;
        let (url, _calls) = per_turn_gateway_with(Some(2), true).await;
        let gateway = Gateway::with_proxy(&url, &url);
        let turns = RunningTurns::default();
        let path = PathBuf::from(s.path.clone().unwrap());

        for i in 0..2 {
            let _r = turns.claim(&s.id, "demo").await.unwrap();
            let turn_input = fake_input(&s, &ws, &format!("question {i}"), &format!("context {i}"));
            let outcome = run_turn(&store, &gateway, &turns, &info(&s), &ws, &turn_input, Vec::new(), |_| {}).await;
            assert_eq!(outcome.status, "done", "turn {}: {:?}", i + 1, outcome.error);
            turns.release(&s.id).await;
        }

        let rows = session_messages_read(&store, &store.session(&s.id).unwrap().unwrap()).await.unwrap();
        let assistant: Vec<&SessionMessageRow> = rows.iter().filter(|r| r.role == "assistant").collect();
        assert_eq!(assistant.len(), 2, "{rows:?}");
        let measured = assistant[0].usage.as_ref().expect("the first turn was measured");
        assert_eq!((measured["input"].as_u64(), measured["output"].as_u64(), measured["cached"].as_u64()), (Some(100), Some(11), Some(40)), "the first turn is the gateway's: {measured}");
        assert!(assistant[1].usage.is_none(), "the second turn's usage is absent: the gateway measured nothing and the harness's own 90/9/30 is not shown: {:?}", assistant[1].usage);
        let meter = assistant[1].meter.as_ref().expect("the second turn's meter");
        assert!(meter["line"].as_str().unwrap().contains("this turn's tokens were not measured (gateway usage missing)"), "the meter says why: {}", meter["line"]);
        assert_eq!(meter["unmeasured_reason"], "gateway usage missing");

        let meters = meter_entries(&path).await;
        assert_eq!((meters[1]["session_input_tokens"].as_u64(), meters[1]["session_cached_tokens"].as_u64(), meters[1]["session_output_tokens"].as_u64(), meters[1]["measured_turns"].as_i64()), (Some(100), Some(40), Some(11), Some(1)), "only the measured turn is summed: {}", meters[1]);
        for key in ["input_tokens", "cached_tokens", "output_tokens"] {
            assert!(meters[1][key].is_null(), "{key} was not measured and is absent, never zero: {}", meters[1]);
        }
        let usage = sandbar_agent::usage::turn_records(&path).await;
        assert_eq!(usage.len(), 2, "one usage entry per turn: {usage:?}");
        assert_eq!(usage[0]["usage"]["prompt_tokens"], 100, "the first turn's entry holds the gateway's figures");
        assert_eq!((usage[1]["usage"].clone(), usage[1]["usage_missing"].clone()), (Value::Null, json!("gateway usage missing")), "the second turn's entry holds no usage and keeps the reason: {}", usage[1]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_turn_after_a_stop_succeeds_and_releases_its_writer() {
        let (ws, store, s, _) = fake_turn_setup("sessions-stop-then-turn").await;
        let (url, calls, _) = fake_gateway_recording(1).await;
        let gateway = Gateway::with_proxy(&url, &url);
        let turns = RunningTurns::default();
        let path = PathBuf::from(s.path.clone().unwrap());
        let _r = turns.claim(&s.id, "demo").await.unwrap();

        let first = fake_input(&s, &ws, "wait forever", "first context");
        let turn_running = turns.clone();
        let turn_session = s.clone();
        let turn_ws = ws.clone();
        let handle = tokio::spawn({
            let store = store.reopen().unwrap();
            let gateway = gateway.clone();
            async move { run_turn(&store, &gateway, &turn_running, &info(&turn_session), &turn_ws, &first, Vec::new(), |_| {}).await }
        });
        wait_until("the first model request started", || calls.load(Ordering::SeqCst) > 0).await;
        assert!(stop_turn(&turns, &s.id).await);
        let stopped = within_budget("stop ends the first turn", handle).await.unwrap();
        assert_eq!(stopped.status, "stopped", "{:?}", stopped.error);
        assert!(!transcript_lock_path(&path).exists(), "a stopped turn releases its transcript lock");
        turns.release(&s.id).await;

        let _r = turns.claim(&s.id, "demo").await.unwrap();
        let second = fake_input(&s, &ws, "continue after the stop", "second context");
        let outcome = within_budget("a turn after a stop ends", run_turn(&store, &gateway, &turns, &info(&s), &ws, &second, Vec::new(), |_| {})).await;
        assert_eq!(outcome.status, "done", "the turn after a stop must open the same file: {:?}", outcome.error);
        assert!(!transcript_lock_path(&path).exists(), "the turn after a stop releases its transcript lock");
        turns.release(&s.id).await;
    }
