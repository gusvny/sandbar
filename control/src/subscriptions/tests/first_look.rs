    use super::*;

    #[test]
    fn a_task_wake_that_coalesced_while_the_session_was_busy_is_delivered_once_when_the_session_frees() {
        let store = Store::open(&crate::test_dir("subs-task-coalesced-busy")).unwrap();
        let s = bot(&store, "261206-b0A1", "p", "orca");
        let cfg = BotConfig::default();
        let now = at("2026-12-05T17:56:00Z");
        let waiting = task_sub(&store, &s, &cfg, now, "waiting");
        task_sub(&store, &s, &cfg, now, "verification_red");
        for id in ["261205-1io6", "261205-TCDh", "261205-Npm1", "261205-NblY", "261205-bIE2"] {
            task(&store, id, "p", "orca");
        }
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        sink.busy.lock().unwrap().insert(s.id.clone());
        add_activity(&store, "261205-1io6", "approval", None);
        add_activity(&store, "261205-1io6", "verify:no-comments", Some("red"));
        let t = at("2026-12-05T23:36:43Z");
        let report = futures::executor::block_on(tick(&store, t, &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.late, report.coalesced), (0, 0, 2), "a wake that found the session busy is not counted as delivered: {report:?}");
        add_activity(&store, "261205-TCDh", "approval", None);
        add_activity(&store, "261205-Npm1", "approval", None);
        let report = futures::executor::block_on(tick(&store, t + ChronoDuration::seconds(30), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.coalesced), (0, 2), "{report:?}");
        assert!(sink.rounds().is_empty(), "nothing runs while the session is busy");
        let owed = store.subscription(&waiting.id).unwrap().unwrap();
        assert_eq!(owed.coalesced, 3, "the row keeps the fires");
        sink.busy.lock().unwrap().clear();
        let t = t + ChronoDuration::seconds(60);
        let report = futures::executor::block_on(tick(&store, t, &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.coalesced), (1, 1), "one wake per round: the second subscription waits for the next tick: {report:?}");
        let report = futures::executor::block_on(tick(&store, t + ChronoDuration::seconds(30), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.coalesced), (1, 0), "{report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 2, "two wakes, two rounds, each once: {rounds:?}");
        let stops = rounds.iter().find(|(_, text)| text.contains("stopped and waits")).expect("the waiting wake").1.clone();
        for id in ["261205-1io6", "261205-TCDh", "261205-Npm1"] {
            assert!(stops.contains(&format!("📋 {id} stopped and waits")), "every task in the batch is named: {stops}");
        }
        assert!(!stops.contains("261205-NblY") && !stops.contains("261205-bIE2"), "and nothing that did not stop: {stops}");
        assert!(stops.contains("fired 3 times") && stops.contains("one round"), "the batch is one wake that says how many fires it stands for: {stops}");
        let reds = rounds.iter().find(|(_, text)| text.contains("verification red")).expect("the red wake").1.clone();
        assert!(reds.contains("📋 261205-1io6 verification red") && !reds.contains("stopped and waits"), "{reds}");
        let sources = sink.sources();
        let waiting_source = sources.iter().find(|(_, s)| s["condition"] == json!("waiting")).expect("the waiting wake's source").1.clone();
        assert_eq!(waiting_source["kind"].as_str(), Some("task"));
        assert_eq!(waiting_source["subscription"].as_str(), Some(waiting.id.as_str()));
        assert_eq!(waiting_source["coalesced"].as_i64(), Some(3), "the batch keeps its count in the source");
        let red_source = sources.iter().find(|(_, s)| s["condition"] == json!("verification_red")).expect("the red wake's source").1.clone();
        assert_eq!(red_source["kind"].as_str(), Some("task"));
        assert_eq!(red_source["coalesced"].as_i64(), Some(1));
        let report = futures::executor::block_on(tick(&store, t + ChronoDuration::seconds(60), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.coalesced), (0, 0), "a wake that already reported is not repeated: {report:?}");
        assert_eq!(sink.rounds().len(), 2);
        assert_eq!(store.subscription(&waiting.id).unwrap().unwrap().coalesced, 0, "the owed batch is consumed");
    }

    #[test]
    fn a_task_wake_that_coalesced_while_the_session_was_busy_is_delivered_by_the_restart_not_left_for_a_later_tick() {
        let store = Store::open(&crate::test_dir("subs-task-coalesced-restart")).unwrap();
        let s = bot(&store, "261206-b0A2", "p", "orca");
        let cfg = BotConfig::default();
        let now = at("2026-12-05T17:56:00Z");
        let waiting = task_sub(&store, &s, &cfg, now, "waiting");
        for id in ["261205-1io6", "261205-TCDh"] {
            task(&store, id, "p", "orca");
        }
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 0, "nothing waits yet: {report:?}");
        sink.busy.lock().unwrap().insert(s.id.clone());
        add_activity(&store, "261205-1io6", "approval", None);
        add_activity(&store, "261205-TCDh", "approval", None);
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(35), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.coalesced), (0, 1), "{report:?}");
        assert!(sink.rounds().is_empty());
        assert_eq!(store.subscription(&waiting.id).unwrap().unwrap().coalesced, 2, "the fires are owed");
        sink.busy.lock().unwrap().clear();
        let report = futures::executor::block_on(recover(&store, now + ChronoDuration::seconds(3600), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.late, report.missed), (0, 1, 0), "the restart delivers the owed round itself, late, and records no miss: {report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1, "one round for the owed wake: {rounds:?}");
        assert!(rounds[0].1.contains("📋 261205-1io6 stopped and waits") && rounds[0].1.contains("📋 261205-TCDh stopped and waits"), "{}", rounds[0].1);
        assert!(rounds[0].1.contains("this wake-up is late"), "{}", rounds[0].1);
        assert_eq!(store.subscription(&waiting.id).unwrap().unwrap().coalesced, 0, "consumed by the restart");
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(3630), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.coalesced), (0, 0), "the tick after the restart repeats nothing: {report:?}");
        assert_eq!(sink.rounds().len(), 1);
    }

    #[test]
    fn the_orca_case_a_stopped_task_of_a_bot_whose_day_is_spent_wakes_the_bot_at_once() {
        let store = Store::open(&crate::test_dir("subs-task-held-budget")).unwrap();
        let s = bot(&store, "261206-b0A3", "p", "orca");
        let cfg = BotConfig::default();
        let now = at("2026-12-05T17:56:00Z");
        let waiting = task_sub(&store, &s, &cfg, now, "waiting");
        let stopped = ["261205-1io6", "261205-TCDh", "261205-Npm1", "261205-NblY"];
        for id in stopped {
            task(&store, id, "p", "orca");
        }
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        assert!(sink.rounds().is_empty(), "nothing waits yet: {:?}", sink.rounds());
        let t = at("2026-12-06T23:36:43Z");
        spend(&store, &s.id, t, ORCA_DAY_TOKENS);
        for id in stopped {
            add_activity(&store, id, "approval", None);
        }
        let report = futures::executor::block_on(tick(&store, t, &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.late, report.blocked), (1, 0, 0), "a stopped task of the bot's wakes it whatever it has spent that day: {report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1, "{rounds:?}");
        for id in stopped {
            assert!(rounds[0].1.contains(&format!("📋 {id} stopped and waits")), "every stopped task is named: {}", rounds[0].1);
        }
        assert!(sink.notices().is_empty(), "nothing is written as a line instead of a round: {:?}", sink.notices());
        let logs = store.subscription_logs_of(&s.id).unwrap();
        assert!(!logs.iter().any(|l| l.outcome == "budget-spent"), "no budget-spent row is written: {logs:?}");
        assert!(logs.iter().any(|l| l.outcome == "fired"), "and the wake is recorded as fired: {logs:?}");
        assert_eq!(store.bot_day_tokens(&s.id, &day_of(t)).unwrap(), ORCA_DAY_TOKENS, "the day's spend is still counted: a receipt, never a gate");
        assert_eq!(store.scheduler_meta(&Engine::hold_key(&waiting)).unwrap(), None, "nothing holds the wake-up");
        assert_eq!(store.subscription(&waiting.id).unwrap().unwrap().coalesced, 0, "consumed");
        let report = futures::executor::block_on(tick(&store, t + ChronoDuration::seconds(30), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.blocked), (0, 0), "a wake that already reported is not repeated: {report:?}");
        assert_eq!(sink.rounds().len(), 1);
    }

    #[test]
    fn a_task_wake_up_a_store_from_before_left_held_by_the_spent_day_fires_on_the_next_tick_and_its_marker_is_cleared() {
        let dir = crate::test_dir("subs-task-held-budget-marker");
        let store = Store::open(&dir).unwrap();
        let s = bot(&store, "261206-b0A8", "p", "orca");
        let cfg = BotConfig::default();
        let now = at("2026-12-05T17:56:00Z");
        let waiting = task_sub(&store, &s, &cfg, now, "waiting");
        task(&store, "261205-1io6", "p", "orca");
        let t = at("2026-12-06T23:36:43Z");
        add_activity(&store, "261205-1io6", "approval", None);
        let mut owed = store.subscription(&waiting.id).unwrap().unwrap();
        owed.coalesced = 1;
        owed.coalesced_text = Some(futures::executor::block_on(waiting_lines(&store, "p", "orca", None)).unwrap()[0].1.clone());
        owed.looked_at = Some(fmt_at(t));
        owed.last_event_id = store.max_activity_id().unwrap();
        store.update_subscription(&owed).unwrap();
        spend(&store, &s.id, t, ORCA_DAY_TOKENS);
        left_by_the_daily_budget(&dir, &store, &s.id, &waiting);
        for _ in 0..3 {
            store.insert_subscription_log(&SubscriptionLogRow { id: 0, subscription_id: Some(waiting.id.clone()), session_id: s.id.clone(), at: fmt_at(t), outcome: "budget-spent".into(), detail: None }).unwrap();
        }
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, t + ChronoDuration::seconds(30), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.blocked, report.missed), (1, 0, 0), "the wake-up the spent day refused fires on the first tick after: {report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1, "{rounds:?}");
        assert!(rounds[0].1.contains("📋 261205-1io6 stopped and waits") && rounds[0].1.contains("look and reopen what it broke"), "{}", rounds[0].1);
        assert!(sink.notices().is_empty(), "{:?}", sink.notices());
        let logs = store.subscription_logs_of(&s.id).unwrap();
        assert_eq!(logs.iter().filter(|l| l.outcome == "budget-spent").count(), 3, "the rows the old control plane wrote stay as history and none is added: {logs:?}");
        assert_eq!(logs.iter().filter(|l| l.outcome == "fired").count(), 1, "{logs:?}");
        assert_eq!(store.scheduler_meta(&Engine::hold_key(&waiting)).unwrap(), None, "the marker is cleared");
        assert_eq!(store.subscription(&waiting.id).unwrap().unwrap().coalesced, 0, "consumed");
        assert_eq!(store.bot_day_tokens(&s.id, &day_of(t)).unwrap(), ORCA_DAY_TOKENS, "the receipt is still there");
    }

    #[test]
    fn a_bots_first_look_covers_its_own_tasks_that_waited_before_its_subscription_and_says_each_state() {
        let store = Store::open(&crate::test_dir("subs-bot-first-look")).unwrap();
        let orca = bot(&store, "261206-b0B1", "p", "orca");
        let other = bot(&store, "261206-b0B2", "p", "otherwatch");
        let cfg = BotConfig::default();
        let now = at("2026-12-05T17:56:00Z");
        for id in ["261205-Npm1", "261205-TCDh", "261205-NblY", "261205-1io6"] {
            task(&store, id, "p", "orca");
        }
        task(&store, "261205-tB01", "p", "otherwatch");
        add_activity(&store, "261205-Npm1", "agent", Some("failed"));
        add_activity(&store, "261205-Npm1", "approval", None);
        add_activity(&store, "261205-TCDh", "review", Some("done"));
        add_activity(&store, "261205-TCDh", "approval", None);
        let blocking = add_activity(&store, "261205-NblY", "review", Some("done"));
        store.set_activity_result(blocking, &json!({"blocking": 1})).unwrap();
        add_activity(&store, "261205-NblY", "approval", None);
        add_activity(&store, "261205-1io6", "approval", Some("continued"));
        add_activity(&store, "261205-tB01", "approval", None);
        task(&store, "261205-cL01", "p", "orca");
        add_activity(&store, "261205-cL01", "approval", None);
        store.close_task("261205-cL01", "canceled", 1).unwrap();
        task(&store, "261205-bIE2", "p", "orca");
        add_activity(&store, "261205-bIE2", "review", Some("done"));
        add_activity(&store, "261205-bIE2", "approval", Some("approved"));
        add_activity(&store, "261205-bIE2", "rebase", Some("conflict"));
        add_activity(&store, "261205-bIE2", "approval", None);
        let waiting = task_sub(&store, &orca, &cfg, now, "waiting");
        task_sub(&store, &other, &cfg, now, "waiting");
        let watermark_at_creation = store.subscription(&waiting.id).unwrap().unwrap().last_event_id;
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 2, "each bot's first look wakes it once, with no person in the loop: {report:?}");
        let round = round_of(&sink, &orca.id).expect("orca's first look");
        assert!(round.contains("📋 261205-Npm1 stopped and waits: its round stopped; continue runs the next round"), "{round}");
        assert!(round.contains("📋 261205-TCDh stopped and waits: awaiting ruling; approve lands it"), "{round}");
        assert!(round.contains("📋 261205-NblY stopped and waits: at the rework limit; continue runs one more rework round"), "{round}");
        assert!(!round.contains("261205-1io6"), "a task that stopped waiting is not a wait: {round}");
        assert!(!round.contains("261205-tB01"), "another bot's task is not announced to orca: {round}");
        assert!(!round.contains("261205-cL01"), "a closed task waits for nobody: {round}");
        assert!(round.contains("📋 261205-bIE2 stopped and waits: its landing hit a rebase conflict; continue starts the resolution round"), "{round}");
        assert!(round.contains("first look: 4 of orca's tasks were already waiting when this subscription was made"), "{round}");
        assert!(round.contains("look and reopen what it broke"), "the round gets the subscription's own prompt: {round}");
        let other_round = round_of(&sink, &other.id).expect("otherwatch's first look");
        assert!(other_round.contains("📋 261205-tB01 stopped and waits") && !other_round.contains("261205-Npm1"), "{other_round}");
        let got = store.subscription(&waiting.id).unwrap().unwrap();
        assert_eq!((got.coalesced, got.looked_at.is_some()), (0, true), "the first look is consumed and the row says it happened");
        assert_eq!(got.last_event_id, watermark_at_creation, "no history is read back: the watermark stays where the subscription was made");
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(35), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.coalesced), (0, 0), "a wait the first look already reported is not repeated: {report:?}");
        assert_eq!(sink.rounds().len(), 2);
    }

    #[test]
    fn a_persons_task_subscription_does_not_fire_for_history() {
        let store = Store::open(&crate::test_dir("subs-person-no-history")).unwrap();
        let p = person(&store, "261206-p0C1", "p");
        let cfg = BotConfig::default();
        let now = at("2026-12-05T17:56:00Z");
        task(&store, "261205-tH01", "p", "host");
        add_activity(&store, "261205-tH01", "approval", None);
        let waiting = task_sub(&store, &p, &cfg, now, "waiting");
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.coalesced), (0, 0), "a person's subscription never wakes for history: {report:?}");
        assert!(sink.rounds().is_empty());
        let got = store.subscription(&waiting.id).unwrap().unwrap();
        assert_eq!((got.coalesced, got.looked_at.is_some()), (0, true), "the look happened and found nothing owed");
        task(&store, "261205-tH02", "p", "host");
        add_activity(&store, "261205-tH02", "approval", None);
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(35), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 1, "a task that stops after the subscription wakes it: {report:?}");
        assert_eq!(sink.rounds().len(), 1);
        assert!(sink.rounds()[0].1.contains("📋 261205-tH02 stopped and waits") && !sink.rounds()[0].1.contains("261205-tH01"), "{}", sink.rounds()[0].1);
        assert!(!sink.rounds()[0].1.contains("first look"), "{}", sink.rounds()[0].1);
    }

    #[test]
    fn a_first_look_the_session_was_too_busy_to_take_is_owed_and_the_restart_delivers_it_once() {
        let store = Store::open(&crate::test_dir("subs-bot-first-look-busy")).unwrap();
        let orca = bot(&store, "261206-b0B3", "p", "orca");
        let cfg = BotConfig::default();
        let now = at("2026-12-05T17:56:00Z");
        task(&store, "261205-Npm1", "p", "orca");
        add_activity(&store, "261205-Npm1", "agent", Some("failed"));
        add_activity(&store, "261205-Npm1", "approval", None);
        let waiting = task_sub(&store, &orca, &cfg, now, "waiting");
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        sink.busy.lock().unwrap().insert(orca.id.clone());
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.coalesced), (0, 1), "{report:?}");
        let owed = store.subscription(&waiting.id).unwrap().unwrap();
        assert_eq!((owed.coalesced, owed.looked_at.is_some()), (1, true), "the first look is owed, not lost");
        assert!(owed.coalesced_text.as_deref().unwrap_or_default().contains("261205-Npm1 stopped and waits"), "{:?}", owed.coalesced_text);
        sink.busy.lock().unwrap().clear();
        let report = futures::executor::block_on(recover(&store, now + ChronoDuration::seconds(600), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.late, report.missed), (0, 1, 0), "the restart delivers the owed first look: {report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1, "{rounds:?}");
        assert!(rounds[0].1.contains("📋 261205-Npm1 stopped and waits: its round stopped; continue runs the next round"), "{}", rounds[0].1);
        assert!(rounds[0].1.contains("first look: 1 of orca's tasks"), "{}", rounds[0].1);
        assert_eq!(store.subscription(&waiting.id).unwrap().unwrap().coalesced, 0);
        let report = futures::executor::block_on(recover(&store, now + ChronoDuration::seconds(1200), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.late), (0, 0), "a second restart repeats nothing: {report:?}");
        assert_eq!(sink.rounds().len(), 1);
    }

    #[test]
    fn a_stale_watermark_is_tolerated_and_the_next_look_starts_again_from_the_oldest_event() {
        let store = Store::open(&crate::test_dir("subs-stale-watermark")).unwrap();
        let orca = bot(&store, "261206-b0B4", "p", "orca");
        let cfg = BotConfig::default();
        let now = at("2026-12-05T17:56:00Z");
        let waiting = task_sub(&store, &orca, &cfg, now, "waiting");
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        task(&store, "261205-1io6", "p", "orca");
        let first = add_activity(&store, "261205-1io6", "approval", None);
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(35), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 1, "{report:?}");
        store.finish_activity(first, 0.0, "approved", None, None).unwrap();
        let mut stale = store.subscription(&waiting.id).unwrap().unwrap();
        stale.last_event_id = 4242;
        store.update_subscription(&stale).unwrap();
        task(&store, "261205-TCDh", "p", "orca");
        add_activity(&store, "261205-TCDh", "approval", None);
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(65), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.late, report.missed), (0, 1, 0), "a task that stopped under a stale watermark still wakes the bot, once, late: {report:?}");
        assert_eq!(sink.rounds().len(), 2, "{:?}", sink.rounds());
        assert!(sink.rounds()[1].1.contains("📋 261205-TCDh stopped and waits") && !sink.rounds()[1].1.contains("261205-1io6"), "the open wait is announced and the decided one is not: {}", sink.rounds()[1].1);
        assert!(sink.rounds()[1].1.contains("caught up: 1 of orca's tasks were waiting while this subscription's memory was stale"), "{}", sink.rounds()[1].1);
        assert!(!sink.rounds()[1].1.contains("times while the session was busy"), "a task the look announces is one fire, not an event and a fire: {}", sink.rounds()[1].1);
        let rewound: Vec<_> = store.subscription_logs_of(&orca.id).unwrap().into_iter().filter(|l| l.outcome == "rewound" && l.subscription_id.as_deref() == Some(waiting.id.as_str())).collect();
        assert_eq!(rewound.len(), 1, "the row says the watermark was stale: {rewound:?}");
        let detail = rewound[0].detail.as_deref().unwrap_or_default();
        assert!(detail.contains("4242") && detail.contains("from the oldest event there is"), "{detail}");
        let got = store.subscription(&waiting.id).unwrap().unwrap();
        assert!(got.last_event_id < 4242 && got.last_event_id > 0, "the watermark is back among the store's events: {:?}", got.last_event_id);
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(95), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.coalesced), (0, 0), "nothing is repeated: {report:?}");
    }

    #[test]
    fn a_persons_subscription_with_a_stale_watermark_is_not_wedged_and_still_does_not_wake_for_history() {
        let store = Store::open(&crate::test_dir("subs-stale-watermark-person")).unwrap();
        let p = person(&store, "261206-p0C2", "p");
        let cfg = BotConfig::default();
        let now = at("2026-12-05T17:56:00Z");
        let waiting = task_sub(&store, &p, &cfg, now, "waiting");
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let mut stale = store.subscription(&waiting.id).unwrap().unwrap();
        stale.last_event_id = 4242;
        store.update_subscription(&stale).unwrap();
        task(&store, "261205-tH01", "p", "host");
        add_activity(&store, "261205-tH01", "approval", None);
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.missed), (0, 1), "what the store still holds is recorded, not fired: {report:?}");
        assert!(sink.rounds().is_empty());
        assert!(store.subscription_logs_of(&p.id).unwrap().iter().any(|l| l.outcome == "rewound"), "the row says so");
        task(&store, "261205-tH02", "p", "host");
        add_activity(&store, "261205-tH02", "approval", None);
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(35), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 1, "the subscription is not wedged: the next wait wakes the person: {report:?}");
        assert!(sink.rounds()[0].1.contains("📋 261205-tH02 stopped and waits") && !sink.rounds()[0].1.contains("261205-tH01"), "{}", sink.rounds()[0].1);
    }

    #[test]
    fn a_first_look_on_a_row_that_already_owes_a_batch_names_each_task_once_with_its_state_and_stays_one_wake() {
        let store = Store::open(&crate::test_dir("subs-first-look-owed-batch")).unwrap();
        let orca = bot(&store, "261206-b0B5", "p", "orca");
        let cfg = BotConfig::default();
        let now = at("2026-12-05T17:56:00Z");
        for id in ["261205-1io6", "261205-TCDh", "261205-Npm1"] {
            task(&store, id, "p", "orca");
        }
        add_activity(&store, "261205-Npm1", "agent", Some("done"));
        add_activity(&store, "261205-Npm1", "review", Some("done"));
        add_activity(&store, "261205-Npm1", "approval", None);
        let waiting = task_sub(&store, &orca, &cfg, now, "waiting");
        add_activity(&store, "261205-1io6", "agent", Some("failed"));
        add_activity(&store, "261205-1io6", "approval", None);
        add_activity(&store, "261205-TCDh", "approval", None);
        let mut owed = store.subscription(&waiting.id).unwrap().unwrap();
        owed.coalesced = 2;
        owed.coalesced_text = Some("📋 261205-1io6 stopped and waits\n📋 261205-TCDh stopped and waits".to_owned());
        owed.last_event_id = store.max_activity_id().unwrap();
        owed.looked_at = None;
        store.update_subscription(&owed).unwrap();
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(recover(&store, now + ChronoDuration::seconds(3600), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.late, report.missed), (0, 1, 0), "the restart delivers the owed batch with the first look in it: {report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 1, "one wake: {rounds:?}");
        let round = &rounds[0].1;
        for (task, state) in [("261205-1io6", "its round stopped; continue runs the next round"), ("261205-TCDh", "awaiting ruling; approve lands it"), ("261205-Npm1", "awaiting ruling; approve lands it")] {
            assert_eq!(round.matches(&format!("📋 {task} stopped and waits")).count(), 1, "{task} is named once, with its state: {round}");
            assert!(round.contains(&format!("📋 {task} stopped and waits: {state}")), "{round}");
        }
        assert!(round.contains("first look: 3 of orca's tasks were already waiting when this subscription was made"), "{round}");
        assert!(round.contains("fired 3 times while the session was busy; this is one round"), "the two owed fires and the one task the look adds: {round}");
        let got = store.subscription(&waiting.id).unwrap().unwrap();
        assert_eq!((got.coalesced, got.looked_at.is_some()), (0, true), "consumed, and the row says the look happened");
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(3630), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.coalesced), (0, 0), "nothing is repeated: {report:?}");
        assert_eq!(sink.rounds().len(), 1);
    }

    #[test]
    fn a_first_look_and_the_events_of_its_tick_are_one_round_and_each_is_counted_once() {
        let store = Store::open(&crate::test_dir("subs-first-look-with-events")).unwrap();
        let orca = bot(&store, "261206-b0B6", "p", "orca");
        let cfg = BotConfig::default();
        let now = at("2026-12-05T17:56:00Z");
        for id in ["261205-Npm1", "261205-bIE2", "261205-TCDh"] {
            task(&store, id, "p", "orca");
        }
        add_activity(&store, "261205-Npm1", "agent", Some("failed"));
        add_activity(&store, "261205-Npm1", "approval", None);
        let waiting = task_sub(&store, &orca, &cfg, now, "waiting");
        task_sub(&store, &orca, &cfg, now, "verification_red");
        add_activity(&store, "261205-bIE2", "approval", None);
        add_activity(&store, "261205-bIE2", "verify:no-comments", Some("red"));
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.coalesced), (1, 1), "one round a tick: the other wake waits for the next tick: {report:?}");
        assert_eq!(sink.rounds().len(), 1);
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(35), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.coalesced), (1, 0), "{report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 2, "{rounds:?}");
        let round = rounds.iter().map(|(_, text)| text).find(|text| text.contains("first look")).unwrap();
        assert!(round.contains("📋 261205-Npm1 stopped and waits: its round stopped; continue runs the next round"), "{round}");
        assert!(round.contains("📋 261205-bIE2 stopped and waits\n") && !round.contains("📋 261205-bIE2 stopped and waits:"), "a task that stopped after the subscription is a new event, not a look: {round}");
        assert!(!round.contains("261205-TCDh"), "a task that does not wait is not announced: {round}");
        assert!(round.contains("first look: 1 of orca's tasks were already waiting when this subscription was made"), "{round}");
        assert!(round.contains("fired 2 times while the session was busy; this is one round"), "one new event and the look: {round}");
        let reds = rounds.iter().map(|(_, text)| text).find(|text| text.contains("verification red")).unwrap();
        assert!(reds.contains("📋 261205-bIE2 verification red") && !reds.contains("stopped and waits") && !reds.contains("first look"), "the other subscription's wake says only its own event: {reds}");
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(65), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.coalesced), (0, 0), "nothing is repeated: {report:?}");
        assert_eq!(sink.rounds().len(), 2);
        assert_eq!(store.subscription(&waiting.id).unwrap().unwrap().coalesced, 0);
    }

    #[test]
    fn a_task_waiting_after_a_red_landing_is_announced_with_the_continue_that_starts_one_more_round() {
        let store = Store::open(&crate::test_dir("subs-red-landing")).unwrap();
        let orca = bot(&store, "261206-b0B8", "p", "orca");
        let cfg = BotConfig::default();
        let now = at("2026-12-05T17:56:00Z");
        task(&store, "261205-NblY", "p", "orca");
        add_activity(&store, "261205-NblY", "approval", Some("approved"));
        add_activity(&store, "261205-NblY", "rebase", Some("rebased"));
        add_activity(&store, "261205-NblY", "verify:control-tests", Some("red"));
        add_activity(&store, "261205-NblY", "approval", None);
        task_sub(&store, &orca, &cfg, now, "waiting");
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 1, "{report:?}");
        let round = round_of(&sink, &orca.id).unwrap();
        assert!(round.contains("📋 261205-NblY stopped and waits: a verification is still red after the landing; continue runs one more round from the worktree as it is kept"), "{round}");
        assert!(!round.contains("hand_over") && !round.contains("rework limit") && !round.contains("approve lands it"), "the wake names the move the bot has: {round}");
    }

    #[test]
    fn a_task_waiting_after_a_red_landing_that_followed_a_round_of_its_own_is_announced_the_same_way() {
        let store = Store::open(&crate::test_dir("subs-red-landing-after-a-round")).unwrap();
        let orca = bot(&store, "261206-b0B8", "p", "orca");
        let cfg = BotConfig::default();
        let now = at("2026-12-05T17:56:00Z");
        task(&store, "261205-NblY", "p", "orca");
        for (kind, status) in [("agent", Some("done")), ("verify:control-tests", Some("green")), ("review", Some("done")), ("approval", Some("approved")), ("agent", Some("done")), ("verify:control-tests", Some("green")), ("review", Some("done")), ("rebase", Some("rebased")), ("verify:control-tests", Some("red")), ("approval", None)] {
            add_activity(&store, "261205-NblY", kind, status);
        }
        task_sub(&store, &orca, &cfg, now, "waiting");
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 1, "{report:?}");
        let round = round_of(&sink, &orca.id).unwrap();
        assert!(round.contains("📋 261205-NblY stopped and waits: a verification is still red after the landing; continue runs one more round from the worktree as it is kept"), "the round before the landing, done and reviewed, is not read as the gate: {round}");
        assert!(!round.contains("approve lands it"), "{round}");
    }

    #[test]
    fn a_task_whose_landing_was_retried_after_its_red_and_then_refused_is_announced_with_the_continue() {
        let store = Store::open(&crate::test_dir("subs-red-landing-retried-then-refused")).unwrap();
        let orca = bot(&store, "261206-b0B8", "p", "orca");
        let cfg = BotConfig::default();
        let now = at("2026-12-05T17:56:00Z");
        task(&store, "261205-NblY", "p", "orca");
        for (kind, status) in [
            ("review", Some("done")),
            ("rebase", Some("rebased")),
            ("verify:control-tests", Some("red")),
            ("verify:no-secrets", Some("green")),
            ("approval", Some("approved")),
            ("owner", Some("changed")),
            ("rebase", Some("up-to-date")),
            ("verify:control-tests", Some("error")),
            ("verify:control-tests", Some("error")),
            ("verify:no-secrets", Some("green")),
            ("approval", Some("approved")),
            ("rebase", Some("error")),
            ("rebase", Some("error")),
            ("rebase", Some("error")),
            ("approval", None),
        ] {
            add_activity(&store, "261205-NblY", kind, status);
        }
        task_sub(&store, &orca, &cfg, now, "waiting");
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 1, "{report:?}");
        let round = round_of(&sink, &orca.id).unwrap();
        assert!(round.contains("📋 261205-NblY stopped and waits: a verification is still red after the landing; continue runs one more round from the worktree as it is kept"), "the wait the rebase step's refusal opened is still the red landing's: {round}");
        assert!(!round.contains("approve lands it") && !round.contains("hand_over"), "the wake names the move the bot has: {round}");
    }

    #[test]
    fn a_store_from_before_the_first_look_opens_and_its_subscriptions_get_their_first_look() {
        let dir = crate::test_dir("subs-first-look-migration");
        let cfg = BotConfig::default();
        let now = at("2026-12-05T17:56:00Z");
        let (orca, waiting) = {
            let store = Store::open(&dir).unwrap();
            let orca = bot(&store, "261206-b0B7", "p", "orca");
            task(&store, "261205-Npm1", "p", "orca");
            add_activity(&store, "261205-Npm1", "approval", None);
            let waiting = task_sub(&store, &orca, &cfg, now, "waiting");
            store.update_subscription(&SubscriptionRow { looked_at: Some(fmt_at(now)), ..store.subscription(&waiting.id).unwrap().unwrap() }).unwrap();
            (orca, waiting)
        };
        let older = rusqlite::Connection::open(dir.join("sandbar.db")).unwrap();
        older.execute_batch("ALTER TABLE subscription DROP COLUMN looked_at").unwrap();
        drop(older);
        let store = Store::open(&dir).unwrap();
        assert!(store.subscription(&waiting.id).unwrap().unwrap().looked_at.is_none(), "the older store kept no look: every subscription gets its first look");
        assert!(store.reopen().unwrap().subscriptions_of(&orca.id).unwrap()[0].looked_at.is_none(), "a second connection reads the added column too");
        let configs = BTreeMap::from([("p".to_owned(), cfg)]);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(5), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 1, "the tick does not fail on the older rows: the first look wakes the bot: {report:?}");
        let round = round_of(&sink, &orca.id).unwrap();
        assert!(round.contains("📋 261205-Npm1 stopped and waits: awaiting ruling; approve lands it"), "{round}");
        assert!(store.subscription(&waiting.id).unwrap().unwrap().looked_at.is_some());
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(35), &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.coalesced), (0, 0), "and it is not repeated: {report:?}");
    }
