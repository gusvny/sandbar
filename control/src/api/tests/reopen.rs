    use super::*;
    use async_trait::async_trait;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Reopening {
        handovers: Arc<Mutex<Vec<(String, String)>>>,
        rounds: Arc<Mutex<Vec<(String, String)>>>,
    }

    #[async_trait]
    impl crate::subscriptions::RoundSink for Reopening {
        async fn is_busy(&self, _session_id: &str) -> bool {
            false
        }
        async fn deliver(&self, _session: &crate::store::SessionRow, _text: String) -> Result<(), String> {
            Err("not a wake".into())
        }
        async fn deliver_wake(&self, session: &crate::store::SessionRow, text: String, _source: Value) -> Result<(), String> {
            self.rounds.lock().unwrap().push((session.id.clone(), text));
            Ok(())
        }
        async fn write_line(&self, _session: &crate::store::SessionRow, _text: String) -> Result<(), String> {
            Ok(())
        }
        async fn hand_over(&self, session: &crate::store::SessionRow, message: &str) -> Result<String, String> {
            self.handovers.lock().unwrap().push((session.id.clone(), message.to_owned()));
            Ok("The suite is green; one task waits for a person.".to_owned())
        }
        async fn open_with(&self, _session: &crate::store::SessionRow, _opening: &str) -> Result<(), String> {
            Ok(())
        }
    }

    fn a_bot_opened(store: &Store, id: &str, name: &str, opened: &str, goal: &str) -> crate::store::SessionRow {
        let s = crate::store::SessionRow {
            id: id.into(),
            project: "p".into(),
            role: "bot".into(),
            title: format!("{name} (p)"),
            model: "m".into(),
            thinking: "medium".into(),
            permission: "workspace-write".into(),
            history_window: None,
            history_refresh: None,
            created_at: opened.into(),
            ended_at: None,
            agent_session: None,
            gateway_token_id: None,
            kind: "bot".into(),
            path: None,
            bot_name: Some(name.into()),
            bot_goal: Some(goal.into()),
            api_token_hash: None,
            ended_reason: None,
            reopened_as: None,
            handover: None,
            bot_goal_at: Some(opened.into()),
        };
        store.insert_session(&s).unwrap();
        s
    }

    fn a_wake_due(store: &Store, session: &crate::store::SessionRow, created: &str, seconds: u64) {
        crate::subscriptions::create(
            store,
            session,
            &crate::subscriptions::BotConfig::default(),
            chrono::DateTime::parse_from_rfc3339(created).unwrap().with_timezone(&chrono::Utc),
            crate::subscriptions::CreateRequest {
                source: json!({"kind": "time", "name": "fault-suite"}),
                condition: json!({"mode": "delay", "seconds": seconds}),
                prompt: "look".into(),
                created_by: "host".into(),
                expires_at: None,
                once: true,
            },
        )
        .unwrap();
    }

    fn a_last_call_of(store: &Store, session: &crate::store::SessionRow, tokens: i64) {
        store
            .insert_session_message(&crate::store::SessionMessageRow {
                id: 0,
                session_id: session.id.clone(),
                at: session.created_at.clone(),
                role: "assistant".into(),
                text: "the suite is green".into(),
                source: None,
                model: None,
                status: Some("done".into()),
                usage: Some(json!({"input": tokens, "output": 10, "cached": 0})),
                turns: Some(1),
                context: None,
                meter: None,
                history_cap: None,
                history_dropped: None,
                attachments: None,
                tool_calls: None,
                permission: None,
            })
            .unwrap();
    }

    async fn reopen_nightwatch(tag: &str) -> (Arc<ApiState>, crate::store::SessionRow, crate::store::SessionRow, Reopening) {
        let d = crate::test_dir(tag);
        let store = Store::open(&d.join("home")).unwrap();
        let old = a_bot_opened(&store, "261215-h0A1", "nightwatch", "2026-12-04T00:00:00Z", "keep the suite green");
        a_wake_due(&store, &old, "2026-12-04T00:00:00Z", 90000);
        a_bot_opened(&store, "261215-h0A2", "otter", "2026-12-05T00:00:00Z", "watch the gateway");
        crate::settings::Settings { bot_auto_reopen: true, ..crate::settings::Settings::default() }.keep(&store).unwrap();
        a_last_call_of(&store, &old, 87_000);
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-05T01:00:00Z").unwrap().with_timezone(&chrono::Utc);
        let sink = Reopening::default();
        let report = crate::subscriptions::tick(&store, now, &BTreeMap::from([("p".to_owned(), crate::subscriptions::BotConfig::default())]), &sink).await.unwrap();
        assert_eq!(report.fired, 1, "{report:?}");
        let new_id = store.session(&old.id).unwrap().unwrap().reopened_as.expect("reopened");
        let new = store.session(&new_id).unwrap().unwrap();
        (an_api_state(&d, store, "http://127.0.0.1:1").await, old, new, sink)
    }

    async fn get(state: Arc<ApiState>, path: &str) -> Value {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let said = http.get(format!("{base}{path}")).send().await.unwrap();
        assert_eq!(said.status(), reqwest::StatusCode::OK);
        said.json().await.unwrap()
    }

    #[tokio::test]
    async fn the_hand_over_is_kept_on_the_bot_and_shown() {
        let (state, old, new, sink) = reopen_nightwatch("api-reopen-handover").await;
        assert_eq!(sink.handovers.lock().unwrap().len(), 1, "one hand-over turn ran, on the old session");
        let v = get(state, "/v1/bots?project=p").await;
        let rows = v.as_array().expect("the list");
        assert_eq!(rows.len(), 2, "one row per bot, the reopened session is not a second nightwatch: {v}");
        let nightwatch = rows.iter().find(|b| b["name"] == "nightwatch").expect("nightwatch");
        assert_eq!((nightwatch["id"].as_str(), nightwatch["open"].as_bool(), nightwatch["ended"].as_bool()), (Some(new.id.as_str()), Some(true), Some(false)), "the bot is its new session");
        assert_eq!(nightwatch["handover"]["text"], "The suite is green; one task waits for a person.", "GET /v1/bots carries the hand-over's text");
        assert_eq!(nightwatch["handover"]["at"], "2026-12-05T01:00:00Z", "when it was written");
        assert_eq!(nightwatch["handover"]["from_session"], old.id, "and the session it came from");
        assert_eq!(nightwatch["goal"], "keep the suite green");
        let otter = rows.iter().find(|b| b["name"] == "otter").expect("otter");
        assert_eq!(otter["id"], "261215-h0A2");
        assert!(otter["handover"].is_null(), "a bot that was never reopened shows no hand-over: {otter}");
    }

    #[tokio::test]
    async fn the_reopened_session_is_listed_closed_with_its_reason_and_successor_and_the_successor_open() {
        let (state, old, new, _sink) = reopen_nightwatch("api-reopen-listed").await;
        let v = get(state, "/v1/sessions?project=p").await;
        let rows = v.as_array().expect("the list");
        let closed = rows.iter().find(|s| s["id"] == old.id).expect("the old session stays listed");
        assert_eq!((closed["ended"].as_bool(), closed["ended_reason"].as_str(), closed["reopened_as"].as_str()), (Some(true), Some("reopened"), Some(new.id.as_str())), "closed with the reason `reopened` and the id of its successor: {closed}");
        assert_eq!((closed["kind"].as_str(), closed["bot_name"].as_str()), (Some("bot"), Some("nightwatch")));
        assert!(closed.get("handover").is_none(), "the closed session's record gains no hand-over: {closed}");
        let successor = rows.iter().find(|s| s["id"] == new.id).expect("the new session is listed");
        assert_eq!((successor["ended"].as_bool(), successor.get("ended_reason"), successor.get("reopened_as")), (Some(false), None, None), "open, and itself reopened nothing: {successor}");
        assert_eq!(successor["handover"]["from_session"], old.id, "its record carries the hand-over");
        assert_eq!(successor["bot_name"], "nightwatch");
        assert_eq!(rows.len(), 3, "both bot sessions and otter: {v}");
    }
