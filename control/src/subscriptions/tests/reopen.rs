    use super::*;

    fn bot_at(store: &Store, id: &str, project: &str, name: &str, opened: DateTime<Utc>, goal: Option<&str>) -> SessionRow {
        let s = SessionRow {
            id: id.into(),
            project: project.into(),
            role: "bot".into(),
            title: format!("{name} ({project})"),
            model: "deepseek-v4-flash".into(),
            thinking: "high".into(),
            permission: "workspace-write".into(),
            history_window: Some(120_000),
            history_refresh: Some(30_000),
            created_at: fmt_at(opened),
            ended_at: None,
            agent_session: None,
            gateway_token_id: None,
            kind: "bot".into(),
            path: None,
            bot_name: Some(name.into()),
            bot_goal: goal.map(str::to_owned),
            api_token_hash: None,
            ended_reason: None,
            reopened_as: None,
            handover: None,
            bot_goal_at: goal.map(|_| fmt_at(opened)),
        };
        store.insert_session(&s).unwrap();
        s
    }

    fn person_at(store: &Store, id: &str, project: &str, opened: DateTime<Utc>) -> SessionRow {
        let s = SessionRow {
            id: id.into(),
            project: project.into(),
            role: "assistant".into(),
            title: format!("person {id}"),
            model: "m".into(),
            thinking: "medium".into(),
            permission: "workspace-write".into(),
            history_window: None,
            history_refresh: None,
            created_at: fmt_at(opened),
            ended_at: None,
            agent_session: None,
            gateway_token_id: None,
            kind: "chat".into(),
            path: None,
            bot_name: None,
            bot_goal: None,
            api_token_hash: None,
            ended_reason: None,
            reopened_as: None,
            handover: None,
            bot_goal_at: None,
        };
        store.insert_session(&s).unwrap();
        s
    }

    fn reopened(store: &Store, old: &SessionRow) -> (SessionRow, SessionRow) {
        let closed = store.session(&old.id).unwrap().unwrap();
        let new_id = closed.reopened_as.clone().expect("the old session points at its successor");
        let new = store.session(&new_id).unwrap().expect("the successor exists");
        (closed, new)
    }
    const OVER_THE_DEFAULT: i64 = 87_000;
    const UNDER_THE_DEFAULT: i64 = 10_000;

    fn auto_reopen_on(store: &Store, at_tokens: i64) {
        crate::settings::Settings { bot_auto_reopen: true, bot_reopen_at_tokens: at_tokens, ..crate::settings::Settings::default() }.keep(store).unwrap();
    }

    fn last_call_of(store: &Store, session: &SessionRow, tokens: i64) {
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

    #[test]
    fn with_the_setting_off_no_wake_reopens_a_bot_session_however_old_large_its_last_call_or_regoaled() {
        let store = Store::open(&crate::test_dir("subs-reopen-off")).unwrap();
        let opened = at("2026-12-04T00:00:00Z");
        let old = bot_at(&store, "261221-r0A1", "p", "nightwatch", opened, Some("keep the suite green"));
        last_call_of(&store, &old, OVER_THE_DEFAULT);
        let regoaled = bot_at(&store, "261221-r0A2", "p", "otter", opened, Some("watch the gateway"));
        crate::subscriptions::set_goal(&store, &regoaled, "watch the logs", "host").unwrap();
        let cfg = BotConfig::default();
        let now = opened + ChronoDuration::days(2);
        time_sub(&store, &old, &cfg, opened, json!({"mode": "delay", "seconds": 172800}), "look at the suite", true);
        time_sub(&store, &regoaled, &cfg, opened, json!({"mode": "delay", "seconds": 172800}), "look", true);
        let configs = BTreeMap::from([("p".to_owned(), cfg.clone())]);
        let sink = Recorded::default();
        sink.writes_hand_over(&old.id, "a hand-over nobody asked for");
        let report = futures::executor::block_on(tick(&store, now, &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.late, report.missed, report.coalesced), (2, 0, 0, 0), "{report:?}");
        assert!(sink.handovers().is_empty() && sink.opened().is_empty(), "two days old, far over the threshold, a goal set again: no hand-over, no successor: {:?} {:?}", sink.handovers(), sink.opened());
        let mut woken = sink.rounds().into_iter().map(|(sid, _)| sid).collect::<Vec<_>>();
        woken.sort();
        let mut expected = vec![old.id.clone(), regoaled.id.clone()];
        expected.sort();
        assert_eq!(woken, expected, "each wake runs as a round in the session it found");
        for id in [&old.id, &regoaled.id] {
            let row = store.session(id).unwrap().unwrap();
            assert_eq!((row.ended_at, row.ended_reason, row.reopened_as), (None, None, None), "{id} stays open");
        }
        assert_eq!(store.bots(Some("p")).unwrap().len(), 2, "and no session was opened");
        assert_eq!(crate::settings::Settings::load(&store), crate::settings::Settings::default(), "the default is off");
    }

    #[test]
    fn with_the_setting_on_a_session_whose_last_call_reached_the_threshold_is_reopened_at_its_next_wake() {
        let store = Store::open(&crate::test_dir("subs-reopen-threshold")).unwrap();
        let opened = at("2026-12-04T00:00:00Z");
        let s = bot_at(&store, "261221-r0A3", "p", "nightwatch", opened, Some("keep the suite green"));
        last_call_of(&store, &s, OVER_THE_DEFAULT);
        auto_reopen_on(&store, 75_000);
        let cfg = BotConfig::default();
        let now = opened + ChronoDuration::hours(25);
        time_sub(&store, &s, &cfg, opened, json!({"mode": "delay", "seconds": 90000}), "look at the suite", true);
        let configs = BTreeMap::from([("p".to_owned(), cfg.clone())]);
        let sink = Recorded::default();
        sink.writes_hand_over(&s.id, "The suite is green; task 261214-tA01 waits for a person's approval.");
        let report = futures::executor::block_on(tick(&store, now, &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.late, report.missed, report.coalesced), (1, 0, 0, 0), "{report:?}");

        let handovers = sink.handovers();
        assert_eq!(handovers.len(), 1, "one hand-over turn, on the old session: {handovers:?}");
        assert_eq!(handovers[0].0, s.id);
        assert!(handovers[0].1.ends_with(crate::reopen::HANDOVER_REQUEST) && handovers[0].1.contains("87000 tokens as the provider counted it, is at the 75000 tokens from which a bot's session is reopened"), "{}", handovers[0].1);
        assert!(!handovers[0].1.contains("opened more than a day ago"), "age is not the reason any more: {}", handovers[0].1);

        let (closed, new) = reopened(&store, &s);
        assert_eq!((closed.ended_at.as_deref(), closed.ended_reason.as_deref(), closed.reopened_as.as_deref()), (Some(fmt_at(now).as_str()), Some("reopened"), Some(new.id.as_str())), "the old session is closed with `reopened` and points at the new one");
        assert_eq!((closed.handover, closed.bot_name.as_deref()), (None, Some("nightwatch")), "the closed session keeps its name and gains no hand-over of its own");
        assert_eq!((new.kind.as_str(), new.bot_name.as_deref(), new.ended_at, new.created_at.as_str()), ("bot", Some("nightwatch"), None, fmt_at(now).as_str()));
        assert_eq!((new.model.as_str(), new.thinking.as_str(), new.permission.as_str(), new.bot_goal.as_deref()), (s.model.as_str(), s.thinking.as_str(), s.permission.as_str(), Some("keep the suite green")), "the same bot, model, thinking level and goal");
        assert_eq!((new.history_window, new.history_refresh), (s.history_window, s.history_refresh), "the same session budget");
        assert_eq!(new.title, s.title, "the bot keeps its title");
        let handover = new.handover.as_ref().expect("the hand-over is kept on the bot");
        assert_eq!((handover.text.as_str(), handover.at.as_str(), handover.from_session.as_str()), ("The suite is green; task 261214-tA01 waits for a person's approval.", fmt_at(now).as_str(), s.id.as_str()), "the hand-over turn's text, when, and the session it came from");

        let opened_rows = sink.opened();
        assert_eq!(opened_rows.len(), 1, "the new session's first message is the control plane's: {opened_rows:?}");
        assert_eq!(opened_rows[0].0, new.id);
        let opening = &opened_rows[0].1;
        assert!(opening.contains(&format!("continues session {}", s.id)) && opening.contains("keep the suite green") && opening.contains("The suite is green; task 261214-tA01 waits"), "it carries the goal and the hand-over and says which session it continues: {opening}");
        assert!(opening.contains("closed now because the input of its last model call, 87000 tokens as the provider counted it"), "and why: {opening}");

        let rounds = sink.rounds();
        assert_eq!(rounds, vec![(new.id.clone(), "⏰ fault-suite\nlook at the suite".to_owned())], "the tick's prompt ran in the new session: {rounds:?}");
        assert_eq!(sink.sources()[0].0, new.id, "and it is the wake that ran there");
        assert_eq!(store.bot_by_name("p", "nightwatch").unwrap().unwrap().id, new.id, "the bot is its new session");
        let listed = store.bots(Some("p")).unwrap();
        assert_eq!(listed.iter().map(|b| b.id.as_str()).collect::<Vec<_>>(), vec![new.id.as_str()], "a reopened session is not listed as a bot again");
        assert_eq!(store.sessions(Some("p"), 10).unwrap().len(), 2, "both sessions stay listed");
        assert!(store.subscription_logs_of(&s.id).unwrap().iter().any(|l| l.outcome == "fired"), "the fire is logged on the subscription's session as the tick found it");
    }

    #[test]
    fn with_the_setting_on_a_session_at_the_threshold_reopens_and_one_below_it_does_not() {
        for (tokens, reopens) in [(75_000, true), (74_999, false)] {
            let store = Store::open(&crate::test_dir("subs-reopen-edge")).unwrap();
            let opened = at("2026-12-19T00:00:00Z");
            let s = bot_at(&store, "261221-r0A4", "p", "nightwatch", opened, Some("keep the suite green"));
            last_call_of(&store, &s, tokens);
            auto_reopen_on(&store, 75_000);
            let cfg = BotConfig::default();
            let now = opened + ChronoDuration::hours(1);
            time_sub(&store, &s, &cfg, opened, json!({"mode": "delay", "seconds": 3600}), "look", true);
            let sink = Recorded::default();
            let report = futures::executor::block_on(tick(&store, now, &configs_of(&cfg), &sink)).unwrap();
            assert_eq!((report.fired, report.missed), (1, 0), "{tokens}: {report:?}");
            assert_eq!(sink.handovers().len(), usize::from(reopens), "{tokens} tokens: a session an hour old is reopened by its figure alone, or not at all");
            let row = store.session(&s.id).unwrap().unwrap();
            assert_eq!(row.ended_reason.as_deref(), reopens.then_some("reopened"), "{tokens}");
            let woken = if reopens { row.reopened_as.clone().unwrap() } else { s.id.clone() };
            assert_eq!(sink.rounds()[0].0, woken, "{tokens}: the wake is not lost");
            assert_eq!(store.bot_by_name("p", "nightwatch").unwrap().unwrap().id, woken, "{tokens}: the bot is whichever session the wake ran in");
        }
    }

    fn configs_of(cfg: &BotConfig) -> BTreeMap<String, BotConfig> {
        BTreeMap::from([("p".to_owned(), cfg.clone())])
    }

    #[test]
    fn with_the_setting_on_age_alone_reopens_nothing() {
        let store = Store::open(&crate::test_dir("subs-reopen-aged-alone")).unwrap();
        let opened = at("2026-12-04T00:00:00Z");
        let s = bot_at(&store, "261221-r0A5", "p", "nightwatch", opened, Some("keep the suite green"));
        last_call_of(&store, &s, UNDER_THE_DEFAULT);
        auto_reopen_on(&store, 75_000);
        let cfg = BotConfig::default();
        let now = opened + ChronoDuration::days(2);
        time_sub(&store, &s, &cfg, opened, json!({"mode": "delay", "seconds": 172800}), "look", true);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, now, &configs_of(&cfg), &sink)).unwrap();
        assert_eq!((report.fired, report.missed), (1, 0), "{report:?}");
        assert!(sink.handovers().is_empty() && sink.opened().is_empty(), "two days old and under the threshold: no hand-over: {:?} {:?}", sink.handovers(), sink.opened());
        assert_eq!(sink.rounds(), vec![(s.id.clone(), "⏰ fault-suite\nlook".to_owned())], "the wake runs as it always did");
        let row = store.session(&s.id).unwrap().unwrap();
        assert_eq!((row.ended_at, row.ended_reason, row.reopened_as, row.handover), (None, None, None, None));
        assert_eq!(store.bots(Some("p")).unwrap().len(), 1, "no new session");
        assert_eq!(store.bot_by_name("p", "nightwatch").unwrap().unwrap().id, s.id);

        let unmeasured = bot_at(&store, "261221-r0A6", "p", "otter", opened, Some("watch the gateway"));
        time_sub(&store, &unmeasured, &cfg, opened, json!({"mode": "delay", "seconds": 172800}), "look", true);
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(1), &configs_of(&cfg), &sink)).unwrap();
        assert_eq!((report.fired, report.missed), (1, 0), "{report:?}");
        assert_eq!(sink.handovers().len(), 0, "a session that has made no model call has nothing to measure");
        assert!(sink.rounds().iter().any(|(sid, _)| sid == &unmeasured.id), "its wake runs where it is: {:?}", sink.rounds());
    }

    #[test]
    fn a_changed_goal_reopens_the_session_at_its_next_wake_with_the_setting_on() {
        let store = Store::open(&crate::test_dir("subs-reopen-goal")).unwrap();
        let opened = at("2026-12-04T00:00:00Z");
        let s = bot_at(&store, "261221-r0A7", "p", "nightwatch", opened, Some("keep the suite green"));
        auto_reopen_on(&store, 75_000);
        crate::subscriptions::set_goal(&store, &s, "calm the fault suite", "host").unwrap();
        assert!(store.session(&s.id).unwrap().unwrap().bot_goal_at.is_some(), "setting a goal records when");
        store.lock_writer().execute("UPDATE session SET bot_goal_at = ?1 WHERE id = ?2", rusqlite::params![fmt_at(opened + ChronoDuration::hours(1)), s.id]).unwrap();
        assert_eq!((store.session(&s.id).unwrap().unwrap().ended_at, store.bots(Some("p")).unwrap().len()), (None, 1), "the goal change alone reopened nothing: the conversation goes on in the current session");
        let cfg = BotConfig::default();
        let now = opened + ChronoDuration::hours(3);
        time_sub(&store, &s, &cfg, opened, json!({"mode": "delay", "seconds": 10800}), "look", true);
        let sink = Recorded::default();
        sink.writes_hand_over(&s.id, "The suite is green as it was.");
        let report = futures::executor::block_on(tick(&store, now, &configs_of(&cfg), &sink)).unwrap();
        assert_eq!((report.fired, report.missed), (1, 0), "{report:?}");

        let handovers = sink.handovers();
        assert_eq!(handovers.len(), 1, "three hours old, no call measured, a goal set again: the wake reopens it: {handovers:?}");
        assert_eq!(handovers[0].0, s.id);
        assert!(handovers[0].1.contains("Your goal is now: calm the fault suite") && handovers[0].1.contains("set again after it opened"), "the hand-over turn's message states the new goal: {}", handovers[0].1);
        let (closed, new) = reopened(&store, &s);
        assert_eq!((closed.ended_reason.as_deref(), closed.reopened_as.as_deref()), (Some("reopened"), Some(new.id.as_str())));
        assert_eq!(new.bot_goal.as_deref(), Some("calm the fault suite"), "the new session carries the new goal");
        assert_eq!(new.bot_goal_at.as_deref(), Some(fmt_at(now).as_str()), "and opens with it, so it is not at once a goal set again");
        assert_eq!(crate::reopen::stale(&new, &crate::settings::Settings::load(&store), None), None);
        let opening = &sink.opened()[0].1;
        assert!(opening.contains("Your goal carries over unchanged: calm the fault suite") && opening.contains("its goal was set again after it opened"), "{opening}");
        assert_eq!(sink.rounds()[0].0, new.id, "the tick's prompt ran in the new session");
    }

    #[test]
    fn a_changed_goal_reopens_nothing_with_the_setting_off() {
        let store = Store::open(&crate::test_dir("subs-reopen-goal-off")).unwrap();
        let opened = at("2026-12-04T00:00:00Z");
        let s = bot_at(&store, "261221-r0A8", "p", "nightwatch", opened, Some("keep the suite green"));
        last_call_of(&store, &s, OVER_THE_DEFAULT);
        crate::subscriptions::set_goal(&store, &s, "calm the fault suite", "host").unwrap();
        let cfg = BotConfig::default();
        let now = opened + ChronoDuration::hours(3);
        time_sub(&store, &s, &cfg, opened, json!({"mode": "delay", "seconds": 10800}), "look", true);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, now, &configs_of(&cfg), &sink)).unwrap();
        assert_eq!((report.fired, report.missed), (1, 0), "{report:?}");
        assert!(sink.handovers().is_empty(), "a goal set again is no reason while the setting is off: {:?}", sink.handovers());
        assert_eq!(sink.rounds()[0].0, s.id, "the wake runs in the session the bot has");
        let row = store.session(&s.id).unwrap().unwrap();
        assert_eq!((row.ended_at, row.reopened_as, row.bot_goal.as_deref()), (None, None, Some("calm the fault suite")), "the session stays, with its new goal");
    }

    #[test]
    fn subscriptions_follow_the_bot_to_its_new_session() {
        let store = Store::open(&crate::test_dir("subs-reopen-subs")).unwrap();
        let opened = at("2026-12-04T00:00:00Z");
        let s = bot_at(&store, "261221-r0A9", "p", "nightwatch", opened, Some("keep the suite green"));
        last_call_of(&store, &s, OVER_THE_DEFAULT);
        auto_reopen_on(&store, 75_000);
        let cfg = BotConfig::default();
        let now = opened + ChronoDuration::hours(25);
        let mut tick_sub = time_sub(&store, &s, &cfg, opened, json!({"mode": "interval", "seconds": 3600}), "look", false);
        tick_sub.next_due_at = Some(fmt_at(now));
        store.update_subscription(&tick_sub).unwrap();
        let event_sub = task_sub(&store, &s, &cfg, opened, "waiting");
        let configs = configs_of(&cfg);
        let sink = Recorded::default();
        sink.writes_hand_over(&s.id, "notes");
        let report = futures::executor::block_on(tick(&store, now, &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.missed), (1, 0), "{report:?}");
        let (_, new) = reopened(&store, &s);

        let moved = store.subscription(&tick_sub.id).unwrap().unwrap();
        assert_eq!((moved.session_id.as_str(), moved.active, moved.state.as_str()), (new.id.as_str(), true, "active"), "the time subscription now fires for the new session");
        assert_eq!((moved.id.as_str(), moved.condition.clone(), moved.prompt.as_str()), (tick_sub.id.as_str(), json!({"mode": "interval", "seconds": 3600}), "look"), "moved, not recreated: its id and condition unchanged");
        assert_eq!(moved.next_due_at.as_deref(), Some(fmt_at(now + ChronoDuration::hours(1)).as_str()));
        let event_moved = store.subscription(&event_sub.id).unwrap().unwrap();
        assert_eq!((event_moved.session_id.as_str(), event_moved.condition.clone()), (new.id.as_str(), json!({"event": "waiting", "owned_only": true})), "a task subscription follows too");
        assert!(store.subscriptions_of(&s.id).unwrap().is_empty(), "nothing is left on the closed session");
        assert_eq!(store.subscriptions_of(&new.id).unwrap().len(), 4, "two moved subscriptions plus the default landed and verification_red defaults");

        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::hours(1), &configs, &sink)).unwrap();
        assert_eq!((report.fired, sink.handovers().len()), (1, 1), "the next fire runs in the new session, which has made no call yet, and reopens nothing: {report:?}");
        let rounds = sink.rounds();
        assert_eq!(rounds.len(), 2, "{rounds:?}");
        assert!(rounds.iter().all(|(sid, text)| sid == &new.id && text == "⏰ fault-suite\nlook"), "both fires ran in the new session: {rounds:?}");
    }

    #[test]
    fn a_persons_session_is_never_reopened_even_with_the_setting_on() {
        let store = Store::open(&crate::test_dir("subs-reopen-person")).unwrap();
        let opened = at("2026-11-01T00:00:00Z");
        let p = person_at(&store, "261221-r0B1", "p", opened);
        last_call_of(&store, &p, OVER_THE_DEFAULT);
        auto_reopen_on(&store, 75_000);
        let cfg = BotConfig::default();
        let now = opened + ChronoDuration::days(40);
        create(
            &store,
            &p,
            &cfg,
            opened,
            CreateRequest { source: json!({"kind": "time", "name": "fault-suite"}), condition: json!({"mode": "delay", "seconds": 40 * 86400}), prompt: "look".into(), created_by: "host".into(), expires_at: Some(fmt_at(now + ChronoDuration::days(1))), once: true },
        )
        .unwrap();
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, now, &configs_of(&cfg), &sink)).unwrap();
        assert_eq!((report.fired, report.missed), (1, 0), "{report:?}");
        assert!(sink.handovers().is_empty() && sink.opened().is_empty(), "forty days old, over the threshold, and still no hand-over: {:?} {:?}", sink.handovers(), sink.opened());
        assert_eq!(sink.rounds(), vec![(p.id.clone(), "⏰ fault-suite\nlook".to_owned())], "the wake runs in the person's session as today");
        let listed = store.sessions(Some("p"), 10).unwrap();
        assert_eq!(listed.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec![p.id.as_str()], "no session was opened");
        assert_eq!(listed[0].ended_at, None);
    }

    #[test]
    fn a_hand_over_turn_without_text_leaves_the_hand_over_empty_and_still_reopens() {
        let store = Store::open(&crate::test_dir("subs-reopen-empty")).unwrap();
        let opened = at("2026-12-04T00:00:00Z");
        let s = bot_at(&store, "261221-r0B2", "p", "nightwatch", opened, Some("keep the suite green"));
        last_call_of(&store, &s, OVER_THE_DEFAULT);
        auto_reopen_on(&store, 75_000);
        let cfg = BotConfig::default();
        let now = opened + ChronoDuration::hours(25);
        time_sub(&store, &s, &cfg, opened, json!({"mode": "delay", "seconds": 90000}), "look", true);
        let sink = Recorded::default();
        let report = futures::executor::block_on(tick(&store, now, &configs_of(&cfg), &sink)).unwrap();
        assert_eq!(report.fired, 1, "{report:?}");
        assert_eq!(sink.handovers().len(), 1, "the turn ran");
        let (closed, new) = reopened(&store, &s);
        assert_eq!(closed.ended_reason.as_deref(), Some("reopened"), "the reopen still happens");
        assert_eq!(new.handover.as_ref().map(|h| (h.text.as_str(), h.from_session.as_str())), Some(("", s.id.as_str())), "with an empty hand-over that still names where it came from");
        let opening = &sink.opened()[0].1;
        assert!(opening.contains("ended without text, so there is no hand-over") && opening.contains("Your goal carries over unchanged: keep the suite green"), "the opening says so and still carries the goal: {opening}");
        assert_eq!(sink.rounds()[0].0, new.id, "and the wake is not lost");
    }

    #[test]
    fn a_hand_over_turn_that_cannot_run_leaves_the_session_and_the_wake_as_they_were() {
        let store = Store::open(&crate::test_dir("subs-reopen-refused")).unwrap();
        let opened = at("2026-12-04T00:00:00Z");
        let s = bot_at(&store, "261221-r0B3", "p", "nightwatch", opened, Some("keep the suite green"));
        last_call_of(&store, &s, OVER_THE_DEFAULT);
        auto_reopen_on(&store, 75_000);
        let cfg = BotConfig::default();
        let now = opened + ChronoDuration::hours(25);
        let row = time_sub(&store, &s, &cfg, opened, json!({"mode": "delay", "seconds": 90000}), "look", true);
        let configs = configs_of(&cfg);
        let sink = Recorded::default();
        sink.refuse_handover.lock().unwrap().insert(s.id.clone());
        let report = futures::executor::block_on(tick(&store, now, &configs, &sink)).unwrap();
        assert_eq!((report.fired, report.coalesced), (0, 1), "a turn that never ran is not an empty hand-over: the wake stays owed: {report:?}");
        assert!(sink.rounds().is_empty() && sink.opened().is_empty(), "{:?} {:?}", sink.rounds(), sink.opened());
        let old = store.session(&s.id).unwrap().unwrap();
        assert_eq!((old.ended_at, old.ended_reason, old.reopened_as), (None, None, None), "nothing was closed");
        assert_eq!(store.bots(Some("p")).unwrap().len(), 1, "and nothing was opened");
        let sub = store.subscription(&row.id).unwrap().unwrap();
        assert_eq!((sub.session_id.as_str(), sub.next_due_at.as_deref(), sub.active), (s.id.as_str(), Some(fmt_at(now).as_str()), true), "the subscription is still the old session's, still due");
        assert!(store.subscription_logs_of(&s.id).unwrap().iter().any(|l| l.outcome == "coalesced" && l.detail.as_deref().is_some_and(|d| d.contains("did not run"))), "{:?}", store.subscription_logs_of(&s.id).unwrap());
        sink.refuse_handover.lock().unwrap().clear();
        let report = futures::executor::block_on(tick(&store, now + ChronoDuration::seconds(30), &configs, &sink)).unwrap();
        assert_eq!(report.fired, 1, "the next tick reopens it and the wake runs: {report:?}");
        assert_eq!(sink.rounds().len(), 1);
    }
