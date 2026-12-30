    use super::*;
    use super::super::{DEFAULT_LANDED_PROMPT, DEFAULT_VERIFICATION_RED_PROMPT, backfill_default_task_subscriptions, ensure_default_task_subscriptions};
    use super::super::defaults::ensure_default_task_subscriptions_with_limit;

    fn default_task_events(store: &Store, session_id: &str) -> Vec<String> {
        let mut events: Vec<String> = store
            .subscriptions_of(session_id)
            .unwrap()
            .into_iter()
            .filter(|s| s.active && s.source["kind"] == "task")
            .map(|s| s.condition["event"].as_str().unwrap().to_owned())
            .collect();
        events.sort();
        events
    }

    #[test]
    fn a_bot_session_gets_exactly_one_of_each_default_and_repeated_ensure_is_idempotent() {
        let store = Store::open(&crate::test_dir("subs-default-ensure")).unwrap();
        let s = bot(&store, "261229-bD01", "p", "nightwatch");
        assert_eq!(ensure_default_task_subscriptions(&store, &s).unwrap(), 2);
        assert_eq!(ensure_default_task_subscriptions(&store, &s).unwrap(), 0);
        assert_eq!(default_task_events(&store, &s.id), vec!["landed".to_owned(), "verification_red".to_owned()]);
        for row in store.subscriptions_of(&s.id).unwrap() {
            assert_eq!(row.condition["owned_only"], true);
            assert_eq!(row.created_by, "host");
            assert!(row.expires_at.is_none(), "a default lives as long as its bot session");
            assert_eq!(row.state, "active");
            match row.condition["event"].as_str() {
                Some("landed") => assert_eq!(row.prompt, DEFAULT_LANDED_PROMPT),
                Some("verification_red") => assert_eq!(row.prompt, DEFAULT_VERIFICATION_RED_PROMPT),
                other => panic!("unexpected default event {other:?}"),
            }
        }
        store.end_session(&s.id).unwrap();
        assert!(store.subscriptions_of(&s.id).unwrap().iter().all(|r| !r.active && r.state == "closed"));
    }

    #[test]
    fn an_existing_landed_subscription_any_owned_only_and_key_order_is_kept_without_duplicates() {
        let store = Store::open(&crate::test_dir("subs-default-dedupe")).unwrap();
        let s = bot(&store, "261229-bD02", "p", "nightwatch");
        let cfg = BotConfig::default();
        let now = at("2026-12-29T02:00:00Z");
        let existing = create(
            &store,
            &s,
            &cfg,
            now,
            CreateRequest {
                source: json!({"kind": "task"}),
                condition: json!({"owned_only": false, "event": "landed"}),
                prompt: "my own landing line".into(),
                created_by: s.bot_name.clone().unwrap(),
                expires_at: None,
                once: false,
            },
        )
        .unwrap();
        assert_eq!(ensure_default_task_subscriptions(&store, &s).unwrap(), 1);
        assert_eq!(default_task_events(&store, &s.id), vec!["landed".to_owned(), "verification_red".to_owned()]);
        let kept = store.subscription(&existing.id).unwrap().unwrap();
        assert!(kept.active);
        assert_eq!(kept.prompt, "my own landing line");
        assert_eq!(kept.condition["owned_only"], false);
    }

    #[test]
    fn non_bot_and_ended_sessions_get_no_defaults() {
        let store = Store::open(&crate::test_dir("subs-default-non-bot")).unwrap();
        let p = person(&store, "261229-cH01", "p");
        assert_eq!(ensure_default_task_subscriptions(&store, &p).unwrap(), 0);
        assert!(store.subscriptions_of(&p.id).unwrap().is_empty());
        let mut ended = bot(&store, "261229-bD03", "p", "endedbot");
        store.end_session(&ended.id).unwrap();
        ended = store.session(&ended.id).unwrap().unwrap();
        assert_eq!(ensure_default_task_subscriptions(&store, &ended).unwrap(), 0);
        assert!(store.subscriptions_of(&ended.id).unwrap().is_empty());
        assert_eq!(backfill_default_task_subscriptions(&store).unwrap(), 0);
        assert!(store.subscriptions_of(&p.id).unwrap().is_empty());
    }

    #[test]
    fn backfill_heals_open_bot_sessions_idempotently() {
        let store = Store::open(&crate::test_dir("subs-default-backfill")).unwrap();
        let a = bot(&store, "261229-bD04", "p", "nightwatch");
        let b = bot(&store, "261229-bD05", "p", "otter");
        let closed = bot(&store, "261229-bD06", "p", "gull");
        store.end_session(&closed.id).unwrap();
        person(&store, "261229-cH02", "p");
        assert_eq!(backfill_default_task_subscriptions(&store).unwrap(), 4);
        assert_eq!(default_task_events(&store, &a.id), vec!["landed".to_owned(), "verification_red".to_owned()]);
        assert_eq!(default_task_events(&store, &b.id), vec!["landed".to_owned(), "verification_red".to_owned()]);
        assert!(store.subscriptions_of(&closed.id).unwrap().is_empty());
        assert_eq!(backfill_default_task_subscriptions(&store).unwrap(), 0);
        assert_eq!(store.active_subscription_count(&a.id).unwrap(), 2);
        assert_eq!(store.active_subscription_count(&b.id).unwrap(), 2);
    }

    #[test]
    fn defaults_respect_the_session_subscription_cap() {
        let store = Store::open(&crate::test_dir("subs-default-cap")).unwrap();
        let s = bot(&store, "261229-bD07", "p", "nightwatch");
        assert_eq!(ensure_default_task_subscriptions_with_limit(&store, &s, 1).unwrap(), 1);
        assert_eq!(default_task_events(&store, &s.id), vec!["landed".to_owned()]);
        let full = bot(&store, "261229-bD08", "p", "otter");
        let cfg = BotConfig::default();
        for i in 0..DEFAULT_MAX_SUBSCRIPTIONS {
            time_sub(&store, &full, &cfg, at("2026-12-29T02:00:00Z"), json!({"mode": "interval", "seconds": 3600}), &format!("look {i}"), false);
        }
        assert_eq!(ensure_default_task_subscriptions(&store, &full).unwrap(), 0);
        assert_eq!(store.active_subscription_count(&full.id).unwrap(), DEFAULT_MAX_SUBSCRIPTIONS);
    }

    #[tokio::test]
    async fn a_reopen_moves_subscriptions_and_heals_missing_defaults_once() {
        let store = Store::open(&crate::test_dir("subs-default-reopen")).unwrap();
        let s = bot(&store, "261229-bD09", "p", "nightwatch");
        let cfg = BotConfig::default();
        let now = at("2026-12-29T02:00:00Z");
        create(
            &store,
            &s,
            &cfg,
            now,
            CreateRequest {
                source: json!({"kind": "task"}),
                condition: json!({"event": "landed", "owned_only": true}),
                prompt: "custom landed line".into(),
                created_by: "host".into(),
                expires_at: None,
                once: false,
            },
        )
        .unwrap();
        let sink = Recorded::default();
        sink.writes_hand_over(&s.id, "notes");
        let new = crate::reopen::run(&store, &sink, &s, None, crate::reopen::StaleReason::Person, now + ChronoDuration::hours(1)).await.unwrap();
        assert_eq!(default_task_events(&store, &new.id), vec!["landed".to_owned(), "verification_red".to_owned()]);
        assert_eq!(ensure_default_task_subscriptions(&store, &new).unwrap(), 0);
        assert_eq!(store.active_subscription_count(&new.id).unwrap(), 2);
        let rows = store.subscriptions_of(&new.id).unwrap();
        assert_eq!(rows.iter().find(|r| r.condition["event"] == "landed").unwrap().prompt, "custom landed line");
    }

    #[test]
    fn a_bot_with_only_default_landed_subscription_wakes_for_its_land_only_green_landing_and_not_anothers() {
        let store = Store::open(&crate::test_dir("subs-default-land-only")).unwrap();
        let s = bot(&store, "261229-bD10", "p", "Sailfish");
        ensure_default_task_subscriptions(&store, &s).unwrap();
        let now = at("2026-12-29T02:00:00Z");
        task(&store, "261229-wOp0", "p", "otherbot");
        let (other_land, _) = store.start_land_activity("261229-wOp0", Some(1)).unwrap();
        store.finish_land_activity(other_land, 2.0, "green", None).unwrap();
        let configs = BTreeMap::from([("p".to_owned(), BotConfig::default())]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 0, "another bot's landing never wakes this bot: {report:?}");
        assert!(sink.rounds().is_empty());

        task(&store, "261229-NS6U", "p", "Sailfish");
        let (mine_land, _) = store.start_land_activity("261229-NS6U", Some(1)).unwrap();
        store.finish_land_activity(mine_land, 2.0, "green", None).unwrap();
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(35), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 1, "land-only green landing wakes its owner with no manual subscribe: {report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1);
        assert_eq!(rounds[0].0, s.id);
        assert!(rounds[0].1.contains("261229-NS6U landing completed"), "{}", rounds[0].1);
        assert!(rounds[0].1.contains(DEFAULT_LANDED_PROMPT), "{}", rounds[0].1);
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(65), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 0, "the landing is not woken a second time: {report:?}");
        assert_eq!(sink.rounds().len(), 1);
    }
