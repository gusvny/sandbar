    fn entry_base(id: &str, parent: Option<&str>) -> rpi_harness::session::types::EntryBase {
        rpi_harness::session::types::EntryBase { entry_type: "message".into(), id: id.into(), seq: 0, parent_id: parent.map(str::to_owned), timestamp: 0 }
    }

    fn user(id: &str, parent: Option<&str>, text: &str) -> Entry {
        Entry::Message(rpi_harness::session::types::MessageEntry { base: entry_base(id, parent), message: rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text(text.into()), 0)), terminate: None })
    }

    fn notice(id: &str, parent: Option<&str>, text: &str) -> Entry {
        Entry::Message(rpi_harness::session::types::MessageEntry { base: entry_base(id, parent), message: notice_message(text), terminate: None })
    }

    fn custom(id: &str, parent: Option<&str>, custom_type: &str, data: Value) -> Entry {
        Entry::Custom(rpi_harness::session::types::CustomEntry { base: entry_base(id, parent), custom_type: custom_type.into(), data: Some(data) })
    }

    fn line(seq: u64, mut entry: Entry) -> String {
        entry.base_mut().seq = seq;
        rpi_harness::session::jsonl::encode_mutation(&rpi_harness::session::types::SessionMutation::Entry { seq, timestamp: seq as i64, lane: Some("main".into()), entry })
    }

    fn sequences_of(path: &Path) -> Vec<u64> {
        std::fs::read_to_string(path).unwrap().lines().skip(1).filter(|line| !line.trim().is_empty()).map(|line| serde_json::from_str::<Value>(line).unwrap()["seq"].as_u64().unwrap()).collect()
    }

    async fn texts_of(path: &Path) -> Vec<(String, String)> {
        read_transcript(path).await.unwrap().into_iter().map(|row| (row.role, row.text)).collect()
    }

    fn beside(dir: &Path, starts_with: &str) -> Option<PathBuf> {
        std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(starts_with)))
    }

    const CONFLICT_NOTE: &str = "Line 5 of this conversation's transcript repeats a sequence number an earlier line already used, so it was left out and everything else is shown; the next turn takes it out of the file.";

    const WHOLE_CONVERSATION: [(&str, &str); 4] = [("user", "one"), ("user", "the first answer"), ("system", "a notice from a second hand"), ("user", "two")];

    async fn a_conflicted_transcript(tag: &str, id: &str) -> (PathBuf, PathBuf) {
        let data = test_dir(tag);
        let ws = data.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let path = chat_transcript_path(&data, "demo", id);
        create_transcript(&path, id, &ws).await.unwrap();
        let wake = json!({"kind": "task", "subscription": "261209-kHwe", "condition": "landed", "coalesced": 1});
        let extra = [
            line(1, user("u1", None, "one")),
            line(2, user("a1", Some("u1"), "the first answer")),
            line(3, notice("n1", Some("a1"), "a notice from a second hand")),
            line(3, custom("c1", Some("a1"), CONTEXT_ENTRY_TYPE, json!({"intro": "These are the uncommitted changes.", "summary": "nothing to report"}))),
            line(4, custom("w1", Some("c1"), WAKE_ENTRY_TYPE, wake)),
            line(5, user("u2", Some("w1"), "two")),
            line(6, custom("tok", Some("u2"), USAGE_ENTRY_TYPE, json!({"token_id": "tok-after", "usage": {"prompt_tokens": 3}}))),
        ]
        .join("");
        use std::io::Write as _;
        std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(extra.as_bytes()).unwrap();
        (path, ws)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_line_that_reuses_a_sequence_costs_that_line_and_not_the_conversation() {
        let (path, ws) = a_conflicted_transcript("sessions-conflict-read", "251213-c0nf").await;
        let refused = match JsonlSessionStorage::read_snapshot(transcript_fs(&ws), &path.to_string_lossy(), Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new())).await {
            Ok(_) => panic!("the harness reads a file it refuses?"),
            Err(error) => error,
        };
        assert!(refused.to_string().contains("conflicting mutations share sequence 3"), "{refused}");
        let before = std::fs::read(&path).unwrap();
        let rows = read_transcript(&path).await.unwrap();
        let shown: Vec<(String, String)> = WHOLE_CONVERSATION.iter().map(|(role, text)| (role.to_string(), text.to_string())).collect();
        assert_eq!(
            rows.iter().map(|row| (row.role.clone(), row.text.clone())).collect::<Vec<_>>(),
            [shown, vec![("system".to_owned(), CONFLICT_NOTE.to_owned())]].concat(),
            "the conversation before and after the line is read whole; the line itself is said"
        );
        assert_eq!(rows.last().unwrap().status.as_deref(), Some(TRANSCRIPT_NOTE));
        assert_eq!(rows.last().unwrap().at, rows[3].at, "the report is dated like the transcript's last entry, so it does not move with every read");
        assert_eq!(std::fs::read(&path).unwrap(), before, "reading leaves the file as it is");
        assert_eq!(transcript_token_ids(&path).await, vec!["tok-after".to_owned()], "a token recorded after the line is still found and revoked");
        assert!(!rows[..4].iter().any(|row| row.is_transcript_note()), "only the report is marked as one");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_turn_opens_a_conflicted_transcript_by_taking_the_conflicting_line_out() {
        let (path, ws) = a_conflicted_transcript("sessions-conflict-open", "251213-c0n2").await;
        let conflicting = std::fs::read_to_string(&path).unwrap().lines().nth(4).unwrap().to_owned();
        assert!(conflicting.contains("\"customType\":\"sandbar.context\""), "{conflicting}");
        prepare_transcript_writer(&path, "chat:251213-c0n2:1");
        let storage = open_transcript_writer(&path, &ws).await.unwrap();
        let hs = HarnessSession::new(Arc::new(storage), None);
        hs.append_message(rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text("three".into()), 0))).await.unwrap();
        hs.storage().release_writer_lease();
        remove_transcript_lock(&path);
        assert_eq!(sequences_of(&path), vec![1, 2, 3, 4, 5, 6, 7], "every sequence once, and the turn's own line continues after them");
        let kept: Vec<(String, String)> = WHOLE_CONVERSATION.iter().map(|(role, text)| (role.to_string(), text.to_string())).collect();
        assert_eq!(
            texts_of(&path).await,
            [kept, vec![("user".to_owned(), "three".to_owned())]].concat(),
            "nothing is left out any more, so nothing is reported"
        );
        let sidecar = beside(path.parent().unwrap(), "transcript.jsonl.dropped-").expect("the line is kept beside the file");
        assert_eq!(std::fs::read_to_string(sidecar).unwrap(), format!("{conflicting}\n"));
        let second = open_transcript_writer(&path, &ws).await;
        assert!(second.is_ok(), "the file opens as any other now");
        second.unwrap().release_writer_lease();
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 8, "the repair rewrote the file in place: the header, six kept lines and the turn's");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_notice_during_a_turns_start_waits_for_the_turns_writer() {
        let data = test_dir("sessions-notice-start");
        let ws = data.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let store = Store::open(&data.join("data")).unwrap();
        let id = "251213-n0t1";
        let mut s = session(id, "demo", "Orca", false);
        let path = chat_transcript_path(&data.join("data"), "demo", id);
        create_transcript(&path, id, &ws).await.unwrap();
        s.path = Some(path.to_string_lossy().into_owned());
        store.insert_session(&s).unwrap();
        let turns = running();
        let turn = turns.claim(id, "demo").await.unwrap();
        let (data, ws, info) = (data.join("data"), ws.clone(), info(&s));
        let notice = tokio::spawn(async move {
            let store = Store::open(&data).unwrap();
            append_notice(&store, &data, &info, "model set to x").await
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!notice.is_finished(), "a turn is claimed on the session and has no writer yet: the notice waits for it instead of opening a second hand");
        let storage = open_transcript_writer(&path, &ws).await.unwrap();
        let hs = HarnessSession::new(Arc::new(storage), None);
        turn.set_writer(&hs);
        hs.append_custom_entry(CONTEXT_ENTRY_TYPE, Some(json!({"summary": "No uncommitted changes in app."}))).await.unwrap();
        within_budget("the notice waits for the turn's writer and then ends", notice).await.unwrap().unwrap();
        hs.storage().release_writer_lease();
        remove_transcript_lock(&path);
        turns.release(id).await;
        assert_eq!(sequences_of(&path), vec![1, 2], "the turn's line and then the notice: one hand wrote both");
        assert_eq!(texts_of(&path).await, vec![("system".to_owned(), "model set to x".to_owned())]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_replay_that_went_stale_is_refused_and_the_next_open_sees_the_line() {
        let data = test_dir("sessions-stale-replay");
        let ws = data.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let path = chat_transcript_path(&data, "demo", "251213-st4l");
        create_transcript(&path, "251213-st4l", &ws).await.unwrap();
        let prepared = JsonlSessionStorage::prepare_restore(transcript_fs(&ws), &path.to_string_lossy(), Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new())).await.unwrap();
        let other = HarnessSession::new(Arc::new(open_transcript_writer(&path, &ws).await.unwrap()), None);
        other.append_message(rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text("meanwhile".into()), 0))).await.unwrap();
        other.storage().release_writer_lease();
        drop(other);
        let error = match prepared.commit().await {
            Ok(_) => panic!("a replay the file moved on from must not be trusted"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("session history changed during restore preparation"), "{error}");
        let storage = open_transcript_writer(&path, &ws).await.unwrap();
        HarnessSession::new(Arc::new(storage.clone()), None).append_message(rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text("after".into()), 0))).await.unwrap();
        storage.release_writer_lease();
        assert_eq!(sequences_of(&path), vec![1, 2], "an opener that comes after the other writer continues its sequence");
        assert_eq!(texts_of(&path).await, vec![("user".to_owned(), "meanwhile".to_owned()), ("user".to_owned(), "after".to_owned())]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_transcript_without_a_header_is_reported_and_the_session_goes_on() {
        let data = test_dir("sessions-no-header");
        let ws = data.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let path = chat_transcript_path(&data, "demo", "251213-h34d");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let headless = format!("{}{}", line(11, user("k", None, "eleven")), line(12, user("l", Some("k"), "twelve")));
        std::fs::write(&path, &headless).unwrap();
        let rows = read_transcript(&path).await.unwrap();
        assert_eq!(
            rows.iter().map(|row| (row.role.as_str(), row.text.as_str())).collect::<Vec<_>>(),
            vec![
                ("user", "eleven"),
                ("user", "twelve"),
                (
                    "system",
                    "This conversation's transcript lost its beginning: the file does not start with its header (it begins with entry 11), so nothing before it can be shown. Sending a message here starts the transcript afresh and keeps the old file beside it."
                ),
            ],
            "what the file still holds is shown, and the missing header is said in plain words"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), headless, "reading leaves the file as it is");
        let store = Store::open(&data.join("data")).unwrap();
        let mut s = session("251213-h34d", "demo", "Orca", false);
        s.path = Some(path.to_string_lossy().into_owned());
        store.insert_session(&s).unwrap();
        assert_eq!(session_messages_read(&store, &s).await.unwrap().len(), 3, "the API's read of the session is an answer, not a failure");

        prepare_transcript_writer(&path, "chat:251213-h34d:1");
        let storage = open_transcript_writer(&path, &ws).await.unwrap();
        HarnessSession::new(Arc::new(storage.clone()), None).append_message(rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text("hello again".into()), 0))).await.unwrap();
        storage.release_writer_lease();
        remove_transcript_lock(&path);
        let kept = beside(path.parent().unwrap(), "transcript.jsonl.bak-").expect("the old file is kept beside the new one");
        assert_eq!(std::fs::read_to_string(kept).unwrap(), headless);
        assert_eq!(texts_of(&path).await, vec![("user".to_owned(), "hello again".to_owned())], "the session goes on with a transcript that has a header");
    }
