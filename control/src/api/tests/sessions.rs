    use super::*;

    #[tokio::test]
    async fn a_session_token_is_required_and_must_belong_to_an_open_session() {
        let store = Store::open(&crate::test_dir("api-session-auth")).unwrap();
        let token = session_with_token(&store, "251130-t0k1", false);
        let live = authenticate_session(&store, Some(&token)).await.unwrap();
        assert_eq!((live.id.as_str(), live.project.as_str()), ("251130-t0k1", "demo"));

        let missing = authenticate_session(&store, None).await.err().unwrap();
        assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(response_json(missing).await["error"], "session-token-missing");

        let unknown = authenticate_session(&store, Some("unknown-token")).await.err().unwrap();
        assert_eq!(unknown.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(response_json(unknown).await["error"], "session-token-invalid");

        let ended_token = session_with_token(&store, "251130-t0k2", true);
        let ended = authenticate_session(&store, Some(&ended_token)).await.err().unwrap();
        assert_eq!(ended.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(response_json(ended).await["error"], "session-token-ended");
    }

    #[tokio::test]
    async fn a_session_token_is_still_refused_by_name_on_the_cancel_route_and_the_task_stays_open() {
        let d = crate::test_dir("api-session-token-cancel");
        let store = Store::open(&d.join("home")).unwrap();
        let token = session_with_token(&store, "261214-b0t1", false);
        store.insert_task(&task_row("261214-ownT")).unwrap();
        let state = a_quiet_api_state(&d, store.clone()).await;
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let r = http.post(format!("{base}/v1/tasks/261214-ownT/cancel")).bearer_auth(&token).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "a token never cancels: inside a task's round the cancel route stays refused");
        let v: Value = r.json().await.unwrap();
        assert_eq!(v["error"], "session-token-refused");
        let message = v["message"].as_str().unwrap();
        assert!(message.contains("a session token may only use /v1/agent/tasks"), "{message}");
        assert!(message.contains("a bot signs and cancels a task it owns through `bot_action` in its own session"), "the refusal says where a bot cancels its own task: {message}");
        assert!(!message.contains("only people"), "a bot cancels its own task now: {message}");
        assert_eq!(store.task("261214-ownT").unwrap().unwrap().close_state, None, "the task is untouched");
        assert!(store.activities_of("261214-ownT").unwrap().is_empty(), "no row was written");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn list_tasks_and_list_bots_run_every_store_query_off_the_runtime_thread() {
        let d = crate::test_dir("api-store-off-thread");
        let store = Store::open(&d).unwrap();
        store.insert_task(&task_row("261209-oFFt")).unwrap();
        let state = a_quiet_api_state(&d, store.clone()).await;
        let counting = store.clone();
        let calls = tokio::spawn(async move {
            counting.reset_runtime_thread_calls();
            let tasks = list_tasks(State(state.clone()), Query(ListQuery { project: None, state: None, tags: None, limit: Some(10) })).await;
            assert_eq!(tasks.status(), StatusCode::OK);
            let bots = list_bots(State(state.clone()), Query(BotQuery { project: None })).await;
            assert_eq!(bots.status(), StatusCode::OK);
            counting.runtime_thread_calls()
        })
        .await
        .unwrap();
        assert_eq!(calls, 0, "no store query ran on a runtime worker thread");
        let _ = std::fs::remove_dir_all(d);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn posting_a_message_with_an_attachment_and_deleting_a_session_run_every_store_query_off_the_runtime_thread() {
        let f = round_fixture("api-store-off-thread-attachments");
        let id = "261209-aTt1";
        let attachment = a_chat_session_with_an_image(&f, id);
        let state = a_quiet_api_state(&f.d, f.store.clone()).await;
        let counting = f.store.clone();
        let calls = tokio::spawn(async move {
            counting.reset_runtime_thread_calls();
            let posted = post_message(
                State(state.clone()),
                AxumPath(id.to_owned()),
                Json(serde_json::from_value(json!({"text": "look at this", "attachments": [attachment]})).unwrap()),
            )
            .await;
            assert_eq!(posted.status(), StatusCode::BAD_REQUEST);
            let deleted = delete_session(State(state.clone()), AxumPath(id.to_owned())).await;
            assert_eq!(deleted.status(), StatusCode::OK);
            counting.runtime_thread_calls()
        })
        .await
        .unwrap();
        assert!(f.store.session_attachments(id).unwrap().is_empty(), "the delete ran: the rows are gone");
        assert!(f.store.session(id).unwrap().is_none(), "the delete ran: the session's row is gone");
        assert_eq!(calls, 0, "the attachment reads and the delete ran off the runtime worker");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_session_picture_is_read_back_as_it_was_uploaded_and_only_by_its_own_session() {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        let f = round_fixture("api-attachment-read");
        let (id, other) = ("261222-rEaD", "261222-rEaE");
        a_chat_session(&f, id);
        a_chat_session_titled(&f, other, "another chat");
        let state = a_quiet_api_state(&f.d, f.store.clone()).await;
        let png = b"\x89PNG\r\n\x1a\n\x00\x01\x02";
        let data = STANDARD.encode(png);
        let posted = post_attachment(State(state.clone()), AxumPath(id.to_owned()), Json(serde_json::from_value(json!({"name": "paste.png", "media_type": "image/png", "data": data})).unwrap())).await;
        assert_eq!(posted.status(), StatusCode::OK);
        let attachment = response_json(posted).await["id"].as_str().unwrap().to_owned();
        let read = get_attachment(State(state.clone()), AxumPath((id.to_owned(), attachment.clone()))).await;
        assert_eq!(read.status(), StatusCode::OK);
        let picture = response_json(read).await;
        assert_eq!(picture["data"], json!(data), "the bytes come back as they went up");
        assert_eq!(picture["bytes"], json!(png.len()));
        assert_eq!((picture["id"].as_str(), picture["name"].as_str(), picture["media_type"].as_str()), (Some(attachment.as_str()), Some("paste.png"), Some("image/png")));
        let elsewhere = get_attachment(State(state.clone()), AxumPath((other.to_owned(), attachment.clone()))).await;
        assert_eq!(elsewhere.status(), StatusCode::NOT_FOUND);
        assert_eq!(response_json(elsewhere).await["error"], "attachment-not-found");
        let session = f.store.session(id).unwrap().unwrap();
        let file = crate::attachments::session_dir(&state.data_dir, &session.kind, &session.project, id).join(format!("{attachment}.png"));
        assert!(file.is_file(), "{}", file.display());
        std::fs::remove_file(&file).unwrap();
        let missing = get_attachment(State(state.clone()), AxumPath((id.to_owned(), attachment))).await;
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
        assert_eq!(response_json(missing).await["error"], "attachment-file-missing");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    fn message_rows(id: &str, texts: &[&str]) -> Vec<crate::store::SessionMessageRow> {
        texts.iter().enumerate().map(|(n, text)| crate::store::SessionMessageRow {
            meter: None, id: 0, session_id: id.into(), at: crate::store::now(), role: if n % 2 == 0 { "user" } else { "assistant" }.into(), text: (*text).into(),
            source: None, model: None, status: None, usage: None, turns: None, context: None,
            history_cap: None, history_dropped: None, attachments: None, tool_calls: None, permission: None,
        }).collect()
    }

    async fn listed_ids(state: &Arc<ApiState>) -> Vec<String> {
        let r = list_sessions(State(state.clone()), Query(SessionsQuery { project: Some("demo".into()) })).await;
        assert_eq!(r.status(), StatusCode::OK);
        response_json(r).await.as_array().unwrap().iter().map(|s| s["id"].as_str().unwrap().to_owned()).collect()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ending_a_session_keeps_it_listed_with_its_messages_and_attachments() {
        let f = round_fixture("api-session-end-keeps");
        let id = "261209-eNdK";
        let data_dir = f.d.join("home");
        let path = write_a_transcript(&data_dir, f.repo.parent().unwrap(), id, 2, "the last answer", false).await;
        a_chat_session_at(&f, id, &path);
        let attachment = crate::attachments::save(&data_dir, "chat", "demo", id, "261209-aTTk-p1", "image/png", b"png").unwrap();
        f.store.insert_session_attachment(&crate::store::AttachmentRow { id: "261209-aTTk-p1".into(), session_id: id.into(), name: "paste.png".into(), media_type: "image/png".into(), bytes: 3, created_at: crate::store::now(), from: crate::attachments::PERSON.to_owned(), note: None, source: None }).unwrap();
        let state = a_quiet_api_state(&f.d, f.store.clone()).await;
        let before = response_json(get_session(State(state.clone()), AxumPath(id.to_owned()), Query(SessionPageQuery::default())).await).await;
        let count = before["messages"].as_array().unwrap().len();
        assert_eq!(count, 6, "the transcript's rows are read before the end: {before}");

        let ended = end_session(State(state.clone()), AxumPath(id.to_owned())).await;
        assert_eq!(ended.status(), StatusCode::OK);
        let ended = response_json(ended).await;
        assert_eq!((ended["ended"].clone(), ended["ended_now"].clone()), (json!(true), json!(true)), "{ended}");
        assert_eq!(ended["messages"].as_array().unwrap().len(), count, "the answer carries what was said");

        assert!(path.is_file() && attachment.is_file(), "End removes no file");
        let after = response_json(get_session(State(state.clone()), AxumPath(id.to_owned()), Query(SessionPageQuery::default())).await).await;
        assert_eq!(after["ended"], json!(true));
        assert_eq!(after["messages"].as_array().unwrap().len(), count, "the conversation stays readable");
        assert_eq!(after["attachments"].as_array().unwrap().len(), 1, "its attachments stay listed");
        let listed = listed_ids(&state).await;
        assert_eq!(listed, vec![id.to_owned()], "an ended session stays in the list");
        let row = f.store.session(id).unwrap().unwrap();
        assert!(row.ended_at.is_some() && row.gateway_token_id.is_none(), "ended: the token is forgotten");

        let again = response_json(end_session(State(state.clone()), AxumPath(id.to_owned())).await).await;
        assert_eq!(again["ended_now"], json!(false), "a second end says it was already ended");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn end_then_delete_removes_an_ended_bot_session_from_the_list_and_the_disk() {
        let f = round_fixture("api-session-delete-bot");
        let id = "261205-5EgR";
        let other = "261205-M4nT";
        let data_dir = f.d.join("home");
        a_bot_session(&f.store, "demo", "nightwatch", id);
        a_bot_session(&f.store, "demo", "heron", other);
        let state = a_quiet_api_state(&f.d, f.store.clone()).await;
        let opened = response_json(get_session(State(state.clone()), AxumPath(id.to_owned()), Query(SessionPageQuery::default())).await).await;
        let read_path = PathBuf::from(opened["path"].as_str().expect("the first read gives the bot its transcript"));
        let read_dir = read_path.parent().unwrap().to_path_buf();
        assert_eq!(read_dir, crate::sessions::session_transcript_dir(&data_dir, "chat", "demo", id), "a bot's transcript is read from the chat tree, whatever its kind");
        write_a_transcript(&data_dir, f.repo.parent().unwrap(), id, 1, "the bot's last answer", false).await;
        let count = response_json(get_session(State(state.clone()), AxumPath(id.to_owned()), Query(SessionPageQuery::default())).await).await["messages"].as_array().unwrap().len();
        assert!(count > 0, "the bot said something");
        std::fs::create_dir_all(sandbar_agent::sandbox::session_control_dir(&data_dir, id)).unwrap();
        f.store.insert_session_message(&message_rows(id, &["an old row before the transcript"]).remove(0)).unwrap();
        let task = a_task_that_records_no_worktree("261205-tA05", &format!("session:{id}"), Some("nightwatch"));
        f.store.insert_task(&task).unwrap();
        assert_eq!(listed_ids(&state).await, vec![other.to_owned(), id.to_owned()], "newest first; both bots are listed");

        let ended = response_json(end_session(State(state.clone()), AxumPath(id.to_owned())).await).await;
        assert_eq!((ended["ended"].clone(), ended["ended_now"].clone()), (json!(true), json!(true)), "{ended}");
        assert!(read_dir.is_dir() && read_path.is_file(), "End alone keeps the transcript");
        assert_eq!(listed_ids(&state).await, vec![other.to_owned(), id.to_owned()], "End alone keeps the session in the list");

        let deleted = delete_session(State(state.clone()), AxumPath(id.to_owned())).await;
        assert_eq!(deleted.status(), StatusCode::OK);
        assert_eq!(response_json(deleted).await, json!({ "id": id, "deleted": true, "ended_now": false }));

        assert_eq!(listed_ids(&state).await, vec![other.to_owned()], "the list of every window reads this: the deleted bot is gone, the other stays");
        let gone = get_session(State(state.clone()), AxumPath(id.to_owned()), Query(SessionPageQuery::default())).await;
        assert_eq!(gone.status(), StatusCode::NOT_FOUND);
        assert_eq!(response_json(gone).await["error"], json!("session-not-found"));
        assert!(!read_dir.exists(), "its transcript directory is gone");
        assert!(!sandbar_agent::sandbox::session_root(&data_dir, id).exists(), "its sandbox state is gone");
        assert!(f.store.session(id).unwrap().is_none(), "its row is gone");
        assert!(f.store.session_messages(id).unwrap().is_empty(), "its messages are gone");
        assert!(f.store.session(other).unwrap().is_some(), "the other bot keeps its row");
        let events: Vec<(String, Value)> = state.events.after(0).into_iter().filter(|e| e.kind == "session").map(|e| (e.task.clone(), e.change.clone())).collect();
        assert_eq!(events, vec![(id.to_owned(), json!({ "state": "deleted", "project": "demo" }))], "every window hears the delete on the event stream");

        let listed_tasks = list_tasks(State(state.clone()), Query(ListQuery { project: Some("demo".into()), state: None, tags: None, limit: Some(10) })).await;
        assert_eq!(listed_tasks.status(), StatusCode::OK);
        let task_views = response_json(listed_tasks).await;
        let opened_from_it = task_views.as_array().unwrap().iter().find(|t| t["id"] == json!(task.id)).expect("a task opened from the deleted session still renders");
        assert_eq!((opened_from_it["created_by"].clone(), opened_from_it["owner"].clone()), (json!(format!("session:{id}")), json!("nightwatch")), "{task_views}");

        let twice = delete_session(State(state.clone()), AxumPath(id.to_owned())).await;
        assert_eq!(twice.status(), StatusCode::NOT_FOUND, "a deleted session is not found");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_file_that_cannot_be_removed_is_a_refusal_and_the_session_stays_in_the_list() {
        use std::os::unix::fs::PermissionsExt as _;
        let f = round_fixture("api-session-delete-refused");
        let id = "261209-d1rR";
        let data_dir = f.d.join("home");
        let path = write_a_transcript(&data_dir, f.repo.parent().unwrap(), id, 1, "kept while a file cannot go", false).await;
        a_chat_session_at(&f, id, &path);
        let dir = path.parent().unwrap().to_path_buf();
        let locked = dir.join("locked");
        std::fs::create_dir_all(&locked).unwrap();
        std::fs::write(locked.join("held"), "a file this process may not remove").unwrap();
        let state = a_quiet_api_state(&f.d, f.store.clone()).await;
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
        let refused = delete_session(State(state.clone()), AxumPath(id.to_owned())).await;
        let restorable = std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).is_ok();
        if unsafe { libc::getuid() } == 0 || !restorable {
            let _ = std::fs::remove_dir_all(&f.d);
            return;
        }
        assert_eq!(refused.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let refused = response_json(refused).await;
        assert_eq!(refused["error"], json!("session-delete-failed"), "{refused}");
        assert!(refused["message"].as_str().unwrap().contains("removing the transcript failed"), "the refusal says what could not be removed: {refused}");
        assert!(dir.is_dir(), "nothing pretends the directory is gone");
        assert_eq!(listed_ids(&state).await, vec![id.to_owned()], "a refused delete leaves the session in the list");
        let row = f.store.session(id).unwrap().expect("its row stays");
        assert!(row.ended_at.is_some(), "the end before it took effect");
        assert!(state.events.after(0).is_empty(), "nothing was deleted, so no window is told so");

        let deleted = delete_session(State(state.clone()), AxumPath(id.to_owned())).await;
        assert_eq!(deleted.status(), StatusCode::OK, "once the file can go, the same delete goes through");
        assert!(!dir.exists());
        assert!(listed_ids(&state).await.is_empty());
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn delete_refuses_the_transcript_index_of_a_task_round_and_touches_no_file() {
        let f = round_fixture("api-session-delete-task-row");
        let task = a_task_that_records_no_worktree("261209-r0wT", "host", None);
        f.store.insert_task(&task).unwrap();
        let transcript = f.d.join("home/sessions/tasks/2026/12/261209-r0wT/agent-1.jsonl");
        std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        std::fs::write(&transcript, "the round's transcript").unwrap();
        f.store.upsert_task_transcript(&task.id, "demo", "developer", "m", &transcript.to_string_lossy(), "pi-1").unwrap();
        let state = a_quiet_api_state(&f.d, f.store.clone()).await;
        let refused = delete_session(State(state.clone()), AxumPath(task.id.to_owned())).await;
        assert_eq!(refused.status(), StatusCode::CONFLICT);
        let refused = response_json(refused).await;
        assert_eq!(refused["error"], json!("session-refused"), "{refused}");
        assert!(refused["message"].as_str().unwrap().contains("not a conversation"), "{refused}");
        assert!(transcript.is_file(), "a task's transcript is no session's to delete");
        assert!(f.store.session(&task.id).unwrap().is_some(), "its index row stays, so the task's rounds still render");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_long_session_returns_a_bounded_tail_and_before_walks_back_without_duplicates() {
        let f = round_fixture("api-session-page");
        let id = "261209-pAgE";
        a_chat_session(&f, id);
        for n in 1..=250 {
            let role = if n % 2 == 0 { "assistant" } else { "user" };
            f.store.insert_session_message(&crate::store::SessionMessageRow {
                meter: None, id: 0, session_id: id.into(), at: crate::store::now(), role: role.into(), text: format!("message {n}"),
                source: None, model: None, status: None, usage: None, turns: None, context: None,
                history_cap: None, history_dropped: None, attachments: None, tool_calls: None, permission: None,
            }).unwrap();
        }
        let state = a_quiet_api_state(&f.d, f.store.clone()).await;
        let read = |session: &'static str, before: Option<i64>, limit: Option<usize>| {
            let state = state.clone();
            async move {
                let r = get_session(State(state), AxumPath(session.to_owned()), Query(SessionPageQuery { before, limit })).await;
                assert_eq!(r.status(), StatusCode::OK);
                response_json(r).await
            }
        };
        let tail = read(id, None, None).await;
        let tail_messages = tail["messages"].as_array().unwrap();
        assert_eq!(tail_messages.len(), 250, "short messages are not cut short when there is room for more");
        assert_eq!(tail["older_count"], json!(0));
        assert_eq!(tail["total_messages"], json!(250));
        assert_eq!(tail["limit"], json!(crate::sessions::SESSION_PAGE_LIMIT));
        assert!(tail["cursor"].is_null(), "the whole short session is one page");
        assert_eq!(tail_messages.first().unwrap()["id"], json!(1));
        assert_eq!(tail_messages.last().unwrap()["id"], json!(250));

        let long = "261209-10ng";
        f.store.insert_session(&crate::store::SessionRow {
            id: long.into(), project: "demo".into(), role: "developer".into(), title: "a long chat".into(),
            model: "deepseek-v4-flash".into(), thinking: "medium".into(), permission: "workspace-write".into(),
            history_window: None, history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None, created_at: crate::store::now(), ended_at: None,
            agent_session: None, gateway_token_id: None, kind: "chat".into(), path: None,
            bot_name: None, bot_goal: None, api_token_hash: None,
        }).unwrap();
        for _ in 1..=12 {
            f.store.insert_session_message(&crate::store::SessionMessageRow {
                meter: None, id: 0, session_id: long.into(), at: crate::store::now(), role: "user".into(), text: "x".repeat(40_000),
                source: None, model: None, status: None, usage: None, turns: None, context: None,
                history_cap: None, history_dropped: None, attachments: None, tool_calls: None, permission: None,
            }).unwrap();
        }
        let long_tail = read(long, None, None).await;
        let long_messages = long_tail["messages"].as_array().unwrap();
        assert_eq!(long_messages.len(), 3, "three long messages fill the page's text budget");
        assert_eq!(long_tail["older_count"], json!(9));
        assert_eq!(long_tail["total_messages"], json!(12));
        assert_eq!(long_tail["limit"], json!(crate::sessions::SESSION_PAGE_LIMIT));
        assert_eq!(long_tail["cursor"], json!(10));
        assert_eq!(long_messages.first().unwrap()["id"], json!(10));
        assert_eq!(long_messages.last().unwrap()["id"], json!(12));

        let cursor = long_messages.first().unwrap()["id"].as_i64().unwrap();
        let page = read(long, Some(cursor), Some(2)).await;
        let page_messages = page["messages"].as_array().unwrap();
        assert_eq!(page_messages.len(), 2, "a limit asked for is the most the page carries");
        assert_eq!(page_messages.first().unwrap()["id"], json!(8));
        assert_eq!(page_messages.last().unwrap()["id"], json!(9));
        assert_eq!(page["older_count"], json!(7));
        assert_eq!(page["cursor"], json!(8), "the page names the cursor its first row pages before");
        let mut seen = std::collections::BTreeSet::new();
        for m in long_messages.iter().chain(page_messages.iter()) {
            assert!(seen.insert(m["id"].as_i64().unwrap()), "a message was returned twice");
        }
        assert_eq!(tail_messages.last().unwrap()["id"], json!(250), "the short session's tail ends at its newest message");

        let short = "261209-sh0r";
        f.store.insert_session(&crate::store::SessionRow {
            id: short.into(), project: "demo".into(), role: "developer".into(), title: "a short chat".into(),
            model: "deepseek-v4-flash".into(), thinking: "medium".into(), permission: "workspace-write".into(),
            history_window: None, history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None, created_at: crate::store::now(), ended_at: None,
            agent_session: None, gateway_token_id: None, kind: "chat".into(), path: None,
            bot_name: None, bot_goal: None, api_token_hash: None,
        }).unwrap();
        for n in 1..=3 {
            f.store.insert_session_message(&crate::store::SessionMessageRow {
                meter: None, id: 0, session_id: short.into(), at: crate::store::now(), role: "user".into(), text: format!("only {n}"),
                source: None, model: None, status: None, usage: None, turns: None, context: None,
                history_cap: None, history_dropped: None, attachments: None, tool_calls: None, permission: None,
            }).unwrap();
        }
        let r = get_session(State(state), AxumPath(short.to_owned()), Query(SessionPageQuery::default())).await;
        let whole = response_json(r).await;
        assert_eq!(whole["messages"].as_array().unwrap().len(), 3);
        assert_eq!(whole["older_count"], json!(0));
        assert!(whole["cursor"].is_null(), "a short session has no cursor and asks for nothing");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_session_whose_transcript_lost_its_header_is_answered_with_what_it_still_holds() {
        let f = round_fixture("api-session-no-header");
        let data_dir = f.d.join("home");
        let id = "261213-h34d";
        let path = crate::sessions::chat_transcript_path(&data_dir, "demo", id);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let left = rpi_agent::AgentMessage::User(rpi_ai::types::UserMessage::new(rpi_ai::types::UserContent::Text("what is left of it".to_owned()), 1_000));
        std::fs::write(&path, format!("{}\n", a_transcript_line(11, "k", &Value::Null, 1_000, &left))).unwrap();
        a_chat_session_at(&f, id, &path);
        let state = a_quiet_api_state(&f.d, f.store.clone()).await;
        let read = get_session(State(state.clone()), AxumPath(id.to_owned()), Query(SessionPageQuery { before: None, limit: None })).await;
        assert_eq!(read.status(), StatusCode::OK, "the session is not taken away");
        let v = response_json(read).await;
        let messages = v["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 2, "{v}");
        assert_eq!((messages[0]["role"].as_str(), messages[0]["text"].as_str()), (Some("user"), Some("what is left of it")), "what the file still holds is shown");
        assert_eq!(messages[1]["status"], json!("transcript"));
        assert!(messages[1]["text"].as_str().unwrap().starts_with("This conversation's transcript lost its beginning"), "{}", messages[1]["text"]);
        assert!(v["preview"].as_str().is_none_or(|p| !p.contains("lost its beginning")), "the report is not the session's preview: {}", v["preview"]);
        let listed = list_sessions(State(state), Query(SessionsQuery { project: Some("demo".into()) })).await;
        assert_eq!(listed.status(), StatusCode::OK);
        assert!(response_json(listed).await.as_array().unwrap().iter().any(|row| row["id"] == json!(id)), "and it stays in the list");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_list_previews_a_huge_transcript_from_its_tail_and_never_reads_it_whole() {
        let f = round_fixture("api-list-tail-preview");
        let ws = f.repo.parent().unwrap().to_path_buf();
        let data_dir = f.d.join("home");
        let huge = "261210-hUg3";
        let path = write_a_transcript(&data_dir, &ws, huge, 8_000, "the transcript's last answer", true).await;
        let size = std::fs::metadata(&path).unwrap().len();
        assert!(size > 16 * 1024 * 1024, "the fixture is a long conversation: {size} bytes");
        a_chat_session_at(&f, huge, &path);
        for i in 0..9 {
            let id = format!("261210-sM{i:02}");
            let small = write_a_transcript(&data_dir, &ws, &id, 1, &format!("the answer in {id}"), false).await;
            a_chat_session_at(&f, &id, &small);
        }
        let short = write_a_transcript(&data_dir, &ws, "261210-sH0t", 2, "the short one's last answer", false).await;
        let short_rows = sandbar_agent::transcript::read_transcript(&short).await.unwrap();
        assert_eq!(short_rows.len(), 6, "the fixture's lines are the transcript lines rpi-harness reads (a user and an assistant row per turn, then the last question and its answer): {short_rows:?}");
        assert_eq!(short_rows.last().map(crate::sessions::preview_of), Some("assistant: the short one's last answer".to_owned()));
        assert_eq!(sandbar_agent::transcript::read_transcript_tail(&short).await.unwrap().rows.last().map(crate::sessions::preview_of), Some("assistant: the short one's last answer".to_owned()), "a short transcript fits in one read, so the tail read is the whole-file read");
        let state = a_quiet_api_state(&f.d, f.store.clone()).await;

        let started = std::time::Instant::now();
        let r = list_sessions(State(state.clone()), Query(SessionsQuery { project: Some("demo".into()) })).await;
        let took = started.elapsed();
        assert_eq!(r.status(), StatusCode::OK);
        let listed = response_json(r).await;
        let rows = listed.as_array().unwrap();
        assert_eq!(rows.len(), 10, "ten sessions, one of them huge: {listed}");
        let listed_huge = rows.iter().find(|r| r["id"] == json!(huge)).expect("the huge session is in the list");
        assert_eq!(listed_huge["preview"], json!("assistant: the transcript's last answer"), "the preview is the known last message, past the broken line");
        for i in 0..9 {
            let id = format!("261210-sM{i:02}");
            let listed_small = rows.iter().find(|r| r["id"] == json!(id)).expect("each small session is in the list");
            assert_eq!(listed_small["preview"], json!(format!("assistant: the answer in {id}")), "a short conversation's preview is its last message too");
        }

        let tail = sandbar_agent::transcript::read_transcript_tail(&path).await.unwrap();
        assert_eq!(tail.rows.last().map(crate::sessions::preview_of), Some("assistant: the transcript's last answer".to_owned()));
        assert!(tail.bytes_read <= sandbar_agent::transcript::PREVIEW_TAIL_MAX_BYTES, "a preview reads at most {} bytes of a transcript, whatever its size: it read {} of {size}", sandbar_agent::transcript::PREVIEW_TAIL_MAX_BYTES, tail.bytes_read);
        assert!(tail.bytes_read * 8 < size, "the list's preview read {} of the transcript's {size} bytes: a bounded tail, not the file", tail.bytes_read);
        let whole = std::time::Instant::now();
        let parsed = crate::sessions::session_messages_read(&f.store, &f.store.session(huge).unwrap().unwrap()).await;
        let scan = whole.elapsed();
        let rows = parsed.unwrap_or_default();
        assert!(rows.last().is_some_and(|row| row.is_transcript_note()), "the fixture's middle line is reported and the rest is read: {} rows", rows.len());

        assert!(took * 4 < scan, "ten sessions with one long conversation are a list, not a scan: the list took {took:?}, one whole-file read of the huge transcript alone takes {scan:?}");
        assert!(took < Duration::from_secs(1), "the list of ten took {took:?}");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_agent_runtimes_synchronous_store_calls_run_off_the_runtime_thread() {
        let f = round_fixture("api-store-off-thread-agent");
        a_bot_session(&f.store, "demo", "nightwatch", "261209-b0tA");
        let (store, data_dir, task) = (f.store.clone(), f.d.clone(), f.task.clone());
        let calls = tokio::spawn(async move {
            store.reset_runtime_thread_calls();
            every_session_store_call(&store, &data_dir, &task);
            store.runtime_thread_calls()
        })
        .await
        .unwrap();
        assert_eq!(calls, 0, "every store query of the agent's sync trait ran on the blocking pool");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_sent_file_is_listed_with_who_sent_it_its_note_and_its_path_and_its_bytes_are_served() {
        let f = round_fixture("api-session-sent-file");
        let id = "261222-5enT";
        let data_dir = f.d.join("home");
        let path = write_a_transcript(&data_dir, f.repo.parent().unwrap(), id, 2, "the last answer", false).await;
        a_chat_session_at(&f, id, &path);
        let dir = crate::attachments::session_dir(&data_dir, "chat", "demo", id);
        std::fs::create_dir_all(&dir).unwrap();
        let stored = dir.join("261222-5enT-f1.3mf");
        std::fs::write(&stored, b"three-mf-bytes").unwrap();
        f.store
            .insert_session_attachment(&crate::store::AttachmentRow {
                id: "261222-5enT-f1".into(),
                session_id: id.into(),
                name: "Widget Part.3mf".into(),
                media_type: "model/3mf".into(),
                bytes: 14,
                created_at: crate::store::now(),
                from: crate::attachments::ASSISTANT.to_owned(),
                note: Some("the lid".into()),
                source: Some("/work/repo/out/widget.3mf".into()),
            })
            .unwrap();
        let state = a_quiet_api_state(&f.d, f.store.clone()).await;

        let shown = response_json(get_session(State(state.clone()), AxumPath(id.to_owned()), Query(SessionPageQuery::default())).await).await;
        let listed = &shown["attachments"].as_array().unwrap()[0];
        assert_eq!((listed["from"].clone(), listed["note"].clone(), listed["bytes"].clone()), (json!("assistant"), json!("the lid"), json!(14)), "{listed}");
        assert_eq!(listed["path"], json!(stored.to_string_lossy()), "the row names the stored copy, so the front-end can open it");

        let served = get_attachment(State(state.clone()), AxumPath((id.to_owned(), "261222-5enT-f1".to_owned()))).await;
        assert_eq!(served.status(), StatusCode::OK, "the copy's bytes are served");
        let served = response_json(served).await;
        assert_eq!(served["media_type"], json!("model/3mf"));
        assert_eq!(base64::Engine::decode(&base64::engine::general_purpose::STANDARD, served["data"].as_str().unwrap()).unwrap(), b"three-mf-bytes".to_vec(), "the bytes come from the session attachment directory");
        assert_eq!(served["path"], json!(stored.to_string_lossy()));

        let other = get_attachment(State(state.clone()), AxumPath(("261205-0thE".to_owned(), "261222-5enT-f1".to_owned()))).await;
        assert_eq!(other.status(), StatusCode::NOT_FOUND, "an attachment is read only through its own session");
        let missing = get_attachment(State(state.clone()), AxumPath((id.to_owned(), "261222-n0nE".to_owned()))).await;
        assert_eq!(missing.status(), StatusCode::NOT_FOUND, "a row that is not there is not found");
        std::fs::remove_file(&stored).unwrap();
        let gone = get_attachment(State(state.clone()), AxumPath((id.to_owned(), "261222-5enT-f1".to_owned()))).await;
        assert_eq!(gone.status(), StatusCode::NOT_FOUND, "a row whose copy is gone says so rather than failing");
        let _ = std::fs::remove_dir_all(&f.d);
    }
