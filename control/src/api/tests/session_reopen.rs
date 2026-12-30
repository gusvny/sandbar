    use super::*;

    fn a_bot(store: &Store, project: &str, name: &str, id: &str, role: &str) -> crate::store::SessionRow {
        let s = crate::store::SessionRow {
            id: id.into(),
            project: project.into(),
            role: role.into(),
            title: format!("{name} ({project})"),
            model: "m".into(),
            thinking: "medium".into(),
            permission: "read-only".into(),
            history_window: None,
            history_refresh: None,
            ended_reason: None,
            reopened_as: None,
            handover: None,
            bot_goal_at: Some(crate::store::now()),
            created_at: crate::store::now(),
            ended_at: None,
            agent_session: None,
            gateway_token_id: None,
            kind: "bot".into(),
            path: None,
            bot_name: Some(name.into()),
            bot_goal: Some("keep the suite green".into()),
            api_token_hash: None,
        };
        store.insert_session(&s).unwrap();
        s
    }

    async fn reopen(state: Arc<ApiState>, id: &str) -> (StatusCode, Value) {
        let r = reopen_session(State(state), AxumPath(id.to_owned())).await;
        let status = r.status();
        (status, response_json(r).await)
    }

    #[tokio::test]
    async fn a_person_s_session_is_refused_by_name_and_an_ended_or_unknown_one_too() {
        let d = crate::test_dir("api-session-reopen-person");
        let store = Store::open(&d.join("home")).unwrap();
        session_with_token(&store, "261221-c001", false);
        let state = a_quiet_api_state(&d, store.clone()).await;
        let (status, v) = reopen(state.clone(), "261221-c001").await;
        assert_eq!(status, StatusCode::CONFLICT, "{v}");
        assert_eq!(v["error"], "session-not-a-bot");
        let message = v["message"].as_str().unwrap();
        assert!(message.contains("is not a bot's session") && message.contains("a person's own session is not"), "{message}");
        let (status, v) = reopen(state.clone(), "261221-nope").await;
        assert_eq!((status, v["error"].as_str()), (StatusCode::NOT_FOUND, Some("session-not-found")), "{v}");
        let ended = a_bot(&store, "demo", "nightwatch", "261221-b001", "developer");
        crate::sessions::end_session(&store, &state.gateway, &state.running, &state.data_dir, &ended.id).await.unwrap();
        let (status, v) = reopen(state.clone(), &ended.id).await;
        assert_eq!((status, v["error"].as_str()), (StatusCode::CONFLICT, Some("session-ended")), "{v}");
        assert_eq!(store.sessions(Some("demo"), 10).unwrap().len(), 2, "the person's session and the ended bot's: nothing was opened");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn a_turn_in_flight_answers_409_and_the_session_stays_as_it_is() {
        let d = crate::test_dir("api-session-reopen-busy");
        let store = Store::open(&d.join("home")).unwrap();
        let bot = a_bot(&store, "demo", "nightwatch", "261221-b002", "developer");
        let state = a_quiet_api_state(&d, store.clone()).await;
        state.running.claim(&bot.id, "demo").await.expect("precondition: the session is free, and now a turn holds it");
        let (status, v) = reopen(state.clone(), &bot.id).await;
        assert_eq!(status, StatusCode::CONFLICT, "{v}");
        assert_eq!(v["error"], "session-busy");
        assert!(v["message"].as_str().unwrap().contains("a turn of session 261221-b002 is already running"), "{v}");
        let row = store.session(&bot.id).unwrap().unwrap();
        assert_eq!((row.ended_at, row.ended_reason, row.reopened_as, row.handover), (None, None, None, None), "nothing was closed or written");
        assert_eq!(store.sessions(Some("demo"), 10).unwrap().len(), 1, "and nothing was opened");
        state.running.release(&bot.id).await;
        assert!(store.subscription_logs_of(&bot.id).unwrap().is_empty(), "a person's reopen leaves no subscription log behind");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn a_bot_s_session_token_cannot_call_it() {
        let d = crate::test_dir("api-session-reopen-token");
        let store = Store::open(&d.join("home")).unwrap();
        let token = session_with_token(&store, "261221-c002", false);
        let bot = a_bot(&store, "demo", "nightwatch", "261221-b003", "developer");
        let state = a_quiet_api_state(&d, store.clone()).await;
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let r = http.post(format!("{base}/v1/sessions/{}/reopen", bot.id)).bearer_auth(&token).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "a session token never reopens a session");
        let v: Value = r.json().await.unwrap();
        assert_eq!(v["error"], "session-token-refused");
        let row = store.session(&bot.id).unwrap().unwrap();
        assert_eq!((row.ended_at, row.reopened_as), (None, None), "the bot's session was not touched");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_idle_bot_session_is_reopened_by_a_person_and_the_answer_is_its_successor() {
        let ws = workspace_with_root_file("api-session-reopen-person-asks", "m");
        let d = ws.parent().unwrap().to_path_buf();
        let store = Store::open(&d.join("home")).unwrap();
        store.upsert_project("demo", &ws.to_string_lossy()).unwrap();
        let bot = a_bot(&store, "demo", "nightwatch", "261221-b004", "developer");
        let url = a_fake_gateway().await;
        let state = an_api_state(&d, store.clone(), &url).await;
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let said = http.post(format!("{base}/v1/sessions/{}/reopen", bot.id)).timeout(Duration::from_secs(60)).send().await.unwrap();
        assert_eq!(said.status(), StatusCode::OK, "an idle bot's session is reopened for a person");
        let v: Value = said.json().await.unwrap();
        let new_id = v["id"].as_str().expect("the answer names the successor");
        assert_ne!(new_id, bot.id);
        assert_eq!((v["reopened_from"].as_str(), v["bot_name"].as_str(), v["ended"].as_bool()), (Some(bot.id.as_str()), Some("nightwatch"), Some(false)), "the answer is the successor's record: {v}");
        let closed = store.session(&bot.id).unwrap().unwrap();
        let new = store.session(new_id).unwrap().unwrap();
        assert_eq!((closed.ended_reason.as_deref(), closed.reopened_as.as_deref()), (Some("reopened"), Some(new_id)), "the old session is closed as reopened and points at its successor");
        assert_eq!((new.kind.as_str(), new.bot_name.as_deref(), new.bot_goal.as_deref(), new.ended_at.is_none()), ("bot", Some("nightwatch"), Some("keep the suite green"), true), "the successor is the same bot with the same goal");
        assert_eq!(new.handover.as_ref().map(|h| (h.text.as_str(), h.from_session.as_str())), Some(("the list is answering", bot.id.as_str())), "the hand-over turn's text is the successor's hand-over");
        let asked = crate::sessions::session_messages_read(&store, &closed).await.unwrap_or_default();
        let request = asked.iter().rev().find(|m| m.role == "user").expect("the hand-over request is the old session's last user message");
        assert!(request.text.contains("This session is being reopened because a person reopened it, so this is its last turn"), "the hand-over request names the reason: {}", request.text);
        assert!(request.text.ends_with(crate::reopen::HANDOVER_REQUEST), "{}", request.text);
        let opening = crate::sessions::session_messages_read(&store, &new).await.unwrap_or_default();
        let first = opening.first().expect("the successor opens with a message");
        assert!(first.text.contains("This is a new session for nightwatch, the same bot with the same model") && first.text.contains("closed now because a person reopened it"), "the opening says what it continues and why: {}", first.text);
        assert!(first.text.contains("the list is answering"), "and carries the hand-over: {}", first.text);
        let again = http.post(format!("{base}/v1/sessions/{}/reopen", bot.id)).send().await.unwrap();
        assert_eq!(again.status(), StatusCode::CONFLICT, "the closed session cannot be reopened again");
        let refused: Value = again.json().await.unwrap();
        assert_eq!(refused["error"], "session-ended");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn a_hand_over_that_cannot_run_leaves_the_session_open_and_says_why() {
        let ws = workspace_with_root_file("api-session-reopen-refused", "m");
        let d = ws.parent().unwrap().to_path_buf();
        let store = Store::open(&d.join("home")).unwrap();
        store.upsert_project("demo", &ws.to_string_lossy()).unwrap();
        let bot = a_bot(&store, "demo", "nightwatch", "261221-b005", "no-such-role");
        let state = an_api_state(&d, store.clone(), "http://127.0.0.1:1").await;
        let (status, v) = reopen(state, &bot.id).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{v}");
        assert_eq!(v["error"], "session-refused");
        let row = store.session(&bot.id).unwrap().unwrap();
        assert_eq!((row.ended_at, row.ended_reason, row.reopened_as), (None, None, None), "the session stays open when its hand-over turn cannot run");
        assert_eq!(store.sessions(Some("demo"), 10).unwrap().len(), 1, "and nothing was opened");
        let _ = std::fs::remove_dir_all(&d);
    }
