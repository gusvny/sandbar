    use super::*;

    #[test]
    fn a_subscription_row_round_trips_through_the_store() {
        let store = Store::open(&crate::test_dir("subs-round-trip")).unwrap();
        let s = bot(&store, "261204-b0t1", "p", "nightwatch");
        let cfg = BotConfig::default();
        let now = at("2026-12-04T02:00:00Z");
        let row = time_sub(&store, &s, &cfg, now, json!({"mode": "interval", "seconds": 900}), "look", false);
        let got = store.subscription(&row.id).unwrap().unwrap();
        assert_eq!(got.session_id, s.id);
        assert_eq!(got.source["kind"], "time");
        assert_eq!(got.condition["seconds"], 900);
        assert_eq!(got.prompt, "look");
        assert_eq!(got.created_by, "host");
        assert_eq!(got.once, false);
        assert_eq!(got.next_due_at.as_deref(), Some("2026-12-04T02:15:00Z"));
        assert!(got.expires_at.is_some());
        assert_eq!(store.subscriptions_of(&s.id).unwrap().len(), 1);
        assert!(got.open_event_ids.is_empty(), "nothing is unfinished until the source reads a row that is");
        let mut with_open = got.clone();
        with_open.open_event_ids = vec![7, 11];
        store.update_subscription(&with_open).unwrap();
        assert_eq!(store.subscription(&row.id).unwrap().unwrap().open_event_ids, vec![7, 11]);
    }

    #[test]
    fn expiry_closes_a_subscription_and_a_one_shot_deletes_itself() {
        let store = Store::open(&crate::test_dir("subs-expiry-once")).unwrap();
        let s = bot(&store, "261204-b0t2", "p", "nightwatch");
        let cfg = BotConfig::default();
        let now = at("2026-12-04T02:00:00Z");
        let mut expired = time_sub(&store, &s, &cfg, now, json!({"mode": "interval", "seconds": 900}), "look", false);
        expired.expires_at = Some(fmt_at(now - ChronoDuration::seconds(1)));
        store.update_subscription(&expired).unwrap();
        let oneshot = time_sub(&store, &s, &cfg, now, json!({"mode": "delay", "seconds": 60}), "once", true);
        let configs = BTreeMap::from([("p".to_owned(), cfg.clone())]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, now, &configs, &sink)).unwrap();
        assert_eq!(report.expired, 1, "{report:?}");
        assert!(!store.subscription(&expired.id).unwrap().unwrap().active, "the expired row is closed");
        assert!(store.subscription(&oneshot.id).unwrap().is_some(), "not due yet, so it stays");
        let later = now + ChronoDuration::seconds(61);
        let report = futures::executor::block_on(tick(&store, later, &configs, &sink)).unwrap();
        assert_eq!(report.fired, 1, "{report:?}");
        assert!(store.subscription(&oneshot.id).unwrap().is_none(), "a one-shot deletes itself after its round");
    }

    #[test]
    fn a_session_holds_at_most_the_configured_number_of_subscriptions() {
        let store = Store::open(&crate::test_dir("subs-count")).unwrap();
        let s = bot(&store, "261204-b0t3", "p", "nightwatch");
        let cfg = BotConfig { max_subscriptions: 2, ..Default::default() };
        let now = at("2026-12-04T02:00:00Z");
        for _ in 0..2 {
            time_sub(&store, &s, &cfg, now, json!({"mode": "interval", "seconds": 900}), "look", false);
        }
        let e = create(&store, &s, &cfg, now, CreateRequest { source: json!({"kind": "time"}), condition: json!({"mode": "interval", "seconds": 900}), prompt: "third".into(), created_by: "host".into(), expires_at: None, once: false }).unwrap_err();
        assert!(e.contains("limit is 2"), "{e}");
    }

    #[test]
    fn ending_a_session_closes_its_subscriptions() {
        let store = Store::open(&crate::test_dir("subs-session-end")).unwrap();
        let s = bot(&store, "261204-b0t4", "p", "nightwatch");
        let cfg = BotConfig::default();
        let now = at("2026-12-04T02:00:00Z");
        let row = time_sub(&store, &s, &cfg, now, json!({"mode": "interval", "seconds": 900}), "look", false);
        assert!(store.end_session(&s.id).unwrap());
        let got = store.subscription(&row.id).unwrap().unwrap();
        assert!(!got.active && got.state == "closed", "an ended session closes its subscriptions");
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(1000), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 0);
        assert!(sink.rounds().is_empty(), "an ended session is never woken");
    }

    #[test]
    fn a_due_time_subscription_starts_exactly_one_round_and_advances() {
        let store = Store::open(&crate::test_dir("subs-due")).unwrap();
        let s = bot(&store, "261204-b0t5", "p", "nightwatch");
        let cfg = BotConfig::default();
        let now = at("2026-12-04T02:00:00Z");
        let row = time_sub(&store, &s, &cfg, now, json!({"mode": "interval", "seconds": 900}), "the whole fault suite is green", false);
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let due = now + ChronoDuration::seconds(900);
        let report = futures::executor::block_on(tick(&store, due, &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.late), (1, 0), "{report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1);
        assert!(rounds[0].1.contains("⏰ fault-suite"), "{}", rounds[0].1);
        assert!(rounds[0].1.contains("the whole fault suite is green"));
        let source = sink.sources();
        assert_eq!(source.len(), 1);
        assert_eq!(source[0].1["kind"].as_str(), Some("time"));
        assert_eq!(source[0].1["subscription"].as_str(), Some(row.id.as_str()));
        assert_eq!(source[0].1["condition"].as_str(), Some("interval"));
        assert_eq!(source[0].1["coalesced"].as_i64(), Some(1));
        assert_eq!(store.subscription(&row.id).unwrap().unwrap().next_due_at.as_deref(), Some("2026-12-04T02:30:00Z"));
        let report = futures::executor::block_on(tick(&store, due + ChronoDuration::seconds(1), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 0);
        assert_eq!(sink.rounds().len(), 1, "exactly one round per due time");
    }

    #[test]
    fn a_busy_session_coalesces_n_fires_into_one_round_that_says_n() {
        let store = Store::open(&crate::test_dir("subs-coalesce")).unwrap();
        let s = bot(&store, "261204-b0t6", "p", "nightwatch");
        let cfg = BotConfig::default();
        let t0 = at("2026-12-04T02:00:00Z");
        time_sub(&store, &s, &cfg, t0, json!({"mode": "interval", "seconds": 60}), "look", false);
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        sink.busy.lock().unwrap().insert(s.id.clone());
        let mut now = t0;
        for _ in 0..3 {
            now = now + ChronoDuration::seconds(60);
            let r = futures::executor::block_on(tick(&store, now, &configs, &sink)).unwrap();
            assert_eq!(r.coalesced, 1, "{r:?}");
        }
        assert!(sink.rounds().is_empty(), "nothing runs while the session is busy");
        sink.busy.lock().unwrap().clear();
        now = now + ChronoDuration::seconds(60);
        let r = futures::executor::block_on(tick(&store, now, &configs, &sink)).unwrap();
        assert_eq!(r.fired, 1, "{r:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1, "N fires, one later round");
        assert!(rounds[0].1.contains("fired 3 times"), "the round says how many: {}", rounds[0].1);
        let source = sink.sources();
        assert_eq!(source.len(), 1);
        assert_eq!(source[0].1["condition"].as_str(), Some("interval"));
        assert_eq!(source[0].1["coalesced"].as_i64(), Some(3), "the coalesced count is in the source, not only in the prose");
    }

    #[test]
    fn a_busy_time_fire_runs_when_the_session_frees_not_at_the_next_occurrence() {
        let store = Store::open(&crate::test_dir("subs-busy-frees")).unwrap();
        let s = bot(&store, "261204-b0tq", "p", "nightwatch");
        let cfg = BotConfig::default();
        let t0 = at("2026-12-04T02:00:00Z");
        let mut row = time_sub(&store, &s, &cfg, t0, json!({"mode": "interval", "seconds": 86400}), "the whole fault suite is green", false);
        row.next_due_at = Some("2026-12-04T03:00:00Z".into());
        store.update_subscription(&row).unwrap();
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        sink.busy.lock().unwrap().insert(s.id.clone());
        let report = futures::executor::block_on(tick(&store, at("2026-12-04T03:00:05Z"), &configs, &sink)).unwrap();
        assert_eq!(report.coalesced, 1, "{report:?}");
        let got = store.subscription(&row.id).unwrap().unwrap();
        assert_eq!(got.coalesced, 1, "the fire is owed");
        assert_eq!(got.next_due_at.as_deref(), Some("2026-12-05T03:00:05Z"), "the next occurrence is scheduled");
        let report = futures::executor::block_on(tick(&store, at("2026-12-04T03:00:15Z"), &configs, &sink)).unwrap();
        assert_eq!(report.coalesced, 1, "{report:?}");
        let got = store.subscription(&row.id).unwrap().unwrap();
        assert_eq!(got.coalesced, 1, "a retry does not count another fire");
        assert_eq!(got.next_due_at.as_deref(), Some("2026-12-05T03:00:05Z"), "a retry does not move the schedule");
        sink.busy.lock().unwrap().clear();
        let report = futures::executor::block_on(tick(&store, at("2026-12-04T03:00:35Z"), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 1, "the busy fire is delivered as soon as the session frees: {report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1, "one later round: {rounds:?}");
        assert!(rounds[0].1.contains("⏰ fault-suite") && rounds[0].1.contains("the whole fault suite is green"), "{}", rounds[0].1);
        assert_eq!(store.subscription(&row.id).unwrap().unwrap().coalesced, 0, "the owed fire is consumed");
    }

    #[test]
    fn a_restart_that_finds_the_session_busy_still_delivers_the_owed_fire_when_it_frees() {
        let store = Store::open(&crate::test_dir("subs-recover-busy-frees")).unwrap();
        let s = bot(&store, "261204-b0tr", "p", "nightwatch");
        let cfg = BotConfig::default();
        let t0 = at("2026-12-04T02:00:00Z");
        let mut row = time_sub(&store, &s, &cfg, t0, json!({"mode": "interval", "seconds": 86400}), "look", false);
        row.next_due_at = Some("2026-12-04T03:00:00Z".into());
        store.update_subscription(&row).unwrap();
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        sink.busy.lock().unwrap().insert(s.id.clone());
        let report = futures::executor::block_on(recover(&store, at("2026-12-04T03:00:05Z"), &configs, &sink)).unwrap();
        assert_eq!(report.coalesced, 1, "{report:?}");
        let got = store.subscription(&row.id).unwrap().unwrap();
        assert_eq!(got.coalesced, 1, "the owed fire survives the restart");
        assert_eq!(got.next_due_at.as_deref(), Some("2026-12-05T03:00:05Z"));
        sink.busy.lock().unwrap().clear();
        let report = futures::executor::block_on(tick(&store, at("2026-12-04T03:00:35Z"), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 1, "the owed fire runs as soon as the session frees: {report:?}");
        assert_eq!(sink.rounds().len(), 1, "one later round: {:?}", sink.rounds());
    }

    #[test]
    fn a_fire_whose_delivery_fails_is_counted_once_not_twice() {
        let store = Store::open(&crate::test_dir("subs-deliver-fails")).unwrap();
        let s = bot(&store, "261204-b0tp", "p", "nightwatch");
        let cfg = BotConfig::default();
        let t0 = at("2026-12-04T02:00:00Z");
        let row = time_sub(&store, &s, &cfg, t0, json!({"mode": "interval", "seconds": 60}), "the whole fault suite is green", false);
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        sink.refuse.lock().unwrap().insert(s.id.clone());
        let mut now = t0;
        for expected in [1i64, 2] {
            now = now + ChronoDuration::seconds(60);
            let r = futures::executor::block_on(tick(&store, now, &configs, &sink)).unwrap();
            assert_eq!(r.coalesced, 1, "{r:?}");
            assert_eq!(
                store.subscription(&row.id).unwrap().unwrap().coalesced,
                expected,
                "after the fire at {} the row owes exactly {expected} fire(s), not more",
                fmt_at(now)
            );
        }
        assert!(sink.rounds().is_empty(), "nothing ran");
        sink.refuse.lock().unwrap().clear();
        now = now + ChronoDuration::seconds(60);
        let r = futures::executor::block_on(tick(&store, now, &configs, &sink)).unwrap();
        assert_eq!(r.fired, 1, "{r:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1, "the fires are one round: {rounds:?}");
        assert!(rounds[0].1.contains("⏰ fault-suite") && rounds[0].1.contains("the whole fault suite is green"), "{}", rounds[0].1);
        assert!(rounds[0].1.contains("fired 2 times"), "the round says how many fires it stands for: {}", rounds[0].1);
        assert!(!rounds[0].1.contains("fired 3 times"), "a fire is never counted twice: {}", rounds[0].1);
        assert_eq!(store.subscription(&row.id).unwrap().unwrap().coalesced, 0, "the owed count is consumed");
    }

    #[test]
    fn a_restart_fires_a_five_minute_miss_late_and_records_a_two_hour_one_as_missed() {
        let store = Store::open(&crate::test_dir("subs-restart-time")).unwrap();
        let cfg = BotConfig::default();
        let t0 = at("2026-12-04T02:00:00Z");
        let s = bot(&store, "261204-b0t7", "p", "nightwatch");
        let short = time_sub(&store, &s, &cfg, t0, json!({"mode": "interval", "seconds": 3600}), "late one", false);
        let configs = BTreeMap::from([("p".to_owned(), cfg.clone())]);
        let sink = Recorded::default();
        let restart = at("2026-12-04T03:05:00Z");
        let report = futures::executor::block_on(recover(&store, restart, &configs, &sink)).unwrap();
        assert_eq!((report.late, report.missed), (1, 0), "{report:?}");
        assert_eq!(sink.rounds().len(), 1, "the five-minute miss starts one late round");
        assert!(sink.rounds()[0].1.contains("late one"), "{}", sink.rounds()[0].1);
        assert_eq!(store.subscription(&short.id).unwrap().unwrap().state, "active");

        let s2 = bot(&store, "261204-b0t8", "p", "otherwatch");
        let mut old = time_sub(&store, &s2, &cfg, t0, json!({"mode": "interval", "seconds": 3600}), "old", false);
        old.next_due_at = Some("2026-12-04T01:00:00Z".into());
        store.update_subscription(&old).unwrap();
        let sink2 = Recorded::default();
        let report = futures::executor::block_on(recover(&store, at("2026-12-04T03:05:00Z"), &configs, &sink2)).unwrap();
        assert_eq!(report.missed, 1, "{report:?}");
        assert!(store.subscription_logs_of(&s2.id).unwrap().iter().any(|l| l.outcome == "missed" && l.subscription_id.as_deref() == Some(old.id.as_str())));
        assert!(sink2.rounds().iter().all(|(sid, _)| sid != &s2.id), "an old miss is not fired");
    }

    #[test]
    fn a_task_that_starts_waiting_wakes_the_owning_bot_and_not_another() {
        let store = Store::open(&crate::test_dir("subs-task-wait")).unwrap();
        let owner = bot(&store, "261204-b0t9", "p", "nightwatch");
        let other = bot(&store, "261204-b0ta", "p", "otherwatch");
        let cfg = BotConfig::default();
        let now = at("2026-12-04T02:00:00Z");
        task_sub(&store, &owner, &cfg, now, "waiting");
        task_sub(&store, &other, &cfg, now, "waiting");
        task(&store, "261204-tA01", "p", "nightwatch");
        task(&store, "261204-tB01", "p", "otherwatch");
        add_activity(&store, "261204-tA01", "approval", None);
        add_activity(&store, "261204-tB01", "approval", None);
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 2, "each bot's own task wakes it once: {report:?}");
        let rounds = sink.rounds();
        let night = rounds.iter().find(|(sid, _)| sid == &owner.id).unwrap();
        let other_round = rounds.iter().find(|(sid, _)| sid == &other.id).unwrap();
        assert!(night.1.contains("261204-tA01 stopped and waits") && !night.1.contains("261204-tB01"), "{}", night.1);
        assert!(other_round.1.contains("261204-tB01") && !other_round.1.contains("261204-tA01"), "{}", other_round.1);
    }

    #[test]
    fn a_signed_task_is_no_wait_and_a_blocking_one_wakes_the_bot() {
        let d = crate::test_dir("subs-bot-signing");
        let store = Store::open(&d).unwrap();
        let s = bot(&store, "261205-b0tS", "p", "nightwatch");
        let cfg = BotConfig::default();
        let now = at("2026-12-05T02:00:00Z");
        task_sub(&store, &s, &cfg, now, "waiting");
        task(&store, "261205-sgn1", "p", "nightwatch");
        task(&store, "261205-blk1", "p", "nightwatch");
        add_activity(&store, "261205-sgn1", "review", Some("done"));
        add_activity(&store, "261205-blk1", "review", Some("done"));
        let ctx = crate::activities::Ctx { store: store.clone(), events: crate::events::EventLog::new(), gateway: crate::gateway::Gateway::new("http://127.0.0.1:1"), gateway_proxy: String::new(), data_dir: d.clone() };
        let out = crate::activities::sign_as_owner(&ctx, &crate::types::SigningIn { task: "261205-sgn1".into(), verifications: Vec::new() }).unwrap();
        assert_eq!(out.signed_by.as_deref(), Some("nightwatch"), "the control plane signed in the bot's name");
        let signed = store.activities_of("261205-sgn1").unwrap().into_iter().find(|a| a.kind == "approval").unwrap();
        assert!(!TaskEvent::Waiting.matches(&signed.kind, signed.status.as_deref()), "a decided approval row is not a wait");
        add_activity(&store, "261205-blk1", "approval", None);
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 1, "the blocking wait wakes the bot once; the signed task is no wait: {report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1);
        assert!(rounds[0].1.contains("261205-blk1 stopped and waits") && !rounds[0].1.contains("261205-sgn1"), "{}", rounds[0].1);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_red_verification_wakes_once_not_once_per_red_row() {
        let store = Store::open(&crate::test_dir("subs-task-red")).unwrap();
        let s = bot(&store, "261204-b0tb", "p", "nightwatch");
        let cfg = BotConfig::default();
        let now = at("2026-12-04T02:00:00Z");
        task_sub(&store, &s, &cfg, now, "verification_red");
        task(&store, "261204-tA02", "p", "nightwatch");
        add_activity(&store, "261204-tA02", "verify:tests", Some("red"));
        add_activity(&store, "261204-tA02", "verify:secrets", Some("red"));
        add_activity(&store, "261204-tA02", "verify:frontend", Some("red"));
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 1, "{report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1);
        assert!(rounds[0].1.contains("261204-tA02 verification red"));
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(10), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 0);
    }

    #[test]
    fn a_landing_completion_wakes_for_green_already_landed_and_both_failures() {
        let store = Store::open(&crate::test_dir("subs-task-landed")).unwrap();
        let s = bot(&store, "261204-b0tm", "p", "nightwatch");
        let cfg = BotConfig { max_running_tasks: 100, ..Default::default() };
        let now = at("2026-12-04T02:00:00Z");
        task_sub(&store, &s, &cfg, now, "landed");
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        task(&store, "261204-tL00", "p", "nightwatch");
        add_activity(&store, "261204-tL00", "land", Some("started"));
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 0, "a started landing is not a completion: {report:?}");
        assert!(sink.rounds().is_empty());
        for (i, status) in ["green", "already-landed", "error", "stale-base"].iter().enumerate() {
            let task_id = format!("261204-tL0{}", i + 1);
            task(&store, &task_id, "p", "nightwatch");
            add_activity(&store, &task_id, "land", Some(status));
            let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(10 * (i as i64 + 1)), &configs, &sink)).unwrap();
            assert_eq!(report.fired, 1, "a {status} landing did not wake the bot: {report:?}");
            let rounds = sink.rounds();
            assert_eq!(rounds.len(), i + 1, "{status}");
            let text = &rounds.last().unwrap().1;
            assert!(text.contains(&format!("📋 {task_id} landing completed")), "{status}: {text}");
        }
    }

    #[test]
    fn a_merge_ticket_wakes_landed_when_its_merge_row_ends_green_and_only_once() {
        let store = Store::open(&crate::test_dir("subs-merge-landed-once")).unwrap();
        let s = bot(&store, "261208-b0mL", "p", "nightwatch");
        let cfg = BotConfig::default();
        let now = at("2026-12-08T02:00:00Z");
        task_sub(&store, &s, &cfg, now, "landed");
        merge_ticket(&store, "261208-mErG", "p", "nightwatch");
        add_activity(&store, "261208-mErG", "merge", Some("green"));
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 1, "the merge ticket's green merge is a landing: {report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1);
        assert!(rounds[0].1.contains("📋 261208-mErG landing completed"), "{}", rounds[0].1);
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(10), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 0, "the same merge row wakes once, not on every tick: {report:?}");
        assert_eq!(sink.rounds().len(), 1);
    }

    #[test]
    fn an_open_merge_row_is_held_and_fires_landed_when_it_ends_green() {
        let store = Store::open(&crate::test_dir("subs-merge-landed-open")).unwrap();
        let s = bot(&store, "261208-b0mO", "p", "nightwatch");
        let cfg = BotConfig::default();
        let now = at("2026-12-08T02:00:00Z");
        let sub = task_sub(&store, &s, &cfg, now, "landed");
        merge_ticket(&store, "261208-mErO", "p", "nightwatch");
        let act = open_activity(&store, "261208-mErO", "merge");
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 0, "an open merge row is not a landing yet: {report:?}");
        assert!(sink.rounds().is_empty());
        assert!(store.subscription(&sub.id).unwrap().unwrap().open_event_ids.contains(&act), "the unfinished merge row is kept and looked at again");
        store.finish_activity(act, 0.1, "green", None, None).unwrap();
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(10), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 1, "the held merge row wakes the bot when it ends green: {report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1);
        assert!(rounds[0].1.contains("📋 261208-mErO landing completed"), "{}", rounds[0].1);
    }

    #[test]
    fn a_merge_row_that_ends_red_never_wakes_landed() {
        let store = Store::open(&crate::test_dir("subs-merge-landed-red")).unwrap();
        let s = bot(&store, "261208-b0mR", "p", "nightwatch");
        let cfg = BotConfig::default();
        let now = at("2026-12-08T02:00:00Z");
        task_sub(&store, &s, &cfg, now, "landed");
        merge_ticket(&store, "261208-mErR", "p", "nightwatch");
        add_activity(&store, "261208-mErR", "merge", Some("error"));
        add_activity(&store, "261208-mErR", "approval", Some("approved"));
        add_activity(&store, "261208-mErR", "close", Some("completed"));
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 0, "a merge row that did not fast-forward is not a landing: {report:?}");
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(10), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 0, "and it never becomes one: {report:?}");
        assert!(sink.rounds().is_empty());
    }

    #[test]
    fn a_task_with_no_land_or_merge_row_never_wakes_landed() {
        let store = Store::open(&crate::test_dir("subs-merge-landed-none")).unwrap();
        let s = bot(&store, "261208-b0mN", "p", "nightwatch");
        let cfg = BotConfig::default();
        let now = at("2026-12-08T02:00:00Z");
        create(
            &store,
            &s,
            &cfg,
            now,
            CreateRequest {
                source: json!({"kind": "task"}),
                condition: json!({"event": "landed", "owned_only": false}),
                prompt: "look and reopen what it broke".into(),
                created_by: "host".into(),
                expires_at: None,
                once: false,
            },
        )
        .unwrap();
        person_task(&store, "261208-pErS", "p");
        add_activity(&store, "261208-pErS", "approval", Some("approved"));
        add_activity(&store, "261208-pErS", "close", Some("completed"));
        add_activity(&store, "261208-pErS", "verify:tests", Some("green"));
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 0, "only a land or a merge row completes a landing: {report:?}");
        assert!(sink.rounds().is_empty());
    }

    #[test]
    fn a_merge_ticket_that_stops_for_its_bot_still_wakes_waiting() {
        let store = Store::open(&crate::test_dir("subs-merge-waiting")).unwrap();
        let s = bot(&store, "261208-b0mW", "p", "nightwatch");
        let cfg = BotConfig::default();
        let now = at("2026-12-08T02:00:00Z");
        task_sub(&store, &s, &cfg, now, "waiting");
        merge_ticket(&store, "261208-mErW", "p", "nightwatch");
        add_activity(&store, "261208-mErW", "merge", Some("error"));
        add_activity(&store, "261208-mErW", "approval", None);
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 1, "a merge ticket stopped for its bot is still a wait: {report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1);
        assert!(rounds[0].1.contains("📋 261208-mErW stopped and waits"), "{}", rounds[0].1);
    }

    #[test]
    fn a_bot_whose_day_is_far_past_the_old_ceiling_is_woken_normally_and_nothing_is_written_or_logged_about_it() {
        let store = Store::open(&crate::test_dir("subs-budget")).unwrap();
        let s = bot(&store, "261204-b0tc", "p", "nightwatch");
        let cfg = BotConfig::default();
        let now = at("2026-12-06T02:00:00Z");
        time_sub(&store, &s, &cfg, now, json!({"mode": "interval", "seconds": 900}), "look", false);
        spend(&store, &s.id, now, ORCA_DAY_TOKENS);
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let due = now + ChronoDuration::seconds(900);
        let report = futures::executor::block_on(tick(&store, due, &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.late, report.missed, report.blocked), (1, 0, 0, 0), "a subscription fires on its condition, whatever the bot has spent: {report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1, "one round: {rounds:?}");
        assert!(rounds[0].1.contains("⏰ fault-suite") && rounds[0].1.contains("look"), "the ordinary round: {}", rounds[0].1);
        assert!(!rounds[0].1.contains("fired late"), "nothing held it, so it is not late: {}", rounds[0].1);
        assert!(sink.notices().is_empty(), "no line about the day's spend is written: {:?}", sink.notices());
        assert!(!store.subscription_logs_of(&s.id).unwrap().iter().any(|l| l.outcome == "budget-spent"), "no budget-spent row is written: {:?}", store.subscription_logs_of(&s.id).unwrap());
        assert_eq!(store.bot_day_tokens(&s.id, &day_of(due)).unwrap(), ORCA_DAY_TOKENS, "the day's spend is still counted: a receipt, never a gate");
        let report = futures::executor::block_on(tick(&store, due + ChronoDuration::seconds(900), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 1, "the next occurrence the same day runs too: {report:?}");
        assert_eq!(sink.rounds().len(), 2);
    }

    #[test]
    fn a_person_sets_or_clears_a_goal_and_a_bot_cannot_change_its_own() {
        let store = Store::open(&crate::test_dir("subs-bot-goal")).unwrap();
        let s = bot(&store, "261205-g0aL", "p", "nightwatch");
        assert_eq!(store.bot_by_name("p", "nightwatch").unwrap().unwrap().bot_goal.as_deref(), Some("watch"), "the fixture starts with a goal");

        assert_eq!(set_goal(&store, &s, "  daily: the whole fault suite green  ", "host").unwrap(), Some("daily: the whole fault suite green".to_owned()));
        assert_eq!(store.bot_by_name("p", "nightwatch").unwrap().unwrap().bot_goal.as_deref(), Some("daily: the whole fault suite green"));

        let e = set_goal(&store, &s, "something else", "nightwatch").unwrap_err();
        assert!(e.contains("cannot change its own goal"), "{e}");
        assert_eq!(store.bot_by_name("p", "nightwatch").unwrap().unwrap().bot_goal.as_deref(), Some("daily: the whole fault suite green"), "the refused change changed nothing");

        assert_eq!(set_goal(&store, &s, "", "host").unwrap(), None);
        assert_eq!(store.bot_by_name("p", "nightwatch").unwrap().unwrap().bot_goal, None, "a cleared goal is NULL");
        assert_eq!(set_goal(&store, &s, "   ", "host").unwrap(), None, "spaces are no goal either");
    }

    #[test]
    fn a_goal_brings_no_subscription_and_landed_stays_one_a_bot_makes_itself() {
        let store = Store::open(&crate::test_dir("subs-goal-events")).unwrap();
        let s = bot(&store, "261208-g0a1", "p", "nightwatch");
        let cfg = BotConfig::default();
        let now = at("2026-12-08T02:00:00Z");
        assert!(store.subscriptions_of(&s.id).unwrap().is_empty(), "a goal alone wakes nobody through a subscription: the control plane wakes the owner of a waiting task itself");
        for event in ["landed", "verification_red", "waiting"] {
            let req = CreateRequest { source: json!({"kind": "task"}), condition: json!({"event": event, "owned_only": true}), prompt: "say what landed".to_owned(), created_by: "nightwatch".to_owned(), expires_at: None, once: false };
            let row = create(&store, &s, &cfg, now, req).unwrap_or_else(|e| panic!("{event} is still a subscription a bot makes itself: {e}"));
            assert_eq!(row.condition["event"], json!(event));
        }
        assert_eq!(store.subscriptions_of(&s.id).unwrap().len(), 3, "three made by hand, none by the goal");
    }
