    use super::*;

    #[test]
    fn a_wake_up_is_delivered_while_three_tasks_run() {
        let store = Store::open(&crate::test_dir("subs-concurrency")).unwrap();
        let s = bot(&store, "261204-b0td", "p", "nightwatch");
        let cfg = BotConfig { max_running_tasks: 3, ..Default::default() };
        let now = at("2026-12-04T02:00:00Z");
        time_sub(&store, &s, &cfg, now, json!({"mode": "interval", "seconds": 60}), "look", false);
        for i in 0..3 {
            let id = format!("261204-tC0{i}");
            task(&store, &id, "p", "nightwatch");
            add_activity(&store, &id, "agent", None);
        }
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let mut now = now;
        for _ in 0..2 {
            now = now + ChronoDuration::seconds(60);
            let report = futures::executor::block_on(tick(&store, now, &configs, &sink)).unwrap();
            assert_eq!((report.blocked, report.fired, report.late), (0, 1, 0), "{report:?}");
        }
        assert_eq!(sink.rounds().len(), 2, "every due wake is delivered while three tasks run");
        assert!(sink.notices().is_empty(), "nothing is held and nothing is said about a running-task limit: {:?}", sink.notices());
    }

    #[test]
    fn a_bot_may_only_subscribe_its_own_session_and_not_faster_than_the_floor() {
        let store = Store::open(&crate::test_dir("subs-authority")).unwrap();
        let s = bot(&store, "261204-b0te", "p", "nightwatch");
        let other = bot(&store, "261204-b0tf", "p", "otherwatch");
        let cfg = BotConfig::default();
        let now = at("2026-12-04T02:00:00Z");
        let req = |created: &str, secs: u64| CreateRequest { source: json!({"kind": "time"}), condition: json!({"mode": "interval", "seconds": secs}), prompt: "look".into(), created_by: created.into(), expires_at: None, once: false };
        let e = create(&store, &s, &cfg, now, req("otherwatch", 900)).unwrap_err();
        assert!(e.contains("only create subscriptions on its own session"), "{e}");
        let e = create(&store, &s, &cfg, now, req("nightwatch", 60)).unwrap_err();
        assert!(e.contains("floor is 300 s"), "{e}");
        let ok = create(&store, &s, &cfg, now, req("nightwatch", 900)).unwrap();
        assert_eq!(ok.created_by, "nightwatch");
        let _ = other;
    }

    #[test]
    fn a_wake_source_names_the_kind_the_subscription_and_the_condition_it_fired_on() {
        let store = Store::open(&crate::test_dir("subs-source-conditions")).unwrap();
        let s = bot(&store, "261207-b0s1", "p", "nightwatch");
        let cfg = BotConfig::default();
        let now = at("2026-12-04T02:00:00Z");
        let cases = [
            (json!({"mode": "delay", "seconds": 60}), "delay"),
            (json!({"mode": "at", "at": "2026-12-04T03:00:00Z"}), "at"),
            (json!({"mode": "interval", "seconds": 900}), "interval"),
            (json!({"mode": "daily", "hour": 3, "minute": 0}), "daily"),
        ];
        for (condition, expected) in cases {
            let row = time_sub(&store, &s, &cfg, now, condition, "look", false);
            assert_eq!(fired_condition(&row), expected);
            let source = wake_source(&row, 1);
            assert_eq!(source["kind"].as_str(), Some("time"));
            assert_eq!(source["subscription"].as_str(), Some(row.id.as_str()));
            assert_eq!(source["condition"].as_str(), Some(expected));
            assert_eq!(source["coalesced"].as_i64(), Some(1));
        }
        for (event, expected) in [("landed", "landed"), ("waiting", "waiting"), ("verification_red", "verification_red")] {
            let row = task_sub(&store, &s, &cfg, now, event);
            assert_eq!(fired_condition(&row), expected);
            let source = wake_source(&row, 4);
            assert_eq!(source["kind"].as_str(), Some("task"));
            assert_eq!(source["condition"].as_str(), Some(expected));
            assert_eq!(source["coalesced"].as_i64(), Some(4));
        }
    }

    #[test]
    fn a_daily_subscription_is_due_at_the_next_local_occurrence() {
        let spec = parse_time_condition(&json!({"mode": "daily", "hour": 3, "minute": 0})).unwrap();
        let now = at("2026-12-04T12:00:00Z");
        let due = spec.next_after(now).unwrap();
        let local = due.with_timezone(&Local);
        assert_eq!((local.hour(), local.minute()), (3, 0));
        assert!(due > now);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_rounds_transcript_shows_the_source_line_and_the_bots_normal_turn() {
        if !crate::sessions::sandbox_exec_available() {
            eprintln!("skipped: sandbox-exec is not available on this host; the host runs this test");
            return;
        }
        use axum::extract::{Path as AxumPath, State};
        use axum::http::header;
        use axum::response::{IntoResponse, Response};
        use axum::routing::{get, post};
        use axum::{Json, Router};

        async fn issue() -> Json<Value> {
            Json(json!({"id": "tok-1", "token": "test-token", "task_id": "session:x", "project": "p", "expires_at": 4_000_000_000u64}))
        }
        async fn usage(AxumPath(_id): AxumPath<String>) -> Json<Value> {
            Json(json!({"prompt_tokens": 11, "completion_tokens": 7, "cache_read_tokens": 3, "requests": 2}))
        }
        async fn revoke(AxumPath(_id): AxumPath<String>) -> &'static str { "revoked" }
        async fn chat(State(_n): State<usize>, Json(_body): Json<Value>) -> Response {
            let frame = json!({"id": "chat", "choices": [{"delta": {"content": "the suite is green"}, "finish_reason": "stop"}]});
            ([(header::CONTENT_TYPE, "text/event-stream")], format!("data: {frame}\n\ndata: [DONE]\n\n")).into_response()
        }
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new()
            .route("/admin/tokens", post(issue))
            .route("/admin/tokens/{id}/usage", get(usage))
            .route("/admin/tokens/{id}", axum::routing::delete(revoke))
            .route("/v1/chat/completions", post(chat))
            .with_state(0usize);
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let url = format!("http://{addr}");

        let data = crate::test_dir("subs-transcript");
        let ws = data.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let store = Store::open(&data).unwrap();
        let s = SessionRow {
            id: "261204-b0tg".into(), project: "p".into(), role: "bot".into(), title: "nightwatch".into(),
            model: "deepseek-v4-pro".into(), thinking: "high".into(), permission: "read-only".into(), history_window: None, history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None,
            created_at: fmt_at(at("2026-12-04T00:00:00Z")), ended_at: None, agent_session: None,
            gateway_token_id: None, kind: "bot".into(), path: None, bot_name: Some("nightwatch".into()),
            bot_goal: Some("green every day".into()), api_token_hash: None,
        };
        store.insert_session(&s).unwrap();
        let role = crate::sessions::RoleSpec { id: "bot".into(), prompt: Some("You are the night watch.".into()), model: Some("deepseek-v4-pro".into()), thinking: Some("high".into()), permission: Some("read-only".into()), ..Default::default() };
        let text = "⏰ fault-suite\nthe whole fault suite is green";
        let source = json!({"kind": "time", "subscription": "261204-sub1", "condition": "delay", "coalesced": 1});
        let input = crate::api::round_input(&s, &role, text.into(), Some(source.clone()), "No uncommitted changes in app.".into(), "read-only".into(), &ws.to_string_lossy());
        assert_eq!((input.role.as_str(), input.model.as_str(), input.thinking.as_str(), input.permission.as_str()), ("bot", "deepseek-v4-pro", "high", "read-only"), "the bot's own role, model, thinking and sandbox");
        assert!(input.role_prompt.as_deref().unwrap_or("").contains("night watch"));
        let turns = crate::sessions::RunningTurns::default();
        let _r = turns.claim(&s.id, "p").await.unwrap();
        let gateway = crate::gateway::Gateway::with_proxy(&url, &url);
        let outcome = crate::sessions::run_turn(&store, &gateway, &turns, &crate::agent_runtime::SessionInfo::from(&s), &data, &input, Vec::new(), |_| {}).await;
        turns.release(&s.id).await;
        assert_eq!(outcome.status, "done", "{:?}", outcome.error);
        let rows = crate::sessions::session_messages_read(&store, &store.session(&s.id).unwrap().unwrap()).await.unwrap();
        let user = rows.iter().find(|r| r.role == "user").expect("the wake-up's user row");
        assert!(user.text.contains("⏰ fault-suite") && user.text.contains("the whole fault suite is green"), "the source line and prompt are the round's instruction: {}", user.text);
        assert_eq!(user.source.as_ref(), Some(&source), "the row carries the subscription that fired, its condition and its count");
        let assistant = rows.iter().find(|r| r.role == "assistant").expect("the assistant row");
        assert_eq!(assistant.model.as_deref(), Some("deepseek-v4-pro"));
        assert_eq!(assistant.permission.as_deref(), Some("read-only"), "the row says the sandbox the round ran under");
        let usage = assistant.usage.as_ref().expect("the gateway usage that the budget charges is on the row");
        assert_eq!((usage["input"].as_u64(), usage["output"].as_u64()), (Some(11), Some(7)));
    }


    #[test]
    fn a_task_event_that_happened_while_the_control_plane_was_down_is_recorded_as_missed() {
        let store = Store::open(&crate::test_dir("subs-task-missed")).unwrap();
        let s = bot(&store, "261204-b0th", "p", "nightwatch");
        let cfg = BotConfig::default();
        let now = at("2026-12-04T02:00:00Z");
        task_sub(&store, &s, &cfg, now, "waiting");
        task(&store, "261204-tA03", "p", "nightwatch");
        add_activity(&store, "261204-tA03", "approval", None);
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(recover(&store, now + ChronoDuration::seconds(60), &configs, &sink)).unwrap();
        assert_eq!(report.missed, 1, "{report:?}");
        assert!(sink.rounds().is_empty(), "an event from the down time never fires");
        assert!(store.subscription_logs_of(&s.id).unwrap().iter().any(|l| l.outcome == "missed"));
        add_activity(&store, "261204-tA03", "approval", None);
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(120), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 1, "{report:?}");
    }

    #[test]
    fn a_wake_up_with_three_tasks_running_is_delivered_on_time_not_held() {
        let store = Store::open(&crate::test_dir("subs-held-concurrency")).unwrap();
        let s = bot(&store, "261204-b0ti", "p", "nightwatch");
        let cfg = BotConfig { max_running_tasks: 3, ..Default::default() };
        let t0 = at("2026-12-04T02:00:00Z");
        let mut row = time_sub(&store, &s, &cfg, t0, json!({"mode": "interval", "seconds": 86400}), "the whole fault suite is green", false);
        row.next_due_at = Some("2026-12-04T03:00:00Z".into());
        store.update_subscription(&row).unwrap();
        for i in 0..3 {
            task(&store, &format!("261204-tD0{i}"), "p", "nightwatch");
        }
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let due = at("2026-12-04T03:00:00Z");
        let report = futures::executor::block_on(tick(&store, due + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.late, report.blocked, report.missed), (1, 0, 0, 0), "{report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1, "the wake-up runs while three tasks run");
        assert!(rounds[0].1.contains("⏰ fault-suite") && rounds[0].1.contains("the whole fault suite is green"), "{}", rounds[0].1);
        assert!(!rounds[0].1.contains("running-task limit"), "nothing held it: {}", rounds[0].1);
        assert!(sink.notices().is_empty(), "no notice about a running-task limit: {:?}", sink.notices());
        assert!(store.subscription(&row.id).unwrap().unwrap().next_due_at.as_deref().is_some_and(|d| d.starts_with("2026-12-05")), "the schedule moves to the next occurrence");
    }

    #[test]
    fn a_time_wake_up_a_store_from_before_left_held_by_the_spent_day_fires_on_the_next_tick_and_its_marker_is_cleared() {
        let dir = crate::test_dir("subs-held-budget");
        let store = Store::open(&dir).unwrap();
        let s = bot(&store, "261204-b0tj", "p", "nightwatch");
        let cfg = BotConfig::default();
        let t0 = at("2026-12-04T02:00:00Z");
        let mut row = time_sub(&store, &s, &cfg, t0, json!({"mode": "interval", "seconds": 86400}), "look", false);
        row.next_due_at = Some("2026-12-04T03:00:00Z".into());
        store.update_subscription(&row).unwrap();
        let due = at("2026-12-04T03:00:00Z");
        spend(&store, &s.id, due, ORCA_DAY_TOKENS);
        left_by_the_daily_budget(&dir, &store, &s.id, &row);
        assert_eq!(store.scheduler_meta(&Engine::hold_key(&row)).unwrap().as_deref(), Some("budget"), "the fixture is the marker the old control plane left");
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, due + ChronoDuration::hours(24), &configs, &sink)).unwrap();
        assert_eq!((report.late, report.missed, report.fired), (1, 0, 0), "a day past its due time the wake-up is still owed, not missed, and nothing has to be raised: {report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1, "it fires on the first tick that sees it: {rounds:?}");
        assert!(rounds[0].1.contains("⏰ fault-suite") && rounds[0].1.contains("look"), "{}", rounds[0].1);
        assert!(rounds[0].1.contains("no budget left") && rounds[0].1.contains("waited 1 days"), "the round says what held it and for how long: {}", rounds[0].1);
        assert_eq!(store.scheduler_meta(&Engine::hold_key(&row)).unwrap(), None, "the tick that ran the wake-up clears its marker");
        assert!(sink.notices().is_empty(), "no line about the day's spend is written: {:?}", sink.notices());
        assert!(!store.subscription_logs_of(&s.id).unwrap().iter().any(|l| l.outcome == "budget-spent"), "no budget-spent row: {:?}", store.subscription_logs_of(&s.id).unwrap());
        assert_eq!(store.subscription(&row.id).unwrap().unwrap().next_due_at.as_deref(), Some("2026-12-06T03:00:00Z"), "the schedule moves on from the delivered round");
        let report = futures::executor::block_on(tick(&store, due + ChronoDuration::hours(24) + ChronoDuration::seconds(30), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.late, report.missed), (0, 0, 0), "and nothing is repeated: {report:?}");
        assert_eq!(sink.rounds().len(), 1);
    }

    #[test]
    fn a_time_wake_up_a_store_from_before_left_held_by_the_spent_day_fires_on_the_restart_and_its_marker_is_cleared() {
        let dir = crate::test_dir("subs-held-budget-restart");
        let store = Store::open(&dir).unwrap();
        let s = bot(&store, "261204-b0A6", "p", "nightwatch");
        let cfg = BotConfig::default();
        let t0 = at("2026-12-04T02:00:00Z");
        let mut row = time_sub(&store, &s, &cfg, t0, json!({"mode": "interval", "seconds": 86400}), "look", false);
        row.next_due_at = Some("2026-12-04T03:00:00Z".into());
        store.update_subscription(&row).unwrap();
        let due = at("2026-12-04T03:00:00Z");
        spend(&store, &s.id, due, ORCA_DAY_TOKENS);
        left_by_the_daily_budget(&dir, &store, &s.id, &row);
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(recover(&store, due + ChronoDuration::hours(24), &configs, &sink)).unwrap();
        assert_eq!((report.late, report.missed, report.fired), (1, 0, 0), "the restart delivers the wake-up the marker says is owed: {report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1, "{rounds:?}");
        assert!(rounds[0].1.contains("⏰ fault-suite") && rounds[0].1.contains("look") && rounds[0].1.contains("no budget left"), "{}", rounds[0].1);
        assert!(!rounds[0].1.contains("the control plane missed its due time"), "a held wake-up is not downtime: {}", rounds[0].1);
        assert_eq!(store.scheduler_meta(&Engine::hold_key(&row)).unwrap(), None, "the restart that ran the wake-up clears its marker");
        assert!(sink.notices().is_empty(), "{:?}", sink.notices());
        assert!(!store.subscription_logs_of(&s.id).unwrap().iter().any(|l| l.outcome == "budget-spent" || l.outcome == "missed"), "{:?}", store.subscription_logs_of(&s.id).unwrap());
    }

    #[test]
    fn a_held_wake_up_whose_session_is_busy_when_the_budget_guard_went_away_stays_owed_until_it_runs() {
        let dir = crate::test_dir("subs-held-budget-busy");
        let store = Store::open(&dir).unwrap();
        let s = bot(&store, "261204-b0A7", "p", "nightwatch");
        let cfg = BotConfig::default();
        let t0 = at("2026-12-04T02:00:00Z");
        let mut row = time_sub(&store, &s, &cfg, t0, json!({"mode": "interval", "seconds": 86400}), "look", false);
        row.next_due_at = Some("2026-12-04T03:00:00Z".into());
        store.update_subscription(&row).unwrap();
        let due = at("2026-12-04T03:00:00Z");
        left_by_the_daily_budget(&dir, &store, &s.id, &row);
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        sink.busy.lock().unwrap().insert(s.id.clone());
        let report = futures::executor::block_on(tick(&store, due + ChronoDuration::hours(24), &configs, &sink)).unwrap();
        assert_eq!((report.coalesced, report.missed, report.late), (1, 0, 0), "a person's turn is running: the owed wake-up waits for it, and is not a miss: {report:?}");
        assert_eq!(store.scheduler_meta(&Engine::hold_key(&row)).unwrap().as_deref(), Some("budget"), "a wake-up still owed keeps its marker");
        assert_eq!(store.subscription(&row.id).unwrap().unwrap().next_due_at.as_deref(), Some("2026-12-04T03:00:00Z"), "and its due time");
        sink.busy.lock().unwrap().clear();
        let report = futures::executor::block_on(tick(&store, due + ChronoDuration::hours(25), &configs, &sink)).unwrap();
        assert_eq!((report.late, report.missed), (1, 0), "the session frees: the wake-up runs late, not as a miss: {report:?}");
        assert_eq!(sink.rounds().len(), 1, "{:?}", sink.rounds());
        assert_eq!(store.scheduler_meta(&Engine::hold_key(&row)).unwrap(), None, "and the marker goes with it");
    }

    #[test]
    fn a_restart_with_three_tasks_running_delivers_the_wake_it_finds_due() {
        let store = Store::open(&crate::test_dir("subs-held-restart")).unwrap();
        let s = bot(&store, "261204-b0tl", "p", "nightwatch");
        let cfg = BotConfig { max_running_tasks: 3, ..Default::default() };
        let t0 = at("2026-12-04T02:00:00Z");
        let mut row = time_sub(&store, &s, &cfg, t0, json!({"mode": "interval", "seconds": 86400}), "look", false);
        row.next_due_at = Some("2026-12-04T03:00:00Z".into());
        store.update_subscription(&row).unwrap();
        for i in 0..3 {
            task(&store, &format!("261204-tE0{i}"), "p", "nightwatch");
        }
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(recover(&store, at("2026-12-04T03:00:05Z"), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.late, report.missed), (0, 1, 0), "three tasks running hold nothing: {report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1, "the wake the restart finds due is delivered");
        assert!(!rounds[0].1.contains("running-task limit"), "{}", rounds[0].1);
    }

    #[test]
    fn a_one_shot_missed_by_more_than_the_grace_is_recorded_missed_and_never_fires() {
        let store = Store::open(&crate::test_dir("subs-oneshot-missed")).unwrap();
        let s = bot(&store, "261204-b0tk", "p", "nightwatch");
        let cfg = BotConfig::default();
        let t0 = at("2026-12-04T02:00:00Z");
        let row = time_sub(&store, &s, &cfg, t0, json!({"mode": "delay", "seconds": 60}), "one look", true);
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(recover(&store, at("2026-12-04T04:00:00Z"), &configs, &sink)).unwrap();
        assert_eq!(report.missed, 1, "{report:?}");
        assert!(sink.rounds().is_empty(), "an older one-shot is not fired");
        let got = store.subscription(&row.id).unwrap().unwrap();
        assert!(!got.active && got.state == "missed", "recorded missed: state {:?}, active {}", got.state, got.active);
        assert_eq!(got.next_due_at, None, "no due time is left for a tick to re-materialize");
        assert!(store.subscription_logs_of(&s.id).unwrap().iter().any(|l| l.outcome == "missed" && l.subscription_id.as_deref() == Some(row.id.as_str())));
        let report = futures::executor::block_on(tick(&store, at("2026-12-04T04:00:01Z"), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.late), (0, 0), "{report:?}");
        assert!(sink.rounds().is_empty());
    }

    #[test]
    fn a_decided_approval_row_does_not_wake_the_bot_as_a_stop_and_wait() {
        let store = Store::open(&crate::test_dir("subs-task-decided")).unwrap();
        let s = bot(&store, "261204-b0tn", "p", "nightwatch");
        let cfg = BotConfig::default();
        let now = at("2026-12-04T02:00:00Z");
        task_sub(&store, &s, &cfg, now, "waiting");
        task(&store, "261204-tF01", "p", "nightwatch");
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        for (i, decision) in ["approved", "continued", "rejected"].iter().enumerate() {
            add_activity(&store, "261204-tF01", "approval", Some(decision));
            let at_now = now + ChronoDuration::seconds(5 * (i as i64 + 1));
            let report = futures::executor::block_on(tick(&store, at_now, &configs, &sink)).unwrap();
            assert_eq!(report.fired, 0, "a {decision} approval row is not a wait: {report:?}");
            assert!(sink.rounds().is_empty(), "no round for the {decision} row: {:?}", sink.rounds());
        }
        assert!(!store.subscription_logs_of(&s.id).unwrap().iter().any(|l| l.outcome == "fired"), "nothing fired for a decided row");
        add_activity(&store, "261204-tF01", "approval", None);
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(30), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 1, "the open row is the wait: {report:?}");
        assert!(sink.rounds()[0].1.contains("261204-tF01 stopped and waits"), "{}", sink.rounds()[0].1);
    }

    #[test]
    fn a_coalesced_time_fire_survives_a_restart_and_the_occurrence_it_went_past_is_missed() {
        let store = Store::open(&crate::test_dir("subs-coalesced-restart")).unwrap();
        let s = bot(&store, "261204-b0to", "p", "nightwatch");
        let cfg = BotConfig::default();
        let t0 = at("2026-12-04T02:00:00Z");
        let mut row = time_sub(&store, &s, &cfg, t0, json!({"mode": "interval", "seconds": 3600}), "the whole fault suite is green", false);
        row.next_due_at = Some("2026-12-04T03:00:00Z".into());
        store.update_subscription(&row).unwrap();
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        sink.busy.lock().unwrap().insert(s.id.clone());
        for due in ["2026-12-04T03:00:00Z", "2026-12-04T04:00:00Z"] {
            let report = futures::executor::block_on(tick(&store, at(due), &configs, &sink)).unwrap();
            assert_eq!(report.coalesced, 1, "{report:?}");
        }
        assert!(sink.rounds().is_empty());
        assert_eq!(store.subscription(&row.id).unwrap().unwrap().coalesced, 2);
        assert_eq!(store.subscription(&row.id).unwrap().unwrap().next_due_at.as_deref(), Some("2026-12-04T05:00:00Z"));
        sink.busy.lock().unwrap().clear();
        let report = futures::executor::block_on(recover(&store, at("2026-12-04T05:30:00Z"), &configs, &sink)).unwrap();
        assert_eq!((report.late, report.missed), (1, 1), "the owed round is delivered and the 05:00 occurrence is missed: {report:?}");
        let missed: Vec<_> = store
            .subscription_logs_of(&s.id)
            .unwrap()
            .into_iter()
            .filter(|l| l.outcome == "missed" && l.subscription_id.as_deref() == Some(row.id.as_str()))
            .collect();
        assert_eq!(missed.len(), 1, "exactly one missed occurrence, and it is the 05:00 one: {missed:?}");
        assert!(missed[0].detail.as_deref().unwrap_or_default().contains("2026-12-04T05:00:00Z"), "the log names the occurrence it missed: {:?}", missed[0].detail);
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1, "the coalesced wake-up is delivered exactly once: {rounds:?}");
        assert!(rounds[0].1.contains("⏰ fault-suite") && rounds[0].1.contains("the whole fault suite is green"), "{}", rounds[0].1);
        assert!(rounds[0].1.contains("fired 2 times") && rounds[0].1.contains("one round"), "the round says how many fires it stands for: {}", rounds[0].1);
        assert!(rounds[0].1.contains("while the session was busy"), "and why it was late: {}", rounds[0].1);
        let got = store.subscription(&row.id).unwrap().unwrap();
        assert_eq!((got.coalesced, got.state.as_str()), (0, "active"), "the owed count is consumed, the row stays active");
        assert!(got.next_due_at.as_deref().is_some_and(|d| parse_at(d).unwrap() > at("2026-12-04T05:30:00Z")), "the next occurrence is scheduled from the delivered round: {:?}", got.next_due_at);
    }

    #[test]
    fn a_restart_records_a_missed_day_a_coalesced_round_was_owed_past() {
        let store = Store::open(&crate::test_dir("subs-coalesced-missed-day")).unwrap();
        let s = bot(&store, "261204-b0tx", "p", "nightwatch");
        let cfg = BotConfig::default();
        let t0 = at("2026-12-04T00:00:00Z");
        let mut row = time_sub(&store, &s, &cfg, t0, json!({"mode": "interval", "seconds": 86400}), "the whole fault suite is green every day", false);
        row.next_due_at = Some("2026-12-05T03:00:00Z".into());
        store.update_subscription(&row).unwrap();
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        sink.busy.lock().unwrap().insert(s.id.clone());
        let report = futures::executor::block_on(tick(&store, at("2026-12-05T03:00:10Z"), &configs, &sink)).unwrap();
        assert_eq!(report.coalesced, 1, "{report:?}");
        let owed = store.subscription(&row.id).unwrap().unwrap();
        assert_eq!((owed.coalesced, owed.next_due_at.as_deref()), (1, Some("2026-12-06T03:00:10Z")), "the fire is owed and the next day is scheduled");
        sink.busy.lock().unwrap().clear();
        let report = futures::executor::block_on(recover(&store, at("2026-12-06T06:00:00Z"), &configs, &sink)).unwrap();
        assert_eq!((report.late, report.missed), (1, 1), "the owed round is delivered and the day it went past is missed: {report:?}");
        let missed: Vec<_> = store
            .subscription_logs_of(&s.id)
            .unwrap()
            .into_iter()
            .filter(|l| l.outcome == "missed" && l.subscription_id.as_deref() == Some(row.id.as_str()))
            .collect();
        assert_eq!(missed.len(), 1, "one missed occurrence for 2026-12-06 03:00: {missed:?}");
        assert!(missed[0].detail.as_deref().unwrap_or_default().contains("2026-12-06T03:00:10Z"), "the log names the occurrence it missed: {:?}", missed[0].detail);
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1, "one round for the owed fire: {rounds:?}");
        assert!(rounds[0].1.contains("⏰ fault-suite"), "{}", rounds[0].1);
        let got = store.subscription(&row.id).unwrap().unwrap();
        assert_eq!((got.coalesced, got.state.as_str()), (0, "active"), "the owed count is consumed and the watch lives on");
        assert_eq!(
            got.next_due_at.as_deref(),
            Some("2026-12-07T06:00:00Z"),
            "the next occurrence is a future one, not a re-fire of the missed day: {:?}",
            got.next_due_at
        );
    }

    #[test]
    fn a_coalesced_one_shot_fire_is_delivered_across_a_restart_not_recorded_missed() {
        let store = Store::open(&crate::test_dir("subs-coalesced-oneshot-restart")).unwrap();
        let s = bot(&store, "261204-b0ty", "p", "nightwatch");
        let cfg = BotConfig::default();
        let t0 = at("2026-12-04T02:00:00Z");
        let row = time_sub(&store, &s, &cfg, t0, json!({"mode": "delay", "seconds": 3600}), "one look", true);
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        sink.busy.lock().unwrap().insert(s.id.clone());
        let report = futures::executor::block_on(tick(&store, at("2026-12-04T03:00:05Z"), &configs, &sink)).unwrap();
        assert_eq!(report.coalesced, 1, "{report:?}");
        let owed = store.subscription(&row.id).unwrap().unwrap();
        assert_eq!((owed.coalesced, owed.next_due_at.as_deref()), (1, Some("2026-12-04T03:00:00Z")));
        sink.busy.lock().unwrap().clear();
        let report = futures::executor::block_on(recover(&store, at("2026-12-04T06:00:00Z"), &configs, &sink)).unwrap();
        assert_eq!((report.late, report.missed), (1, 0), "a one-shot's owed fire is delivered, not missed: {report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1, "the single fire runs once: {rounds:?}");
        assert!(rounds[0].1.contains("⏰ fault-suite") && rounds[0].1.contains("one look"), "{}", rounds[0].1);
        assert!(!store.subscription_logs_of(&s.id).unwrap().iter().any(|l| l.outcome == "missed"), "no missed row for the fire that was owed");
        assert!(store.subscription(&row.id).unwrap().is_none(), "a one-shot deletes itself when it fires");
    }

    #[test]
    fn a_tick_after_a_long_gap_records_the_occurrence_a_coalesced_round_was_owed_past() {
        let store = Store::open(&crate::test_dir("subs-coalesced-tick-gap")).unwrap();
        let s = bot(&store, "261204-b0tz", "p", "nightwatch");
        let cfg = BotConfig::default();
        let t0 = at("2026-12-04T02:00:00Z");
        let mut row = time_sub(&store, &s, &cfg, t0, json!({"mode": "interval", "seconds": 3600}), "look", false);
        row.next_due_at = Some("2026-12-04T03:00:00Z".into());
        store.update_subscription(&row).unwrap();
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        sink.busy.lock().unwrap().insert(s.id.clone());
        let report = futures::executor::block_on(tick(&store, at("2026-12-04T03:00:00Z"), &configs, &sink)).unwrap();
        assert_eq!(report.coalesced, 1, "{report:?}");
        assert_eq!(store.subscription(&row.id).unwrap().unwrap().next_due_at.as_deref(), Some("2026-12-04T04:00:00Z"));
        sink.busy.lock().unwrap().clear();
        let report = futures::executor::block_on(tick(&store, at("2026-12-04T06:00:00Z"), &configs, &sink)).unwrap();
        assert_eq!((report.late, report.missed), (1, 1), "the owed round runs and the 04:00 occurrence is missed: {report:?}");
        assert!(store.subscription_logs_of(&s.id).unwrap().iter().any(|l| l.outcome == "missed" && l.subscription_id.as_deref() == Some(row.id.as_str())), "the occurrence that went by is recorded");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1, "one round for the owed fire: {rounds:?}");
        assert!(rounds[0].1.contains("while the session was busy"), "the round says why it was late: {}", rounds[0].1);
        let got = store.subscription(&row.id).unwrap().unwrap();
        assert_eq!(got.coalesced, 0, "the owed count is consumed");
        assert_eq!(got.next_due_at.as_deref(), Some("2026-12-04T07:00:00Z"), "the schedule moves on from the delivered round");
    }

    #[test]
    fn a_within_grace_occurrence_fires_late_as_the_coalesced_round_and_the_round_names_it() {
        let store = Store::open(&crate::test_dir("subs-coalesced-restart-in-grace")).unwrap();
        let s = bot(&store, "261204-b0u1", "p", "nightwatch");
        let cfg = BotConfig::default();
        let t0 = at("2026-12-04T02:00:00Z");
        let mut row = time_sub(&store, &s, &cfg, t0, json!({"mode": "interval", "seconds": 3600}), "the whole fault suite is green", false);
        row.next_due_at = Some("2026-12-04T03:00:00Z".into());
        store.update_subscription(&row).unwrap();
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        sink.busy.lock().unwrap().insert(s.id.clone());
        for due in ["2026-12-04T03:00:00Z", "2026-12-04T04:00:00Z"] {
            let report = futures::executor::block_on(tick(&store, at(due), &configs, &sink)).unwrap();
            assert_eq!(report.coalesced, 1, "{report:?}");
        }
        let owed = store.subscription(&row.id).unwrap().unwrap();
        assert_eq!((owed.coalesced, owed.next_due_at.as_deref()), (2, Some("2026-12-04T05:00:00Z")));
        assert!(sink.rounds().is_empty());
        sink.busy.lock().unwrap().clear();
        let report = futures::executor::block_on(recover(&store, at("2026-12-04T05:05:00Z"), &configs, &sink)).unwrap();
        assert_eq!((report.late, report.missed), (1, 0), "the occurrence is late, not missed, and it fires: {report:?}");
        assert!(!store.subscription_logs_of(&s.id).unwrap().iter().any(|l| l.outcome == "missed"), "a within-grace occurrence writes no missed row");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1, "one round, not two: the session takes one at a time: {rounds:?}");
        assert!(rounds[0].1.contains("⏰ fault-suite") && rounds[0].1.contains("the whole fault suite is green"), "{}", rounds[0].1);
        assert!(rounds[0].1.contains("fired 2 times") && rounds[0].1.contains("while the session was busy"), "the round stands for the two busy fires, and says why it was late: {}", rounds[0].1);
        assert!(rounds[0].1.contains("the occurrence due at 2026-12-04T05:00:00Z is 5 min late: this round is its own late firing"), "and it names the occurrence it fires late, so the wake-up is not lost in silence: {}", rounds[0].1);
        let got = store.subscription(&row.id).unwrap().unwrap();
        assert_eq!((got.coalesced, got.state.as_str()), (0, "active"), "everything owed is consumed");
        assert_eq!(got.next_due_at.as_deref(), Some("2026-12-04T06:05:00Z"), "the schedule moves on from the delivered round: {:?}", got.next_due_at);
        assert_eq!(sink.notices().len(), 0, "nothing is written as a line instead of a round: {:?}", sink.notices());
    }

    #[test]
    fn a_tick_within_the_grace_names_the_occurrence_in_the_coalesced_round() {
        let store = Store::open(&crate::test_dir("subs-coalesced-tick-in-grace")).unwrap();
        let s = bot(&store, "261204-b0u2", "p", "nightwatch");
        let cfg = BotConfig::default();
        let t0 = at("2026-12-04T02:00:00Z");
        let mut row = time_sub(&store, &s, &cfg, t0, json!({"mode": "interval", "seconds": 3600}), "look", false);
        row.next_due_at = Some("2026-12-04T03:00:00Z".into());
        store.update_subscription(&row).unwrap();
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        sink.busy.lock().unwrap().insert(s.id.clone());
        for due in ["2026-12-04T03:00:00Z", "2026-12-04T04:00:00Z"] {
            futures::executor::block_on(tick(&store, at(due), &configs, &sink)).unwrap();
        }
        assert_eq!(store.subscription(&row.id).unwrap().unwrap().coalesced, 2);
        sink.busy.lock().unwrap().clear();
        let report = futures::executor::block_on(tick(&store, at("2026-12-04T05:05:00Z"), &configs, &sink)).unwrap();
        assert_eq!((report.late, report.missed), (1, 0), "{report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1, "{rounds:?}");
        assert!(rounds[0].1.contains("fired 2 times"), "{}", rounds[0].1);
        assert!(rounds[0].1.contains("the occurrence due at 2026-12-04T05:00:00Z is 5 min late: this round is its own late firing"), "the 05:00 occurrence is named in the round that fires it: {}", rounds[0].1);
        let got = store.subscription(&row.id).unwrap().unwrap();
        assert_eq!((got.coalesced, got.next_due_at.as_deref()), (0, Some("2026-12-04T06:05:00Z")));
    }

    #[test]
    fn a_restart_that_finds_the_session_busy_adds_the_within_grace_occurrence_to_the_count() {
        let store = Store::open(&crate::test_dir("subs-coalesced-restart-in-grace-busy")).unwrap();
        let s = bot(&store, "261204-b0u3", "p", "nightwatch");
        let cfg = BotConfig::default();
        let t0 = at("2026-12-04T02:00:00Z");
        let mut row = time_sub(&store, &s, &cfg, t0, json!({"mode": "interval", "seconds": 3600}), "look", false);
        row.next_due_at = Some("2026-12-04T03:00:00Z".into());
        store.update_subscription(&row).unwrap();
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        sink.busy.lock().unwrap().insert(s.id.clone());
        for due in ["2026-12-04T03:00:00Z", "2026-12-04T04:00:00Z"] {
            futures::executor::block_on(tick(&store, at(due), &configs, &sink)).unwrap();
        }
        let report = futures::executor::block_on(recover(&store, at("2026-12-04T05:05:00Z"), &configs, &sink)).unwrap();
        assert_eq!((report.coalesced, report.missed, report.late), (1, 0, 0), "{report:?}");
        assert!(sink.rounds().is_empty());
        let owed = store.subscription(&row.id).unwrap().unwrap();
        assert_eq!((owed.coalesced, owed.next_due_at.as_deref()), (3, Some("2026-12-04T06:05:00Z")), "the occurrence is counted as one more fire and the schedule moves on");
        sink.busy.lock().unwrap().clear();
        let report = futures::executor::block_on(tick(&store, at("2026-12-04T05:10:00Z"), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.missed), (1, 0), "{report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1, "{rounds:?}");
        assert!(rounds[0].1.contains("fired 3 times"), "{}", rounds[0].1);
        assert_eq!(store.subscription(&row.id).unwrap().unwrap().coalesced, 0, "the owed count is consumed");
    }

    #[test]
    fn an_active_one_shot_with_no_due_time_is_missed_not_fired() {
        let store = Store::open(&crate::test_dir("subs-oneshot-nodue")).unwrap();
        let s = bot(&store, "261204-b0tm", "p", "nightwatch");
        let cfg = BotConfig::default();
        let t0 = at("2026-12-04T02:00:00Z");
        let mut row = time_sub(&store, &s, &cfg, t0, json!({"mode": "delay", "seconds": 60}), "one look", true);
        row.next_due_at = None;
        store.update_subscription(&row).unwrap();
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, t0 + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.missed), (0, 1), "{report:?}");
        assert!(sink.rounds().is_empty(), "nothing schedules it, so nothing runs it");
        assert!(!store.subscription(&row.id).unwrap().unwrap().active);
    }

    #[test]
    fn a_verification_still_running_when_the_tick_reads_it_wakes_when_it_turns_red() {
        let store = Store::open(&crate::test_dir("subs-task-red-inflight")).unwrap();
        let s = bot(&store, "261204-b0ts", "p", "nightwatch");
        let cfg = BotConfig::default();
        let now = at("2026-12-04T02:00:00Z");
        let row = task_sub(&store, &s, &cfg, now, "verification_red");
        task(&store, "261204-tG01", "p", "nightwatch");
        let id = open_activity(&store, "261204-tG01", "verify:fault-suite");
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 0, "a verification that is still running has not gone red: {report:?}");
        assert!(sink.rounds().is_empty());
        assert_eq!(store.subscription(&row.id).unwrap().unwrap().open_event_ids, vec![id], "the running row is kept and looked at again, not stepped over");
        store.finish_activity(id, 42.0, "red", None, None).unwrap();
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(35), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 1, "the completion of a row a tick already read is the event: {report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1, "{rounds:?}");
        assert!(rounds[0].1.contains("261204-tG01 verification red"), "{}", rounds[0].1);
        assert!(rounds[0].1.contains("look and reopen what it broke"), "the round gets the subscription's one line: {}", rounds[0].1);
        assert!(store.subscription(&row.id).unwrap().unwrap().open_event_ids.is_empty(), "the finished row is consumed");
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(40), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 0, "one red row, one wake: {report:?}");
        assert_eq!(sink.rounds().len(), 1);
    }

    #[test]
    fn a_landing_still_running_when_the_tick_reads_it_wakes_when_it_completes() {
        let store = Store::open(&crate::test_dir("subs-task-land-inflight")).unwrap();
        let s = bot(&store, "261204-b0tt", "p", "nightwatch");
        let cfg = BotConfig::default();
        let now = at("2026-12-04T02:00:00Z");
        let row = task_sub(&store, &s, &cfg, now, "landed");
        task(&store, "261204-tG02", "p", "nightwatch");
        let (id, _attempt) = store.start_land_activity("261204-tG02", Some(1)).unwrap();
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 0, "a landing that is still running has not completed: {report:?}");
        assert_eq!(store.subscription(&row.id).unwrap().unwrap().open_event_ids, vec![id]);
        store.finish_land_activity(id, 1.5, "green", None).unwrap();
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(35), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 1, "{report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1, "{rounds:?}");
        assert!(rounds[0].1.contains("261204-tG02 landing completed"), "{}", rounds[0].1);
    }

    #[test]
    fn a_completion_while_the_control_plane_was_down_is_recorded_missed_not_fired() {
        let store = Store::open(&crate::test_dir("subs-task-inflight-missed")).unwrap();
        let s = bot(&store, "261204-b0tu", "p", "nightwatch");
        let cfg = BotConfig::default();
        let now = at("2026-12-04T02:00:00Z");
        task_sub(&store, &s, &cfg, now, "verification_red");
        task(&store, "261204-tG03", "p", "nightwatch");
        let id = open_activity(&store, "261204-tG03", "verify:tests");
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 0, "{report:?}");
        store.finish_activity(id, 42.0, "red", None, None).unwrap();
        let report = futures::executor::block_on(recover(&store, now + ChronoDuration::seconds(3600), &configs, &sink)).unwrap();
        assert_eq!(report.missed, 1, "{report:?}");
        assert!(sink.rounds().is_empty(), "an event from the down time never fires");
        assert!(store.subscription_logs_of(&s.id).unwrap().iter().any(|l| l.outcome == "missed"), "the missed event is recorded");
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(3610), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 0, "a missed event is never fired later: {report:?}");
    }

    #[test]
    fn a_wake_up_with_three_tasks_running_that_finds_the_session_busy_coalesces_without_a_guard() {
        let store = Store::open(&crate::test_dir("subs-held-then-busy")).unwrap();
        let s = bot(&store, "261204-b0tv", "p", "nightwatch");
        let cfg = BotConfig { max_running_tasks: 3, ..Default::default() };
        let t0 = at("2026-12-04T02:00:00Z");
        let mut row = time_sub(&store, &s, &cfg, t0, json!({"mode": "interval", "seconds": 86400}), "the whole fault suite is green", false);
        row.next_due_at = Some("2026-12-04T03:00:00Z".into());
        store.update_subscription(&row).unwrap();
        for i in 0..3 {
            task(&store, &format!("261204-tH0{i}"), "p", "nightwatch");
        }
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        sink.busy.lock().unwrap().insert(s.id.clone());
        let report = futures::executor::block_on(tick(&store, at("2026-12-04T03:00:05Z"), &configs, &sink)).unwrap();
        assert_eq!(report.coalesced, 1, "no round starts while the session is busy: {report:?}");
        assert!(sink.rounds().is_empty(), "the agent's own session is busy, not the running-task limit");
        assert!(sink.notices().is_empty(), "nothing is said about a running-task limit: {:?}", sink.notices());
        assert_eq!(store.subscription(&row.id).unwrap().unwrap().coalesced, 1);
        sink.busy.lock().unwrap().clear();
        let report = futures::executor::block_on(tick(&store, at("2026-12-04T03:01:05Z"), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 1, "the coalesced wake-up runs, with three tasks still running: {report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1, "{rounds:?}");
        assert!(rounds[0].1.contains("⏰ fault-suite") && rounds[0].1.contains("the whole fault suite is green"), "{}", rounds[0].1);
        assert!(!rounds[0].1.contains("running-task limit"), "no guard held it: {}", rounds[0].1);
    }

    #[test]
    fn a_restart_with_three_tasks_running_and_a_busy_session_keeps_the_wake_owed_without_a_guard() {
        let store = Store::open(&crate::test_dir("subs-held-restart-busy")).unwrap();
        let s = bot(&store, "261204-b0tw", "p", "nightwatch");
        let cfg = BotConfig { max_running_tasks: 3, ..Default::default() };
        let t0 = at("2026-12-04T02:00:00Z");
        let mut row = time_sub(&store, &s, &cfg, t0, json!({"mode": "interval", "seconds": 86400}), "the whole fault suite is green", false);
        row.next_due_at = Some("2026-12-04T03:00:00Z".into());
        store.update_subscription(&row).unwrap();
        for i in 0..3 {
            task(&store, &format!("261204-tI0{i}"), "p", "nightwatch");
        }
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        sink.busy.lock().unwrap().insert(s.id.clone());
        let report = futures::executor::block_on(recover(&store, at("2026-12-04T03:05:00Z"), &configs, &sink)).unwrap();
        assert_eq!((report.coalesced, report.missed, report.late), (1, 0, 0), "a busy session coalesces; the running-task limit holds nothing: {report:?}");
        assert_eq!(store.subscription(&row.id).unwrap().unwrap().coalesced, 1);
        assert!(!store.subscription_logs_of(&s.id).unwrap().iter().any(|l| l.outcome == "missed"), "it was inside the grace");
        sink.busy.lock().unwrap().clear();
        let report = futures::executor::block_on(tick(&store, at("2026-12-04T03:06:00Z"), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 1, "{report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1, "{rounds:?}");
        assert!(!rounds[0].1.contains("running-task limit"), "{}", rounds[0].1);
    }

    #[test]
    fn a_task_waits_for_a_slot_and_starts_when_one_of_the_bot_s_tasks_ends() {
        let store = Store::open(&crate::test_dir("subs-held-one-tick")).unwrap();
        bot(&store, "261204-b0tx", "p", "nightwatch");
        let cfg = BotConfig { max_running_tasks: 3, ..Default::default() };
        for i in 0..3 {
            let id = format!("261204-tJ0{i}");
            task(&store, &id, "p", "nightwatch");
            add_activity(&store, &id, "agent", None);
        }
        task(&store, "261204-tJ09", "p", "nightwatch");
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let waiting = futures::executor::block_on(check_round_slot(&store, &configs, "261204-tJ09", 1, &sink)).unwrap();
        assert!(!waiting.started, "three tasks are running");
        assert_eq!((waiting.running, waiting.max), (3, 3), "{waiting:?}");
        assert!(waiting.reason.contains("3 running, at most 3") && waiting.reason.contains("1st in line"), "{}", waiting.reason);
        assert!(sink.notices().is_empty(), "a task that waits is not started: {:?}", sink.notices());
        let started_at = at("2026-12-04T02:00:02Z");
        store.close_task("261204-tJ00", "completed", 1).unwrap();
        let started = futures::executor::block_on(check_round_slot(&store, &configs, "261204-tJ09", 1, &sink)).unwrap();
        assert!(started.started && started.waited, "one task ended at {started_at}: {started:?}");
        assert_eq!(started.running, 2, "the finished task freed its slot");
        let notices = sink.notices();
        assert_eq!(notices.len(), 1, "the bot's session gets one line: {notices:?}");
        assert!(notices[0].1.contains("261204-tJ09 starts after waiting for a slot"), "{}", notices[0].1);
    }

    #[test]
    fn check_round_slot_puts_rework_ahead_of_new_first_rounds_under_the_cap() {
        let store = Store::open(&crate::test_dir("subs-rework-priority")).unwrap();
        bot(&store, "261204-b0rw", "p", "nightwatch");
        let cfg = BotConfig { max_running_tasks: 1, ..Default::default() };
        task(&store, "261204-busy", "p", "nightwatch");
        add_activity(&store, "261204-busy", "agent", None);
        for id in ["261204-new1", "261204-new2", "261204-rw01", "261204-rw02"] {
            task(&store, id, "p", "nightwatch");
        }
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let ask = |id: &str, round: i64| futures::executor::block_on(check_round_slot(&store, &configs, id, round, &sink)).unwrap();
        assert_eq!(ask("261204-new1", 1).place, 1);
        assert_eq!(ask("261204-new2", 1).place, 2);
        assert_eq!(ask("261204-rw01", 2).place, 1, "rework round takes the head over new first rounds");
        assert_eq!(ask("261204-rw02", 2).place, 2, "FIFO among rework rounds");
        let new1 = ask("261204-new1", 1);
        assert_eq!(new1.place, 3, "cap is still full and new1 waits behind rework");
        assert!(new1.reason.contains("3rd in line") && new1.reason.contains("1 running, at most 1"), "{}", new1.reason);
        assert!(ask("261204-rw01", 2).started == false, "rework still waits while the cap is occupied");
    }
