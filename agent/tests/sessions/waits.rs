    const QUOTA_BODY: &str = r#"{"error":{"code":"1308","message":"Usage limit reached for 5 hour. Your limit will reset at 2026-12-04 06:26:18"}}"#;

    async fn failing_gateway_recording(script: Vec<String>, fails: Vec<(u16, String)>) -> (String, Arc<AtomicUsize>, Arc<StdMutex<Vec<Value>>>) {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let bodies = Arc::new(StdMutex::new(Vec::new()));
        let app = Router::new()
            .route("/admin/tokens", post(fake_issue))
            .route("/admin/tokens/{id}/usage", get(fake_usage))
            .route("/admin/tokens/{id}", delete(fake_revoke))
            .route("/v1/chat/completions", post(fake_chat))
            .with_state(FakeGateway {
                calls: calls.clone(), slow_calls: 0, slow_secs: 0, bodies: bodies.clone(),
                script: Some(Arc::new(script)), fails: Arc::new(fails),
            });
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
        (format!("http://{addr}"), calls, bodies)
    }

    fn waits_of(entries: &[Entry]) -> Vec<(usize, sandbar_agent::waits::Wait)> {
        entries.iter().enumerate().filter_map(|(i, entry)| {
            let Entry::Custom(custom) = entry else { return None };
            (custom.custom_type == WAIT_ENTRY_TYPE).then(|| (i, serde_json::from_value(custom.data.clone().unwrap_or_default()).unwrap()))
        }).collect()
    }

    fn usage_of(entries: &[Entry]) -> Value {
        entries.iter().find_map(|entry| {
            let Entry::Custom(custom) = entry else { return None };
            (custom.custom_type == USAGE_ENTRY_TYPE).then(|| custom.data.clone().unwrap_or_default())
        }).unwrap_or_else(|| panic!("the turn's usage entry is in the transcript"))
    }

    async fn cutting_gateway(answer: String, cut: usize) -> (String, Arc<AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let served = calls.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (answer, calls) = (answer.clone(), served.clone());
                tokio::spawn(async move { serve_raw(stream, &answer, cut, &calls).await; });
            }
        });
        (format!("http://{addr}"), calls)
    }

    async fn serve_raw(mut stream: tokio::net::TcpStream, answer: &str, cut: usize, calls: &AtomicUsize) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut buf: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 16 * 1024];
        let reply = |status: &str, content_type: &str, body: &str| {
            format!("HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n{body}", body.len())
        };
        loop {
            let head_end = loop {
                if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break at + 4;
                }
                match stream.read(&mut chunk).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                }
            };
            let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
            let len: usize = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0))).unwrap_or(0);
            while buf.len() < head_end + len {
                match stream.read(&mut chunk).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                }
            }
            buf.drain(..head_end + len);
            let line = head.lines().next().unwrap_or("").to_owned();
            let text = if line.starts_with("POST /admin/tokens ") {
                reply("200 OK", "application/json", &json!({"id": "tok-1", "token": "test-token", "task_id": "session:test", "project": "demo", "expires_at": 4_000_000_000u64}).to_string())
            } else if line.starts_with("GET /admin/tokens/") {
                reply("200 OK", "application/json", &json!({"prompt_tokens": 11, "completion_tokens": 7, "cache_read_tokens": 3, "requests": 2}).to_string())
            } else if line.starts_with("DELETE /admin/tokens/") {
                reply("200 OK", "text/plain", "revoked")
            } else if line.starts_with("POST /v1/chat/completions ") {
                if calls.fetch_add(1, Ordering::SeqCst) < cut {
                    let frame = sse_text("The file sa", "null");
                    let head = format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{frame}\r\n", frame.len());
                    let _ = stream.write_all(head.as_bytes()).await;
                    return;
                }
                reply("200 OK", "text/event-stream", answer)
            } else {
                reply("404 Not Found", "text/plain", "no such route")
            };
            if stream.write_all(text.as_bytes()).await.is_err() {
                return;
            }
        }
    }

    async fn waiting_turn(tag: &str, answer: String, fails: Vec<(u16, String)>) -> (TurnOutcome, Vec<Entry>, PathBuf, RunningTurns, usize) {
        waiting_turn_with(tag, answer, |answer| async move {
            let (url, calls, _) = failing_gateway_recording(vec![answer], fails).await;
            (url, calls)
        }).await
    }

    async fn waiting_turn_with<F, Fut>(tag: &str, answer: String, gateway: F) -> (TurnOutcome, Vec<Entry>, PathBuf, RunningTurns, usize)
    where
        F: FnOnce(String) -> Fut,
        Fut: std::future::Future<Output = (String, Arc<AtomicUsize>)>,
    {
        let (ws, store, s, user_id) = fake_turn_setup(tag).await;
        let (url, calls) = gateway(answer).await;
        let gateway = Gateway::with_proxy(&url, &url);
        let turns = RunningTurns::default();
        let _r = turns.claim(&s.id, "demo").await.unwrap();
        let input = SessionTurnInput {
            session: s.id.clone(), role: s.role.clone(), model: s.model.clone(), user_message_id: user_id,
            text: "read hello.txt".into(), source: None, context: "No uncommitted changes in app.".into(),
            attachments: vec![],
            workspace: ws.clone(), role_prompt: Some("You are a test role.".into()),
            preamble: session_preamble(&ws.to_string_lossy()), permission: "read-only".into(), readonly_git: Vec::new(), vision: false, thinking: "medium".into(),
            bash_timeout_s: sandbar_agent::types::DEFAULT_SESSION_BASH_TIMEOUT_S, job_wait_s: sandbar_agent::types::DEFAULT_SESSION_JOB_WAIT_S, stall_s: sandbar_agent::types::DEFAULT_SESSION_STALL_S,
            history: sandbar_agent::history::HistoryPolicy::default(),
        };
        let outcome = within_budget("the turn ends", run_turn(&store, &gateway, &turns, &info(&s), &ws, &input, Vec::new(), |_| {})).await;
        let path = chat_transcript_path(&ws.join("data"), "demo", &s.id);
        let entries = sandbar_agent::history::transcript_entries(&path).await.unwrap();
        (outcome, entries, ws, turns, calls.load(Ordering::SeqCst))
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_provider_that_answers_429_twice_leaves_two_throttle_waits_then_the_calls_own_entry() {
        let answer = sse_text("The file says hi.", "stop") + "data: [DONE]\n\n";
        let (outcome, entries, ws, turns, calls) = waiting_turn("sessions-waits-throttle", answer, vec![(429, QUOTA_BODY.into()), (429, QUOTA_BODY.into())]).await;
        assert_eq!(outcome.status, "done", "{:?}", outcome.error);
        assert_eq!(calls, 3, "two refusals, then the answer");
        assert_eq!(outcome.text, "The file says hi.");
        let waits = waits_of(&entries);
        assert_eq!(waits.len(), 2, "one entry per wait, and no more: {waits:?}");
        let (first_at, first) = waits[0].clone();
        let (second_at, second) = waits[1].clone();
        assert_eq!((first.kind, first.attempt, first.answered_to.as_str()), (WaitKind::ThrottleWait, 1, "http 429"));
        assert_eq!((second.kind, second.attempt, second.answered_to.as_str()), (WaitKind::ThrottleWait, 2, "http 429"));
        assert!(first.waited_s >= 2.0 && first.waited_s < 4.0, "the first wait, 2 s of backoff and a moment: {first:?}");
        assert!(second.waited_s >= 4.0 && second.waited_s < 7.0, "the second wait, 4 s of backoff and a moment: {second:?}");
        assert!(first_at < second_at, "oldest first");
        let after = &entries[second_at + 1..];
        let own_at = after.iter().position(|entry| !matches!(entry, Entry::Custom(custom) if custom.custom_type == sandbar_agent::request::REQUEST_ENTRY_TYPE)).expect("the call's own entry follows the waits");
        let own = &after[own_at];
        let Entry::Message(message) = own else { panic!("the call's own entry follows the waits: {own:?}") };
        assert!(matches!(message.message, rpi_agent::AgentMessage::Assistant(_)), "{:?}", message.message);
        assert!(!entries[second_at + 1..].iter().any(|e| matches!(e, Entry::Custom(c) if c.custom_type == WAIT_ENTRY_TYPE)), "no wait after the answer");
        let total: f64 = first.waited_s + second.waited_s;
        assert_eq!(outcome.waits.throttle_waits, 2);
        assert_eq!((outcome.waits.retries, outcome.waits.transport_fallbacks), (0, 0));
        assert!((outcome.waits.total_s - total).abs() < 0.002, "{} vs {total}", outcome.waits.total_s);
        let usage = usage_of(&entries);
        assert_eq!(usage["token_id"], "tok-1");
        assert_eq!(usage["usage"]["prompt_tokens"], 11, "the gateway's numbers are where they were");
        assert!((usage["wait_s"].as_f64().unwrap() - total).abs() < 0.002, "{}", usage);
        assert_eq!(usage["waits"], json!({"throttle_wait": 2}));
        let store = Store::open(&ws.join("data")).unwrap();
        let rows = session_messages_read(&store, &store.session("251202-fak3").unwrap().unwrap()).await.unwrap();
        assert_eq!(rows.iter().map(|r| r.role.as_str()).collect::<Vec<_>>(), vec!["user", "assistant"], "{rows:?}");
        turns.release("251202-fak3").await;
        let _ = std::fs::remove_dir_all(ws);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_connection_that_drops_once_writes_one_retry_entry() {
        let answer = sse_text("The file says hi.", "stop") + "data: [DONE]\n\n";
        let (outcome, entries, ws, turns, calls) = waiting_turn_with("sessions-waits-retry", answer, |answer| cutting_gateway(answer, 1)).await;
        assert_eq!(outcome.status, "done", "{:?}", outcome.error);
        assert_eq!(calls, 2, "the dropped call, then the one that answered");
        let waits = waits_of(&entries);
        assert_eq!(waits.len(), 1, "one entry for the one retry: {waits:?}");
        let (_, only) = waits[0].clone();
        assert_eq!((only.kind, only.attempt), (WaitKind::Retry, 1));
        assert_eq!(only.answered_to, "interrupted sse body", "the error class the wait answered to");
        assert!(only.waited_s >= 2.0 && only.waited_s < 4.0, "the harness's first backoff, 2 s and a moment: {only:?}");
        assert_eq!(outcome.waits.retries, 1);
        assert!((outcome.waits.total_s - only.waited_s).abs() < 0.002);
        assert_eq!(usage_of(&entries)["waits"], json!({"retry": 1}));
        turns.release("251202-fak3").await;
        let _ = std::fs::remove_dir_all(ws);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_clean_turn_writes_no_wait_entry_and_names_no_wait() {
        let (outcome, entries, ws, turns, calls) = waiting_turn("sessions-waits-clean", sse_text("The file says hi.", "stop") + "data: [DONE]\n\n", Vec::new()).await;
        assert_eq!(outcome.status, "done", "{:?}", outcome.error);
        assert_eq!(calls, 1);
        assert!(waits_of(&entries).is_empty(), "nothing is written for a clean turn");
        assert!(!outcome.waits.waited());
        let usage = usage_of(&entries);
        assert_eq!(usage["token_id"], "tok-1");
        assert!(usage.get("wait_s").is_none() && usage.get("waits").is_none(), "the usage entry names no wait: {usage}");
        turns.release("251202-fak3").await;
        let _ = std::fs::remove_dir_all(ws);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_ended_turn_leaves_no_harness_behind() {
        let (ws, store, s, user_id) = fake_turn_setup("sessions-waits-release").await;
        let (url, calls) = scripted_gateway(vec![sse_text("The file says hi.", "stop") + "data: [DONE]\n\n"]).await;
        let gateway = Gateway::with_proxy(&url, &url);
        let turns = RunningTurns::default();
        let _r = turns.claim(&s.id, "demo").await.unwrap();
        let input = SessionTurnInput {
            session: s.id.clone(), role: s.role.clone(), model: s.model.clone(), user_message_id: user_id,
            text: "read hello.txt".into(), source: None, context: "No uncommitted changes in app.".into(),
            attachments: vec![],
            workspace: ws.clone(), role_prompt: Some("You are a test role.".into()),
            preamble: session_preamble(&ws.to_string_lossy()), permission: "read-only".into(), readonly_git: Vec::new(), vision: false, thinking: "medium".into(),
            bash_timeout_s: sandbar_agent::types::DEFAULT_SESSION_BASH_TIMEOUT_S, job_wait_s: sandbar_agent::types::DEFAULT_SESSION_JOB_WAIT_S, stall_s: sandbar_agent::types::DEFAULT_SESSION_STALL_S,
            history: sandbar_agent::history::HistoryPolicy::default(),
        };
        let probe = hang_tool();
        let outcome = within_budget("the turn ends", run_turn(&store, &gateway, &turns, &info(&s), &ws, &input, vec![probe.clone()], |_| {})).await;
        assert_eq!(outcome.status, "done", "{:?}", outcome.error);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        turns.release(&s.id).await;
        assert_eq!(Arc::strong_count(&probe), 1, "the harness that held the tool outlived the turn: the emitter it keeps holds it");
        let _ = std::fs::remove_dir_all(ws);
    }
