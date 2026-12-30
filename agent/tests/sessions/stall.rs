    async fn stall_read_request(socket: &mut tokio::net::TcpStream) -> Option<(String, String, String)> {
        use tokio::io::AsyncReadExt;
        let mut request = Vec::new();
        let mut buf = [0u8; 8192];
        let (head_at, length) = loop {
            let n = socket.read(&mut buf).await.ok()?;
            if n == 0 {
                return None;
            }
            request.extend_from_slice(&buf[..n]);
            if let Some(at) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&request[..at]).to_ascii_lowercase();
                let length = head.lines().find_map(|line| line.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
                break (at + 4, length);
            }
        };
        while request.len() < head_at + length {
            let n = socket.read(&mut buf).await.ok()?;
            if n == 0 {
                return None;
            }
            request.extend_from_slice(&buf[..n]);
        }
        let head = String::from_utf8_lossy(&request[..head_at]).to_string();
        let mut lines = head.lines();
        let request_line = lines.next()?.to_string();
        let mut parts = request_line.split_whitespace();
        let method = parts.next()?.to_string();
        let path = parts.next()?.to_string();
        Some((method.to_string(), path.to_string(), head))
    }

    async fn stall_answer(socket: &mut tokio::net::TcpStream, status: &str, body: &str) {
        use tokio::io::AsyncWriteExt;
        let head = format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len());
        let _ = socket.write_all(head.as_bytes()).await;
        let _ = socket.write_all(body.as_bytes()).await;
        let _ = socket.flush().await;
    }

    async fn stall_chunk(socket: &mut tokio::net::TcpStream, chunk: &str) -> bool {
        use tokio::io::AsyncWriteExt;
        socket.write_all(format!("{:x}\r\n{chunk}\r\n", chunk.len()).as_bytes()).await.is_ok()
    }

    async fn stall_stream_gateway(frames: usize, gap: Duration) -> (String, Arc<AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let served = calls.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else { break };
                let calls = served.clone();
                tokio::spawn(async move {
                    use tokio::io::AsyncWriteExt;
                    let Some((method, path, _head)) = stall_read_request(&mut socket).await else { return };
                    if path.contains("/chat/completions") {
                        calls.fetch_add(1, Ordering::SeqCst);
                        if socket.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n").await.is_err() {
                            return;
                        }
                        for step in 0..frames {
                            tokio::time::sleep(gap).await;
                            let frame = json!({"id": "chat-1", "choices": [{"delta": {"content": format!("step {step} ")}, "finish_reason": null}]});
                            if !stall_chunk(&mut socket, &format!("data: {frame}\n\n")).await {
                                return;
                            }
                        }
                        if frames == 0 {
                            tokio::time::sleep(Duration::from_secs(60)).await;
                            return;
                        }
                        let last = json!({"id": "chat-1", "choices": [{"delta": {"content": "the answer"}, "finish_reason": "stop"}]});
                        if !stall_chunk(&mut socket, &format!("data: {last}\n\ndata: [DONE]\n\n")).await {
                            return;
                        }
                        let _ = socket.write_all(b"0\r\n\r\n").await;
                        let _ = socket.flush().await;
                        return;
                    }
                    if path.ends_with("/admin/tokens") && method == "POST" {
                        stall_answer(&mut socket, "200 OK", &json!({"id": "tok-1", "token": "test-token", "task_id": "session:test", "project": "demo", "expires_at": 4_000_000_000u64}).to_string()).await;
                        return;
                    }
                    if path.contains("/usage") {
                        stall_answer(&mut socket, "200 OK", &json!({"prompt_tokens": 11, "completion_tokens": 7, "cache_read_tokens": 3, "requests": 1, "requests_without_usage": 0}).to_string()).await;
                        return;
                    }
                    if path.starts_with("/admin/tokens/") && method == "DELETE" {
                        stall_answer(&mut socket, "200 OK", "\"revoked\"").await;
                        return;
                    }
                    stall_answer(&mut socket, "404 Not Found", "{}").await;
                });
            }
        });
        (format!("http://{addr}"), calls)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_turn_whose_model_call_keeps_streaming_past_the_stall_window_is_not_stopped_as_stalled() {
        let (ws, store, s, _) = fake_turn_setup("sessions-stall-stream").await;
        let (url, calls) = stall_stream_gateway(12, Duration::from_millis(300)).await;
        let gateway = Gateway::with_proxy(&url, &url);
        let turns = RunningTurns::default();
        let _r = turns.claim(&s.id, "demo").await.unwrap();
        let mut input = fake_input(&s, &ws, "keep streaming", "clean");
        input.stall_s = 1;
        let started = std::time::Instant::now();
        let outcome = within_budget("the streaming turn ends", run_turn(&store, &gateway, &turns, &info(&s), &ws, &input, Vec::new(), |_| {})).await;
        assert_eq!(outcome.status, "done", "{:?}", outcome.error);
        assert!(outcome.text.ends_with("the answer"), "the streamed answer is the turn's: {}", outcome.text);
        assert!(started.elapsed() > Duration::from_secs(3), "the call streamed for longer than the stall window: {:?}", started.elapsed());
        assert_eq!(calls.load(Ordering::SeqCst), 1, "the one call streamed to its end");
        turns.release(&s.id).await;
        let _ = std::fs::remove_dir_all(ws);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_turn_whose_model_call_returns_nothing_for_the_stall_window_is_still_stopped_as_stalled() {
        let (ws, store, s, _) = fake_turn_setup("sessions-stall-silent").await;
        let (url, calls) = stall_stream_gateway(0, Duration::from_millis(300)).await;
        let gateway = Gateway::with_proxy(&url, &url);
        let turns = RunningTurns::default();
        let _r = turns.claim(&s.id, "demo").await.unwrap();
        let mut input = fake_input(&s, &ws, "say nothing", "clean");
        input.stall_s = 1;
        let turn_running = turns.clone();
        let turn_session = s.clone();
        let turn_input = input.clone();
        let turn_ws = ws.clone();
        let handle = tokio::spawn({
            let store = store.reopen().unwrap();
            let gateway = gateway.clone();
            async move { run_turn(&store, &gateway, &turn_running, &info(&turn_session), &turn_ws, &turn_input, Vec::new(), |_| {}).await }
        });
        wait_until("the model was called", || calls.load(Ordering::SeqCst) > 0).await;
        let silent_from = std::time::Instant::now();
        let outcome = within_budget("the stall detector stops the turn", handle).await.unwrap();
        assert_eq!(outcome.status, "stopped", "{:?}", outcome.error);
        assert_eq!(outcome.error.as_deref(), Some("stalled for 1 s: no model call or tool result"));
        assert!(silent_from.elapsed() < Duration::from_secs(20), "the turn stopped at its stall deadline: {:?}", silent_from.elapsed());
        assert_eq!(calls.load(Ordering::SeqCst), 1, "the model was not called again after the stall");
        turns.release(&s.id).await;
        let _ = std::fs::remove_dir_all(ws);
    }
