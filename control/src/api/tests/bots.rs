    use super::*;

    #[test]
    fn the_session_attachment_view_carries_the_id_name_type_and_size() {
        let rows = vec![crate::store::AttachmentRow {
            id: "251201-aaaa".into(),
            session_id: "251201-aB3d".into(),
            name: "paste.png".into(),
            media_type: "image/png".into(),
            bytes: 9287,
            created_at: "2026-12-01T04:00:00Z".into(),
            from: crate::attachments::PERSON.to_owned(),
            note: None,
            source: None,
        }];
        let v = attachments_view(&rows, std::path::Path::new("/data"), "bot", "demo", "251201-aB3d");
        assert_eq!(v, json!([{"id": "251201-aaaa", "name": "paste.png", "media_type": "image/png", "bytes": 9287, "from": "person", "note": null, "source": null, "path": "/data/sessions/chat/demo/2025/12/251201-aB3d/attachments/251201-aaaa.png"}]));
    }

    #[test]
    fn the_task_view_prints_the_model_its_rounds_ran_on_and_every_move_of_the_chain() {
        let first = row(1, "agent", Some("failed"), json!({
            "status": "failed", "model": "glm-5.4", "model_route": "glm-5.4", "declared_model": "glm-5.4",
            "cause": "infrastructure", "quota": true, "reset_at": "2030-01-02 03:04:05",
        }));
        let second = row(2, "agent", Some("done"), json!({
            "status": "done", "model": "deepseek-v4-flash", "model_route": "deepseek-v4-flash", "declared_model": "glm-5.4",
            "switch": {"role": "developer", "round": 2, "after": 1, "from": "glm-5.4", "to": "deepseek-v4-flash", "cause": "provider_quota", "reset_at": "2030-01-02 03:04:05"},
        }));
        let decl = declaration(&format!("{DECLARATION}\n[roles.developer]\nagent = \"pi\"\nmodel = \"glm-5.4\"\nfallback = [\"deepseek-v4-flash\"]\npermission = \"workspace-write\"\n"));
        let v = row_view(&task_row("261207-view"), "running", None, None, &[first, second], Some(&decl), None, None, false).view;
        let m = &v[MODEL_CHAIN_KEY];
        assert_eq!(m["used"], "deepseek-v4-flash", "the model the last round actually ran on");
        assert_eq!(m["declared"], "glm-5.4");
        assert_eq!(m["chain"], json!(["glm-5.4", "deepseek-v4-flash"]), "the role's chain, the declared model first");
        assert_eq!(m["switches"][0]["from"], "glm-5.4");
        assert_eq!(m["switches"][0]["to"], "deepseek-v4-flash");
        assert_eq!(m["switches"][0]["cause"], "provider_quota");
        assert_eq!(m["switches"][0]["reset_at"], "2030-01-02 03:04:05");
        let none = row_view(&task_row("261207-none"), "running", None, None, &[], None, None, None, false).view;
        assert!(none[MODEL_CHAIN_KEY]["switches"].as_array().unwrap().is_empty(), "a task with no rounds has no move to print");
    }

    #[test]
    fn a_task_detail_is_what_the_front_end_reads_model_is_a_string_and_the_chain_has_a_name_of_its_own() {
        let first = row(1, "agent", Some("failed"), json!({
            "status": "failed", "model": "glm-5.4", "model_route": "glm-5.4", "declared_model": "glm-5.4",
            "cause": "infrastructure", "quota": true, "reset_at": "2030-01-02 03:04:05",
        }));
        let second = row(2, "agent", Some("done"), json!({
            "status": "done", "model": "deepseek-v4-flash", "model_route": "deepseek-v4-flash", "declared_model": "glm-5.4",
            "switch": {"role": "developer", "round": 2, "after": 1, "from": "glm-5.4", "to": "deepseek-v4-flash", "cause": "provider_quota", "reset_at": "2030-01-02 03:04:05"},
        }));
        let v = row_view(&task_row("261207-wire"), "running", None, None, &[first, second], None, None, None, false).view;
        assert!(v.get("model").is_none(), "a task detail's `model` is the string the front-end reads (`sandbar_ui_core::model::TaskDetail`); the chain is not that field: {v}");
        let detail: sandbar_ui_core::model::TaskDetail = serde_json::from_value(v.clone()).unwrap_or_else(|e| panic!("the front-end reads this answer into TaskDetail and a map on `model` is a hard type error: {e}: {v}"));
        assert_eq!(detail.task.id, "261207-wire");
        assert_eq!(detail.model, None, "the server sends no string model here yet; the front-end falls back to the round's own rows");
        assert!(v[MODEL_CHAIN_KEY].is_object(), "the chain travels under its own key: {v}");
        assert_eq!(v[MODEL_CHAIN_KEY]["used"], "deepseek-v4-flash");
        let empty: sandbar_ui_core::model::TaskDetail = serde_json::from_value(row_view(&task_row("261207-empty"), "running", None, None, &[], None, None, None, false).view).expect("a task with no rounds reads too");
        assert_eq!(empty.task.id, "261207-empty");
    }

    #[test]
    fn models_available_is_a_list_of_id_and_vision_entries() {
        let catalog = vec![
            crate::gateway::ModelInfo { id: "deepseek-flash".into(), vision: true, context_window: None, max_output_tokens: None, thinking_format: None, reasoning_efforts: None, exhausted_until: None, exhausted_reset_at: None },
            crate::gateway::ModelInfo { id: "deepseek-v4-pro".into(), vision: false, context_window: None, max_output_tokens: None, thinking_format: None, reasoning_efforts: None, exhausted_until: None, exhausted_reset_at: None },
        ];
        assert_eq!(model_ids(&catalog), vec!["deepseek-flash", "deepseek-v4-pro"]);
        assert_eq!(models_available(&catalog), json!([
            {"id": "deepseek-flash", "vision": true},
            {"id": "deepseek-v4-pro", "vision": false},
        ]));
    }

    #[test]
    fn a_bot_session_opens_its_own_task_and_a_chat_session_opens_one_for_itself() {
        let mut bot = crate::store::SessionRow {
            id: "251130-b0t1".into(), project: "p".into(), role: "bot".into(), title: "nightwatch (p)".into(),
            model: "m".into(), thinking: "medium".into(), permission: "workspace-write".into(),
            created_at: crate::store::now(), ended_at: None, agent_session: None, gateway_token_id: None,
            kind: "bot".into(), path: None, bot_name: Some("nightwatch".into()), bot_goal: Some("watch".into()), api_token_hash: None,
        history_window: None,
        history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None,
        };
        assert_eq!(session_task_identity(&bot), ("nightwatch".to_owned(), Some("nightwatch".to_owned())), "created_by is the bot's name, not session:<id>");
        bot.kind = "chat".into();
        bot.bot_name = None;
        assert_eq!(session_task_identity(&bot), ("session:251130-b0t1".to_owned(), None), "a person's task has owner NULL");
    }

    #[test]
    fn a_second_bot_of_the_same_name_is_refused_by_name() {
        let d = crate::test_dir("api-bot-duplicate");
        let store = Store::open(&d).unwrap();
        assert!(bot_name_refusal(&store, "p", "nightwatch").is_none());
        let row = crate::store::SessionRow {
            id: "251130-b0t1".into(), project: "p".into(), role: "bot".into(), title: "nightwatch (p)".into(),
            model: "m".into(), thinking: "medium".into(), permission: "workspace-write".into(),
            created_at: crate::store::now(), ended_at: None, agent_session: None, gateway_token_id: None,
            kind: "bot".into(), path: None, bot_name: Some("nightwatch".into()), bot_goal: Some("watch".into()), api_token_hash: None,
        history_window: None,
        history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None,
        };
        store.insert_session(&row).unwrap();
        let refused = bot_name_refusal(&store, "p", "nightwatch").expect("the second bot is refused");
        assert_eq!(refused.code, "bot-name-taken");
        assert!(refused.message.contains("nightwatch") && refused.message.contains("already exists"), "{}", refused.message);
        assert!(bot_name_refusal(&store, "other", "nightwatch").is_none(), "another project's bot may share the name");
    }

    #[tokio::test]
    async fn a_bot_is_created_only_with_the_project_s_bot_role() {
        let f = round_fixture("api-bot-role");
        let ws = f.repo.parent().unwrap().to_path_buf();
        let mut loaded = crate::project::load_workspace(&ws).unwrap();
        loaded.project.roles = json!({
            "developer": {"agent": "pi", "model": "m", "permission": "workspace-write"},
            "reviewer": {"agent": "pi", "model": "m", "permission": "read-only"},
            "assistant": {"agent": "pi", "model": "m", "permission": "workspace-write"},
            "bot": {"agent": "pi", "model": "m", "permission": "workspace-write"},
            "nightwatch": {"agent": "pi", "model": "m", "permission": "workspace-write"},
            "custom": {"agent": "pi", "model": "m", "permission": "workspace-write"},
        });

        let view = project_view(&loaded);
        assert_eq!(view["bot_role"], "bot", "absent [sessions] bot_role is the built-in bot role");
        assert_eq!(view["bot_role_source"], "built-in");

        for (role, what) in [
            ("developer", "a task's implementer"),
            ("reviewer", "a task's reviewer"),
            ("assistant", "a person's chat"),
            ("custom", "not a bot's role"),
        ] {
            let r = match new_bot(&f.store, &loaded, "heron", None, Some(role), None) {
                Ok(_) => panic!("role {role} is not the bot role"),
                Err(r) => r,
            };
            assert_eq!(r.status(), StatusCode::BAD_REQUEST);
            let refused = response_json(r).await;
            assert_eq!(refused["error"], "bot-refused");
            let message = refused["message"].as_str().unwrap_or("");
            assert!(message.contains(role), "the refusal names the role: {message}");
            assert!(message.contains(what), "the refusal says what the role is for: {message}");
            assert!(message.contains("decides, opens, signs and lands"), "the refusal says what a bot's role is for: {message}");
            assert!(message.contains("bot"), "the refusal names the project's bot role: {message}");
        }

        let made = new_bot(&f.store, &loaded, "heron", None, Some("bot"), None).ok().expect("the built-in bot role is accepted");
        assert_eq!(made["role"], "bot");
        let made_without_role = new_bot(&f.store, &loaded, "tern", None, None, None).ok().expect("the role defaults to the project's bot role");
        assert_eq!(made_without_role["role"], "bot");

        loaded.project.sessions = Some(crate::project::SessionsDef { role: None, bot_role: Some("nightwatch".into()), permission: None });
        let view = project_view(&loaded);
        assert_eq!(view["bot_role"], "nightwatch", "the project's declaration names its bot role");
        assert_eq!(view["bot_role_source"], loaded.file);
        let made = new_bot(&f.store, &loaded, "plover", None, Some("nightwatch"), None).ok().expect("the project's own bot role is accepted");
        assert_eq!(made["role"], "nightwatch");
        assert_eq!(new_bot(&f.store, &loaded, "egret", None, None, None).ok().expect("the role defaults to the declared bot role")["role"], "nightwatch");
        let r = match new_bot(&f.store, &loaded, "egret", None, Some("bot"), None) {
            Ok(_) => panic!("bot is not this project's bot role"),
            Err(r) => r,
        };
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        let refused = response_json(r).await;
        assert!(refused["message"].as_str().unwrap_or("").contains("nightwatch"), "the refusal names the declared bot role: {refused}");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[test]
    fn an_existing_bot_keeps_the_row_the_bot_list_returns() {
        let d = crate::test_dir("api-bot-view-unchanged");
        let store = Store::open(&d).unwrap();
        let row = crate::store::SessionRow {
            id: "251130-b0t1".into(), project: "p".into(), role: "developer".into(), title: "nightwatch (p)".into(),
            model: "m".into(), thinking: "medium".into(), permission: "workspace-write".into(),
            created_at: crate::store::now(), ended_at: None, agent_session: None, gateway_token_id: None,
            kind: "bot".into(), path: None, bot_name: Some("nightwatch".into()), bot_goal: Some("watch".into()), api_token_hash: None,
            history_window: None, history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None,
        };
        store.insert_session(&row).unwrap();
        assert_eq!(bot_view(&store, &row), json!({
            "id": "251130-b0t1",
            "name": "nightwatch",
            "project": "p",
            "delivery_mode": "off",
            "role": "developer",
            "model": "m",
            "goal": "watch",
            "kind": "bot",
            "ended": false,
            "open": true,
            "tasks_owned": 0,
            "handover": null,
        }), "an existing bot's role is printed as stored, whatever a new bot may be created as; a bot that was never reopened shows no hand-over");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_project_with_no_roles_creates_a_bot_with_the_builtin_bot_role_and_prompt() {
        let d = crate::test_dir("api-bot-builtin-role");
        let store = Store::open(&d).unwrap();
        let loaded = declaration(DECLARATION);
        assert!(loaded.project.roles.as_object().is_none_or(|roles| roles.is_empty()));
        let v = new_bot(&store, &loaded, "nightwatch", None, Some("bot"), Some("deepseek-v4-flash")).ok().expect("a project with no roles still makes a bot");
        assert_eq!((v["role"].as_str(), v["model"].as_str()), (Some("bot"), Some("deepseek-v4-flash")));
        let row = store.bot_by_name("demo", "nightwatch").unwrap().unwrap();
        assert_eq!((row.role.as_str(), row.model.as_str()), ("bot", "deepseek-v4-flash"));
        let role = crate::roles::resolve_role(&loaded, "bot").unwrap();
        assert_eq!(role.prompt.as_deref(), Some(crate::roles::DEFAULT_BOT_PROMPT));
        let view = project_view(&loaded);
        assert_eq!(view["roles"]["bot"]["builtin"], true);
        assert_eq!(view["roles"]["bot"]["agent"], "pi");
        assert_eq!(view["roles"]["bot"]["permission"], "workspace-write");
        assert!(view["roles"]["bot"].get("declared_in").is_none());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_partial_bot_role_keeps_the_builtin_prompt_and_takes_the_declared_model() {
        let d = crate::test_dir("api-bot-builtin-role-model");
        let store = Store::open(&d).unwrap();
        let text = format!("{DECLARATION}\n[roles.bot]\nmodel = \"role-model\"\n");
        let loaded = declaration(&text);
        let v = new_bot(&store, &loaded, "nightwatch", None, Some("bot"), None).ok().expect("the declared model is enough");
        assert_eq!((v["role"].as_str(), v["model"].as_str()), (Some("bot"), Some("role-model")));
        let role = crate::roles::resolve_role(&loaded, "bot").unwrap();
        assert_eq!(role.prompt.as_deref(), Some(crate::roles::DEFAULT_BOT_PROMPT));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_post_bot_without_a_role_means_bot() {
        let b: PostBot = serde_json::from_value(json!({"project": "demo", "name": "nightwatch"})).unwrap();
        assert_eq!(b.role, None, "the caller may leave the role out; the project's bot role fills it");
        let b: PostBot = serde_json::from_value(json!({"project": "demo", "name": "nightwatch", "role": "developer"})).unwrap();
        assert_eq!(b.role.as_deref(), Some("developer"));
        let b: PostBot = serde_json::from_value(json!({"project": "demo", "name": "nightwatch", "goal": "one line"})).unwrap();
        assert_eq!(b.goal.as_deref(), Some("one line"));
        let b: PostBot = serde_json::from_value(json!({"project": "demo", "name": "nightwatch", "goal": "one line", "no_events": true})).unwrap();
        assert_eq!((b.goal.as_deref(), b.name.as_str()), (Some("one line"), "nightwatch"), "a field the create no longer knows is ignored, not refused: the bot is made and its tasks wake it");
        assert_eq!(default_bot_role(), "bot");
    }

    #[tokio::test]
    async fn a_bot_may_start_without_a_goal_and_a_person_sets_or_clears_it() {
        let f = round_fixture("api-bot-goal");
        let ws = f.repo.parent().unwrap().to_path_buf();
        let mut loaded = crate::project::load_workspace(&ws).unwrap();
        loaded.project.roles = json!({"bot": {"agent": "pi", "model": "m", "permission": "workspace-write"}});
        let data_dir = f.ctx.data_dir.clone();
        let events = EventLog::new();

        for (name, goal, want) in [
            ("heron", None, None),
            ("tern", Some(""), None),
            ("plover", Some("   "), None),
            ("egret", Some("  daily: the suite green  "), Some("daily: the suite green")),
        ] {
            let v = new_bot(&f.store, &loaded, name, goal, Some("bot"), None).ok().unwrap_or_else(|| panic!("a bot with {goal:?} is made"));
            assert_eq!(v["name"], name);
            match want {
                Some(want) => assert_eq!(v["goal"], want, "a goal given is stored trimmed"),
                None => assert!(v["goal"].is_null(), "a bot with no goal says so, not an empty line: {v}"),
            }
            assert_eq!(f.store.blocking().bot_by_name("demo", name).await.unwrap().unwrap().bot_goal.as_deref(), want, "the row stores it, NULL when there is none");
        }

        let v = change_goal(&f.store, &data_dir, &events, "heron", Some("demo"), "  watch the fault suite  ", "host").await.ok().expect("a person sets a goal");
        let bot = f.store.blocking().bot_by_name("demo", "heron").await.unwrap().unwrap();
        assert_eq!(v, json!({"name": "heron", "session": bot.id, "goal": "watch the fault suite"}), "the line, trimmed, in the answer");
        assert_eq!(bot.bot_goal.as_deref(), Some("watch the fault suite"));
        let messages = crate::sessions::session_messages_read(&f.store, &f.store.blocking().bot_by_name("demo", "heron").await.unwrap().unwrap()).await.unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!((messages[0].role.as_str(), messages[0].text.as_str()), ("system", "goal set by host: watch the fault suite"));
        let goal_events: Vec<_> = events.after(0).into_iter().filter(|e| e.kind == "session" && e.task == bot.id).collect();
        assert_eq!(goal_events.len(), 1, "the change is on the event stream, so an open reader follows without a reload");
        assert_eq!(goal_events[0].change, json!({"state": "goal", "goal": "watch the fault suite", "by": "host"}));

        let r = match change_goal(&f.store, &data_dir, &events, "heron", None, "its own idea", "heron").await {
            Ok(_) => panic!("a bot may not change its own goal"),
            Err(r) => r,
        };
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        let refused = response_json(r).await;
        assert_eq!(refused["error"], "goal-refused");
        assert!(refused["message"].as_str().unwrap_or("").contains("heron cannot change its own goal"), "the rule is named: {refused}");
        assert_eq!(f.store.blocking().bot_by_name("demo", "heron").await.unwrap().unwrap().bot_goal.as_deref(), Some("watch the fault suite"), "the refused change changed nothing");
        assert_eq!(crate::sessions::session_messages_read(&f.store, &f.store.blocking().bot_by_name("demo", "heron").await.unwrap().unwrap()).await.unwrap().len(), 1, "a refusal writes no line");
        assert_eq!(events.after(0).len(), 1, "…and no event");

        let v = change_goal(&f.store, &data_dir, &events, "heron", Some("demo"), "   ", "host").await.ok().expect("a person clears a goal");
        assert!(v["goal"].is_null());
        assert_eq!(f.store.blocking().bot_by_name("demo", "heron").await.unwrap().unwrap().bot_goal, None);
        let messages = crate::sessions::session_messages_read(&f.store, &f.store.blocking().bot_by_name("demo", "heron").await.unwrap().unwrap()).await.unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!((messages[1].role.as_str(), messages[1].text.as_str()), ("system", "goal cleared by host"));
        let cleared = events.after(0).pop().expect("the clear is on the stream");
        assert_eq!(cleared.change, json!({"state": "goal", "goal": null, "by": "host"}), "clearing is a goal event with no line");

        let r = match change_goal(&f.store, &data_dir, &events, "ghost", Some("demo"), "x", "host").await {
            Ok(_) => panic!("an unknown bot is refused"),
            Err(r) => r,
        };
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        assert_eq!(response_json(r).await["error"], "bot-not-found");
        a_bot_session(&f.store, "other", "heron", "261205-oThR");
        let r = match change_goal(&f.store, &data_dir, &events, "heron", None, "x", "host").await {
            Ok(_) => panic!("a name in two projects is refused"),
            Err(r) => r,
        };
        assert_eq!(r.status(), StatusCode::CONFLICT);
        assert_eq!(response_json(r).await["error"], "bot-name-ambiguous");
        let v = change_goal(&f.store, &data_dir, &events, "heron", Some("demo"), "watch", "host").await.ok().expect("a project names one bot");
        assert_eq!((v["goal"].as_str(), f.store.blocking().bot_by_name("demo", "heron").await.unwrap().unwrap().bot_goal.as_deref()), (Some("watch"), Some("watch")));

        let blocked = f.d.join("not-a-directory");
        std::fs::write(&blocked, "a file where the transcript's directory would go").unwrap();
        let v = change_goal(&f.store, &blocked, &events, "tern", Some("demo"), "one line", "host").await.ok().expect("the goal is stored even when the line cannot be written");
        assert_eq!(v["goal"], "one line");
        let errors = v["session_notice_errors"].as_array().cloned().unwrap_or_default();
        assert!(!errors.is_empty(), "the line that could not be written is reported: {v}");
        assert_eq!(f.store.blocking().bot_by_name("demo", "tern").await.unwrap().unwrap().bot_goal.as_deref(), Some("one line"));
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[test]
    fn a_bot_is_created_with_only_the_default_task_subscriptions_whether_or_not_it_has_a_goal() {
        let d = crate::test_dir("api-bot-default-task-subscriptions");
        let store = Store::open(&d).unwrap();
        let loaded = declaration(&format!("{DECLARATION}\n[bots]\nmax_subscriptions = 2\n"));
        for (name, goal) in [("nightwatch", Some("daily: the suite green")), ("tern", None)] {
            let v = new_bot(&store, &loaded, name, goal, None, Some("deepseek-v4-flash")).ok().unwrap_or_else(|| panic!("{name} is made"));
            let session = v["id"].as_str().unwrap();
            assert!(v.get("subscriptions").is_none() && v.get("not_created").is_none(), "the reply names no subscription creation call: {v}");
            let mut events: Vec<String> = store
                .subscriptions_of(session)
                .unwrap()
                .into_iter()
                .filter(|s| s.active)
                .map(|s| {
                    assert_eq!(s.condition["owned_only"], true);
                    s.condition["event"].as_str().unwrap().to_owned()
                })
                .collect();
            events.sort();
            assert_eq!(events, vec!["landed".to_owned(), "verification_red".to_owned()], "{name} gets its default task notifications");
            assert_eq!(v["goal"].as_str(), goal, "the goal is the bot's, as given");
        }
        let again = new_bot(&store, &loaded, "nightwatch", Some("daily: green"), None, None);
        assert!(again.is_err(), "the same name is refused");
        assert_eq!(store.subscriptions_of(&store.bot_by_name("demo", "nightwatch").unwrap().unwrap().id).unwrap().len(), 2, "a refused second create adds nothing");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn a_note_is_appended_with_its_actor_and_refused_by_name_when_blank_closed_or_another_bots() {
        let d = crate::test_dir("api-notes");
        let store = Store::open(&d.join("home")).unwrap();
        for (id, owner, close) in [("261208-n0te", None, None), ("261208-ownT", Some("nightwatch"), None), ("261208-othR", Some("watcher"), None), ("261208-clsd", None, Some("completed"))] {
            let mut t = task_row(id);
            t.owner = owner.map(str::to_owned);
            t.close_state = close.map(str::to_owned);
            store.blocking().insert_task(&t).await.unwrap();
        }
        a_bot_session(&store, "demo", "nightwatch", "261208-b0t1");
        a_bot_session(&store, "demo", "watcher", "261208-b0t2");
        let state = a_quiet_api_state(&d, store).await;
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let post = |id: &'static str, actor: Option<&'static str>, text: &'static str| {
            let http = http.clone();
            let base = base.clone();
            async move {
                let mut r = http.post(format!("{base}/v1/tasks/{id}/notes")).json(&json!({"text": text}));
                if let Some(actor) = actor {
                    r = r.header("x-sandbar-actor", actor);
                }
                r.send().await.unwrap()
            }
        };
        let first = post("261208-n0te", None, "  Please also cover the empty case.  ").await;
        assert_eq!(first.status(), reqwest::StatusCode::OK);
        let first: Value = first.json().await.unwrap();
        assert_eq!((first["note"]["actor"].as_str(), first["note"]["text"].as_str()), (Some("host"), Some("Please also cover the empty case.")));
        assert!(first["note"]["at"].as_str().is_some_and(|at| !at.is_empty()));
        assert!(first["notice"].as_str().unwrap_or("").contains("takes effect from the next round"), "{first}");
        let second = post("261208-ownT", Some("nightwatch"), "A bot signs its own task.").await;
        assert_eq!(second.status(), reqwest::StatusCode::OK);
        let second: Value = second.json().await.unwrap();
        assert_eq!(second["note"]["actor"], json!("nightwatch"));
        let shown = http.get(format!("{base}/v1/tasks/261208-ownT")).send().await.unwrap();
        assert_eq!(shown.status(), reqwest::StatusCode::OK);
        let shown: Value = shown.json().await.unwrap();
        assert_eq!(shown["notes"].as_array().unwrap().iter().map(|n| (n["actor"].as_str().unwrap(), n["text"].as_str().unwrap())).collect::<Vec<_>>(), vec![("nightwatch", "A bot signs its own task.")]);
        let other = post("261208-ownT", Some("watcher"), "Not mine.").await;
        assert_eq!(other.status(), reqwest::StatusCode::FORBIDDEN);
        let other: Value = other.json().await.unwrap();
        assert_eq!(other["error"], json!("task-owned-by-another-bot"));
        assert!(other["message"].as_str().unwrap_or("").contains("task 261208-ownT is owned by bot nightwatch; watcher may not note it"), "{other}");
        let person = post("261208-othR", None, "A person may note any task.").await;
        assert_eq!(person.status(), reqwest::StatusCode::OK, "a person notes another bot's task");
        let blank = post("261208-n0te", None, "   ").await;
        assert_eq!(blank.status(), reqwest::StatusCode::BAD_REQUEST);
        let blank: Value = blank.json().await.unwrap();
        assert_eq!(blank["error"], json!("note-blank"));
        assert!(blank["message"].as_str().unwrap_or("").contains("blank note"), "{blank}");
        let closed = post("261208-clsd", None, "Too late.").await;
        assert_eq!(closed.status(), reqwest::StatusCode::CONFLICT);
        let closed: Value = closed.json().await.unwrap();
        assert_eq!(closed["error"], json!("task-closed"));
        assert!(closed["message"].as_str().unwrap_or("").contains("is closed"), "{closed}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn the_bot_budget_routes_are_gone_and_answer_404_while_the_bot_routes_beside_them_still_answer() {
        let d = crate::test_dir("api-bot-budget-gone");
        let store = Store::open(&d.join("home")).unwrap();
        a_bot_session(&store, "p", "nightwatch", "261206-b0A9");
        let no_temporal = temporalio_client::callback_based::CallbackBasedGrpcService {
            callback: Arc::new(|_req| {
                Box::pin(async {
                    Err(temporalio_client::tonic::Status::unimplemented(
                        "Method temporal.api.workflowservice.v1.WorkflowService/GetSystemInfo is unimplemented",
                    ))
                })
            }),
        };
        let connection = temporalio_client::Connection::connect(
            temporalio_client::ConnectionOptions::new(url::Url::parse("http://127.0.0.1:1").unwrap())
                .service_override(no_temporal)
                .dns_load_balancing(None)
                .build(),
        )
        .await
        .unwrap();
        let state = Arc::new(ApiState {
            store: store.reopen().unwrap(),
            events: EventLog::new(),
            temporal: temporalio_client::Client::new(connection, temporalio_client::ClientOptions::new("default").build()).unwrap(),
            gateway_ok: Default::default(),
            version: crate::version(),
            build: "test",
            gateway_proxy: String::new(),
            decided: Default::default(),
            running: Default::default(),
            gateway: crate::gateway::Gateway::new("http://127.0.0.1:1"),
            data_dir: d.join("home"),
            work_cache: Default::default(),
            guide: sandbar_agent::guide::Guide::at(d.join("no-guide")),
        });
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let shown = http.get(format!("{base}/v1/bots/nightwatch")).send().await.unwrap();
        assert_eq!(shown.status(), reqwest::StatusCode::OK, "the bot exists, so the 404 below is the missing route and not a missing bot");
        let raised = http.post(format!("{base}/v1/bots/nightwatch/budget")).json(&json!({"tokens": 50_000_000, "by": "host"})).send().await.unwrap();
        assert_eq!(raised.status(), reqwest::StatusCode::NOT_FOUND, "POST /v1/bots/{{name}}/budget is gone");
        let read = http.get(format!("{base}/v1/bots/nightwatch/budget")).send().await.unwrap();
        assert_eq!(read.status(), reqwest::StatusCode::NOT_FOUND, "GET /v1/bots/{{name}}/budget is gone");
        let body = read.text().await.unwrap();
        assert!(!body.contains("budget"), "the 404 is the router's own, not a refusal of the call in disguise: {body:?}");
        let goal = http.post(format!("{base}/v1/bots/nightwatch/goal")).json(&json!({"goal": "watch the suite", "by": "host"})).send().await.unwrap();
        assert_eq!(goal.status(), reqwest::StatusCode::OK, "the goal route beside it answers");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_bot_tasks_worktree_starts_from_the_project_branch_and_lands_on_bot_slash_name() {
        let d = crate::test_dir("api-bot-worktree");
        let ws = d.join("ws");
        let repo_dir = ws.join("app");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let g = |args: &[&str]| crate::project::git(&repo_dir, args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        std::fs::write(repo_dir.join("f"), "one").unwrap();
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
        let main = g(&["rev-parse", "HEAD"]);
        let loaded = LoadedProject {
            name: "demo".into(), workspace: ws.to_string_lossy().into_owned(), file: String::new(),
            repo: "app".into(), commit: main.clone(), branch: "main".into(), file_text: String::new(), declaration: String::new(), overrides: Vec::new(),
            project: crate::project::ProjectFile {
                version: 1, name: "demo".into(),
                repositories: vec![crate::project::Repository { id: "app".into(), branch: "main".into(), mode: "fast-forward".into() }],
                workflows: BTreeMap::new(), verifications: Vec::new(), roles: json!({}), sessions: None,
                bots: None,
                knowledges: Vec::new(), history_as_knowledge: None,
            },
            origins: BTreeMap::new(),
            origin_files: BTreeMap::new(),
        };
        let runs = ws.join(".sandbar/runs");
        let (made, _) = create_worktrees(&loaded, &ws, &runs, "261204-b0tT", Some("nightwatch"), &loaded.project.repositories, None).unwrap();
        assert_eq!(made[0].branch, "bot/nightwatch", "the target branch is the bot's");
        let wt = PathBuf::from(&made[0].worktree);
        assert_eq!(g(&["rev-parse", "refs/heads/main"]), main, "creating the task's worktree does not move main");
        assert!(!crate::activities::rebase::branch_exists(&wt, "bot/nightwatch").unwrap(), "the bot branch is made later, after the rebase");
    }

    #[test]
    fn the_actor_comes_from_the_as_header_and_defaults_to_host() {
        let mut h = HeaderMap::new();
        assert_eq!(actor_from_headers(&h), "host", "no --as is a person");
        h.insert("x-sandbar-actor", "host".parse().unwrap());
        assert_eq!(actor_from_headers(&h), "host");
        h.insert("x-sandbar-actor", "nightwatch".parse().unwrap());
        assert_eq!(actor_from_headers(&h), "nightwatch", "a bot signs as itself");
        h.insert("x-sandbar-actor", "  ".parse().unwrap());
        assert_eq!(actor_from_headers(&h), "host", "a blank claim is a person, never a nameless bot");
    }

    #[test]
    fn a_bot_may_act_only_on_its_own_task_and_on_a_merge_ticket_only_its_owner_keeps_it() {
        for action in ["approve", "reject", "cancel", "stop", "reopen"] {
            assert!(authority_refusal("nightwatch", Some("nightwatch"), false, "261204-abCD", action).is_none(), "its own task: {action}");
            let other = authority_refusal("watcher", Some("nightwatch"), false, "261204-abCD", action).expect("another bot's task is refused");
            assert_eq!(other.code, "task-owned-by-another-bot");
            assert!(other.message.contains("owned by bot nightwatch") && other.message.contains("watcher may not"), "{}", other.message);
            let unowned = authority_refusal("watcher", None, false, "261204-abCD", action).expect("a person's task is refused");
            assert_eq!(unowned.code, "task-owned-by-nobody");
            assert!(unowned.message.contains("owned by nobody"), "{}", unowned.message);
            let merge = authority_refusal("nightwatch", Some("nightwatch"), true, "261204-mErG", action).expect("a merge ticket is never a bot's to decide, not even the one it keeps");
            assert_eq!(merge.code, "merge-ticket-needs-a-person");
            if action == "approve" {
                assert!(merge.message.contains("a merge ticket is approved by a person, not a bot"), "{}", merge.message);
            }
            if action == "reject" {
                assert!(merge.message.contains("a merge ticket is rejected by a person, not a bot"), "{}", merge.message);
            }
            assert!(merge.message.contains(&format!("bot nightwatch may not {action}")), "the action is named: {}", merge.message);
            assert!(merge.message.contains("what a bot has on the merge ticket it keeps is `continue`"), "the refusal says which action the bot does have: {}", merge.message);
            for owner in [Some("nightwatch"), Some("watcher"), None] {
                let refused = authority_refusal("nightwatch", owner, true, "261204-mErG", action).expect("whoever keeps the merge ticket, no bot decides it");
                assert_eq!((refused.status, refused.code), (StatusCode::FORBIDDEN, "merge-ticket-needs-a-person"), "{action}, owner {owner:?}");
                assert!(authority_refusal("host", owner, true, "261204-abCD", action).is_none(), "a person may act on anything: {action}");
            }
        }
        for keep in ["continue", "hand_over"] {
            assert!(authority_refusal("nightwatch", Some("nightwatch"), true, "261204-mErG", keep).is_none(), "the merge ticket it keeps: {keep}");
            let other = authority_refusal("watcher", Some("nightwatch"), true, "261204-mErG", keep).expect("another bot's merge ticket is refused");
            assert_eq!(other.code, "merge-ticket-owned-by-another-bot");
            assert!(other.message.contains("merge ticket 261204-mErG is owned by bot nightwatch") && other.message.contains(&format!("watcher may not {keep} it")), "{}", other.message);
            let taken = authority_refusal("nightwatch", None, true, "261204-mErG", keep).expect("a merge ticket a bot handed to a person is the person's to keep");
            assert_eq!(taken.code, "merge-ticket-needs-a-person");
            assert!(taken.message.contains("is a person's now") && taken.message.contains(&format!("bot nightwatch may not {keep} it")), "{}", taken.message);
            assert_eq!(authority_refusal("nightwatch", Some("  "), true, "261204-mErG", keep).map(|f| f.code), Some("merge-ticket-needs-a-person"), "a blank owner keeps nothing");
            for owner in [Some("nightwatch"), Some("watcher"), None] {
                assert!(authority_refusal("host", owner, true, "261204-mErG", keep).is_none(), "a person may act on anything: {keep}");
            }
        }
    }

    #[test]
    fn every_mutating_endpoint_reads_the_owner_and_the_merge_workflow_from_the_row() {
        let d = crate::test_dir("api-authority-store");
        let store = Store::open(&d).unwrap();
        let row = |id: &str, owner: Option<&str>, workflow: &str| TaskRow {
            id: id.into(), project: "p".into(), created_by: "host".into(), owner: owner.map(str::to_owned),
            created_at: crate::store::now(), tags: json!([]), title: "t".into(), desc: "d".into(),
            spec_files: json!([]), model_overrides: Value::Null, workflow: workflow.into(), workflow_id: Some("wf".into()),
            worktrees: json!([]), rounds: 0, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        };
        store.insert_task(&row("261204-ownT", Some("nightwatch"), "quickdev")).unwrap();
        store.insert_task(&row("261204-othR", Some("watcher"), "quickdev")).unwrap();
        store.insert_task(&row("261204-pErS", None, "quickdev")).unwrap();
        store.insert_task(&row("261204-mErG", Some("nightwatch"), crate::types::MERGE_WORKFLOW_NAME)).unwrap();
        for action in ["approve", "reject", "cancel", "stop", "reopen"] {
            assert!(authorized_task(&store, "261204-ownT", "nightwatch", action).is_ok(), "its own task: {action}");
            for refused in ["261204-othR", "261204-pErS", "261204-mErG"] {
                let r = authorized_task(&store, refused, "nightwatch", action).unwrap_err();
                assert_eq!(r.status, StatusCode::FORBIDDEN, "{action} on {refused}");
            }
            for id in ["261204-ownT", "261204-othR", "261204-pErS", "261204-mErG"] {
                assert!(authorized_task(&store, id, "host", action).is_ok(), "a person may act on {id}: {action}");
            }
        }
        assert_eq!(authorized_task(&store, "261204-mErG", "host", "approve").unwrap().workflow, "merge");
        store.insert_task(&row("261204-mRgW", Some("watcher"), crate::types::MERGE_WORKFLOW_NAME)).unwrap();
        store.insert_task(&row("261204-mRgP", None, crate::types::MERGE_WORKFLOW_NAME)).unwrap();
        for keep in ["continue", "hand_over"] {
            assert!(authorized_task(&store, "261204-mErG", "nightwatch", keep).is_ok(), "the bot that keeps the merge ticket keeps it: {keep}");
            for (refused, code) in [("261204-mRgW", "merge-ticket-owned-by-another-bot"), ("261204-mRgP", "merge-ticket-needs-a-person"), ("261204-othR", "task-owned-by-another-bot"), ("261204-pErS", "task-owned-by-nobody")] {
                let r = authorized_task(&store, refused, "nightwatch", keep).unwrap_err();
                assert_eq!((r.status, r.code), (StatusCode::FORBIDDEN, code), "{keep} on {refused}");
            }
            for id in ["261204-mErG", "261204-mRgW", "261204-mRgP"] {
                assert!(authorized_task(&store, id, "host", keep).is_ok(), "a person may act on {id}: {keep}");
            }
        }
    }

    #[test]
    fn a_bot_reopens_only_its_own_closed_task_and_a_person_reopens_anything() {
        let d = crate::test_dir("api-reopen-authority");
        let store = Store::open(&d).unwrap();
        let row = |id: &str, owner: Option<&str>, close: Option<&str>, workflow: &str| TaskRow {
            id: id.into(), project: "p".into(), created_by: owner.unwrap_or("host").into(), owner: owner.map(str::to_owned),
            created_at: crate::store::now(), tags: json!(["a"]), title: format!("title {id}"), desc: format!("desc {id}"),
            spec_files: json!(["spec.md"]), model_overrides: json!({}), workflow: workflow.into(), workflow_id: Some("wf".into()),
            worktrees: json!([]), rounds: 2, close_state: close.map(str::to_owned), modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        };
        for t in [
            row("261204-ownT", Some("nightwatch"), Some("canceled"), "quickdev"),
            row("261204-othR", Some("watcher"), Some("canceled"), "quickdev"),
            row("261204-pErS", None, Some("completed"), "quickdev"),
            row("261204-mErG", Some("nightwatch"), Some("completed"), crate::types::MERGE_WORKFLOW_NAME),
            row("261204-oPen", Some("nightwatch"), None, "quickdev"),
        ] {
            store.insert_task(&t).unwrap();
        }

        let (from, new) = reopen_plan(&store, "261204-ownT", "nightwatch").expect("a bot reopens its own closed task");
        assert_eq!(from.close_state.as_deref(), Some("canceled"), "the closed task is left as it is");
        assert_eq!((new.project.as_str(), new.title.as_str(), new.desc.as_str()), ("p", "title 261204-ownT", "desc 261204-ownT"));
        assert_eq!(new.spec_files, vec!["spec.md".to_owned()]);
        assert_eq!(new.tags, vec!["a".to_owned()]);
        assert_eq!(new.workflow.as_deref(), Some("quickdev"));
        assert_eq!((new.created_by.as_str(), new.owner.as_deref()), ("nightwatch", Some("nightwatch")), "a bot's reopen stays its own task, on its own branch");

        let r = reopen_plan(&store, "261204-othR", "nightwatch").unwrap_err();
        assert_eq!((r.status, r.code), (StatusCode::FORBIDDEN, "task-owned-by-another-bot"));
        assert!(r.message.contains("task 261204-othR is owned by bot watcher; nightwatch may not reopen it"), "{}", r.message);

        let r = reopen_plan(&store, "261204-pErS", "nightwatch").unwrap_err();
        assert_eq!((r.status, r.code), (StatusCode::FORBIDDEN, "task-owned-by-nobody"));

        let r = reopen_plan(&store, "261204-mErG", "nightwatch").unwrap_err();
        assert_eq!((r.status, r.code), (StatusCode::FORBIDDEN, "merge-ticket-needs-a-person"));
        let r = reopen_plan(&store, "261204-mErG", "host").unwrap_err();
        assert_eq!(r.code, "merge-ticket-reopened-by-merge-new");
        assert!(r.message.contains("sandbar merge new"), "{}", r.message);

        let r = reopen_plan(&store, "261204-oPen", "nightwatch").unwrap_err();
        assert_eq!((r.status, r.code), (StatusCode::CONFLICT, "task-open"));

        for id in ["261204-ownT", "261204-othR", "261204-pErS"] {
            let (_, new) = reopen_plan(&store, id, "host").unwrap_or_else(|e| panic!("a person may reopen {id}: {}", e.message));
            assert_eq!((new.created_by.as_str(), new.owner.as_deref()), ("host", None), "a person's reopen is their own task: {id}");
        }

        assert_eq!(reopen_plan(&store, "261204-nOnE", "host").unwrap_err().code, "task-not-found");

        record_reopen(&store, "261204-ownT", "nightwatch", "261204-nEwT", Some("canceled")).unwrap();
        let acts = store.activities_of("261204-ownT").unwrap();
        let r = acts.iter().find(|a| a.kind == "reopen").expect("a reopen activity row");
        assert_eq!(r.status.as_deref(), Some("reopened"));
        let result = r.result.clone().unwrap_or(Value::Null);
        assert_eq!(result["actor"], "nightwatch", "the actor is on the row: {result}");
        assert_eq!(result["reopened_as"], "261204-nEwT", "and the task it became: {result}");
        assert_eq!(result["from_close_state"], "canceled");
    }
