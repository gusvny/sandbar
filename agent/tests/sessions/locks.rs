    async fn start_serialised(turns: RunningTurns, store: Store, gateway: Gateway, s: SessionRow, ws: PathBuf, input: SessionTurnInput) -> (tokio::task::JoinHandle<TurnOutcome>, Arc<AtomicUsize>) {
        let claimed_at = Arc::new(AtomicUsize::new(0));
        let handle = tokio::spawn({
            let claimed_at = claimed_at.clone();
            let turn_turns = turns.clone();
            let sid = s.id.clone();
            async move {
                let won = turns.claim(&sid, "demo").await.ok();
                turns
                    .run_under_claim(&sid, "demo", won, move |_running| async move {
                        claimed_at.fetch_add(1, Ordering::SeqCst);
                        run_turn(&store, &gateway, &turn_turns, &info(&s), &ws, &input, Vec::new(), |_| {}).await
                    })
                    .await
            }
        });
        (handle, claimed_at)
    }

    async fn wait_for_calls(calls: &AtomicUsize, n: usize) {
        wait_until(&format!("the model was called {n} time(s)"), || calls.load(Ordering::SeqCst) >= n).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn two_starts_on_one_session_the_second_waits_for_the_first_and_runs_after() {
        let (ws, store, s, _) = fake_turn_setup("sessions-two-starts").await;
        let (url, calls, bodies) = scripted_gateway_recording_with_slow(
            vec![sse_text("first answer", "stop") + "data: [DONE]\n\n", sse_text("second answer", "stop") + "data: [DONE]\n\n"],
            1,
            2,
        )
        .await;
        let gateway = Gateway::with_proxy(&url, &url);
        let turns = RunningTurns::default();
        let path = PathBuf::from(s.path.clone().unwrap());
        let (first, first_claimed) = start_serialised(turns.clone(), store.reopen().unwrap(), gateway.clone(), s.clone(), ws.clone(), fake_input(&s, &ws, "first message", "first context")).await;
        let (second, second_claimed) = start_serialised(turns.clone(), store.reopen().unwrap(), gateway.clone(), s.clone(), ws.clone(), fake_input(&s, &ws, "second message", "second context")).await;
        wait_for_calls(&calls, 1).await;
        assert_eq!(calls.load(Ordering::SeqCst), 1, "one turn reaches the model while the other waits");
        assert_eq!(first_claimed.load(Ordering::SeqCst) + second_claimed.load(Ordering::SeqCst), 1, "one claim between the two starters");
        assert_eq!(turns.ids().await, vec![s.id.clone()], "one turn in the registry");
        let a = within_budget("the first turn ends", first).await.unwrap();
        let b = within_budget("the second turn ends", second).await.unwrap();
        for outcome in [&a, &b] {
            assert_eq!(outcome.status, "done", "neither turn failed: {:?}", outcome.error);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 2, "one model call per turn");
        let mut texts = vec![a.text.clone(), b.text.clone()];
        texts.sort();
        assert_eq!(texts, vec!["first answer", "second answer"], "the two turns answered in the model's order");
        let requests = bodies.lock().unwrap().clone();
        assert!(requests[1].to_string().contains("first answer"), "the second turn's request is built on the first turn's answer: {}", requests[1]);
        let rows = session_messages_read(&store, &store.session(&s.id).unwrap().unwrap()).await.unwrap();
        let shape: Vec<&str> = rows.iter().map(|r| r.role.as_str()).collect();
        assert_eq!(shape, vec!["user", "assistant", "user", "assistant"], "each turn's message is followed by its answer: {rows:?}");
        assert_eq!(rows[1].text, "first answer");
        assert_eq!(rows[3].text, "second answer");
        assert!(!transcript_lock_path(&path).exists(), "no transcript lock is left");
        assert!(turns.ids().await.is_empty());
        let _ = std::fs::remove_dir_all(ws);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_wake_during_a_turn_is_queued_and_runs_as_the_next_turn() {
        let (ws, store, s, _) = fake_turn_setup("sessions-wake-queued").await;
        let (url, calls, bodies) = scripted_gateway_recording_with_slow(
            vec![sse_text("the message's answer", "stop") + "data: [DONE]\n\n", sse_text("the wake's answer", "stop") + "data: [DONE]\n\n"],
            1,
            2,
        )
        .await;
        let gateway = Gateway::with_proxy(&url, &url);
        let turns = RunningTurns::default();
        let (message, message_claimed) = start_serialised(turns.clone(), store.reopen().unwrap(), gateway.clone(), s.clone(), ws.clone(), fake_input(&s, &ws, "a message from the person", "first context")).await;
        wait_for_calls(&calls, 1).await;
        assert_eq!(message_claimed.load(Ordering::SeqCst), 1, "the message's turn is running");
        let (wake, wake_claimed) = start_serialised(turns.clone(), store.reopen().unwrap(), gateway.clone(), s.clone(), ws.clone(), fake_input(&s, &ws, "⏰ fault-suite\nthe suite is green", "second context")).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(wake_claimed.load(Ordering::SeqCst), 0, "the wake waits: it does not reach the harness while the message's turn holds the transcript");
        assert_eq!(calls.load(Ordering::SeqCst), 1, "the wake asked the model nothing yet");
        assert_eq!(turns.ids().await, vec![s.id.clone()], "the registry holds the running turn only");
        let first = within_budget("the message's turn ends", message).await.unwrap();
        let second = within_budget("the queued wake runs and ends", wake).await.unwrap();
        assert_eq!((first.status.as_str(), first.text.as_str()), ("done", "the message's answer"), "{:?}", first.error);
        assert_eq!((second.status.as_str(), second.text.as_str()), ("done", "the wake's answer"), "the wake ran as the next turn, never refused as busy: {:?}", second.error);
        let requests = bodies.lock().unwrap().clone();
        assert!(requests[1].to_string().contains("⏰ fault-suite"), "the wake's round is the second request: {}", requests[1]);
        let rows = session_messages_read(&store, &store.session(&s.id).unwrap().unwrap()).await.unwrap();
        let shape: Vec<&str> = rows.iter().map(|r| r.role.as_str()).collect();
        assert_eq!(shape, vec!["user", "assistant", "user", "assistant"], "the wake's round stands after the message's turn: {rows:?}");
        assert!(rows[2].text.contains("⏰ fault-suite"), "the wake's source line is in its round: {rows:?}");
        assert_eq!(rows[3].text, "the wake's answer");
        assert!(turns.ids().await.is_empty());
        let _ = std::fs::remove_dir_all(ws);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn serve_shutdown_stops_the_turn_and_leaves_no_transcript_lock() {
        let (ws, store, s, _) = fake_turn_setup("sessions-shutdown-lock").await;
        let (url, calls, _) = fake_gateway_recording(usize::MAX).await;
        let gateway = Gateway::with_proxy(&url, &url);
        let turns = RunningTurns::default();
        let path = PathBuf::from(s.path.clone().unwrap());
        let _r = turns.claim(&s.id, "demo").await.unwrap();

        let input = fake_input(&s, &ws, "wait for shutdown", "clean");
        let turn_running = turns.clone();
        let turn_session = s.clone();
        let sid = s.id.clone();
        let handle = tokio::spawn({
            let store = store.reopen().unwrap();
            let gateway = gateway.clone();
            async move {
                let outcome = run_turn(&store, &gateway, &turn_running, &info(&turn_session), &ws, &input, Vec::new(), |_| {}).await;
                turn_running.release(&sid).await;
                outcome
            }
        });
        wait_until("the model request started", || calls.load(Ordering::SeqCst) > 0).await;

        stop_all(&turns).await;
        let outcome = within_budget("shutdown ends the turn", handle).await.unwrap();
        assert_eq!(outcome.status, "stopped", "{:?}", outcome.error);
        assert!(!transcript_lock_path(&path).exists(), "serve shutdown leaves no transcript lock file");
        let leftovers: Vec<String> = fs::read_dir(path.parent().unwrap()).unwrap()
            .filter_map(Result::ok)
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| name.contains(".lock"))
            .collect();
        assert!(leftovers.is_empty(), "no lock files or ownership records under the session directory: {leftovers:?}");
    }

    fn transcript_file(tag: &str, task_or_session: &str) -> PathBuf {
        let data = test_dir(tag);
        let path = chat_transcript_path(&data, "demo", task_or_session);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{\"kind\":\"header\"}\n").unwrap();
        path
    }

    fn dead_pid() -> u32 {
        let mut child = std::process::Command::new("sh").args(["-c", "exit 0"]).spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        pid
    }

    #[test]
    fn a_transcript_lock_that_names_a_dead_pid_is_taken_over() {
        let path = transcript_file("sessions-lock-dead-pid", "251202-d3ad");
        let lock = transcript_lock_path(&path);
        let owner = transcript_lock_owner_path(&path);
        fs::write(&lock, "9").unwrap();
        let dead = dead_pid();
        let record = TranscriptLockOwner {
            pid: dead,
            serve_pid: dead,
            serve_id: "gone-serve".into(),
            turn: "chat:old".into(),
        };
        fs::write(&owner, serde_json::to_vec(&record).unwrap()).unwrap();

        assert!(take_over_stale_transcript_lock(&path, "chat:new"), "a dead owner's lock is taken over");
        assert!(!lock.exists(), "the stale lock sidecar is removed");
        assert!(!owner.exists(), "its ownership record goes with it");
    }

    #[test]
    fn a_transcript_lock_of_this_live_serve_with_a_running_turn_is_respected() {
        let path = transcript_file("sessions-lock-live-pid", "251202-l1ve");
        let lock = transcript_lock_path(&path);
        let owner = transcript_lock_owner_path(&path);
        fs::write(&lock, "9").unwrap();
        record_transcript_lock_owner(&path, "chat:live").unwrap();

        assert!(!take_over_stale_transcript_lock(&path, "chat:live"), "the live turn's lock is not broken");
        assert!(lock.exists(), "the running turn keeps its lock");
        assert!(owner.exists(), "the running turn keeps its ownership record");

        remove_transcript_lock(&path);
        assert!(!lock.exists() && !owner.exists(), "releasing the turn removes both sidecars");
    }

    #[test]
    fn a_transcript_lock_recorded_by_another_serve_process_is_taken_over() {
        let path = transcript_file("sessions-lock-restart", "251202-r3st");
        let lock = transcript_lock_path(&path);
        let owner = transcript_lock_owner_path(&path);
        fs::write(&lock, "9").unwrap();
        let record = TranscriptLockOwner {
            pid: std::process::id(),
            serve_pid: std::process::id(),
            serve_id: "previous-serve".into(),
            turn: "chat:live".into(),
        };
        fs::write(&owner, serde_json::to_vec(&record).unwrap()).unwrap();

        assert!(take_over_stale_transcript_lock(&path, "chat:live"), "a restart's lock is taken over");
        assert!(!lock.exists() && !owner.exists());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn taking_over_a_stale_lock_lets_the_next_writer_open_the_transcript() {
        let data = test_dir("sessions-lock-takeover-writer");
        let ws = data.join("ws");
        fs::create_dir_all(&ws).unwrap();
        let path = chat_transcript_path(&data, "demo", "251202-w1re");
        create_transcript(&path, "251202-w1re", &ws).await.unwrap();
        let lock = transcript_lock_path(&path);

        let held = fs::OpenOptions::new().read(true).write(true).create(true).open(&lock).unwrap();
        let rc = unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&held), libc::LOCK_EX | libc::LOCK_NB) };
        assert_eq!(rc, 0, "the test holds the old lock file");
        let record = TranscriptLockOwner {
            pid: dead_pid(),
            serve_pid: dead_pid(),
            serve_id: "killed-serve".into(),
            turn: "chat:old".into(),
        };
        fs::write(transcript_lock_owner_path(&path), serde_json::to_vec(&record).unwrap()).unwrap();

        prepare_transcript_writer(&path, "chat:new");
        assert!(!lock.exists(), "the stale lock path is gone before the writer opens the file");

        let storage = JsonlSessionStorage::load(
            transcript_fs(&ws), &path.to_string_lossy(), Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new()),
        ).await.expect("the next writer opens the transcript despite the surviving old inode");
        let hs = HarnessSession::new(Arc::new(storage), None);
        hs.append_custom_entry(USAGE_ENTRY_TYPE, Some(json!({"token_id": "tok-after-restart"}))).await.unwrap();
        hs.storage().release_writer_lease();
        drop(hs);
        assert_eq!(transcript_token_ids(&path).await, vec!["tok-after-restart".to_owned()]);
        drop(held);
        remove_transcript_lock(&path);
    }

    #[test]
    fn serve_start_clears_every_transcript_lock_sidecar_left_by_the_previous_process() {
        let data = test_dir("sessions-start-lock-sweep");
        let paths = [
            chat_transcript_path(&data, "demo", "251202-5w33p"),
            task_round_transcript_path(&data, "251202-5w33p", "agent", 1),
            task_round_transcript_path(&data, "251202-5w33p", "review", 2),
        ];
        for path in &paths {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "{\"kind\":\"header\"}\n").unwrap();
            fs::write(transcript_lock_path(path), "3").unwrap();
            fs::write(transcript_lock_owner_path(path), b"{\"pid\":1}").unwrap();
        }
        let kept = data.join("sessions/chat/demo/keep.txt");
        fs::write(&kept, "not a lock").unwrap();
        let outside = data.join("other/kept.jsonl.lock");
        fs::create_dir_all(outside.parent().unwrap()).unwrap();
        fs::write(&outside, "not under sessions").unwrap();

        assert_eq!(clear_transcript_locks(&data), 6, "three locks and three ownership records are removed");
        for path in &paths {
            assert!(!transcript_lock_path(path).exists(), "chat, agent and review locks are gone: {}", path.display());
            assert!(!transcript_lock_owner_path(path).exists(), "their ownership records are gone too");
            assert!(path.exists(), "the transcript itself is kept: {}", path.display());
        }
        assert!(kept.exists(), "other files under sessions are untouched");
        assert!(outside.exists(), "a lock outside the sessions tree is untouched");
    }
