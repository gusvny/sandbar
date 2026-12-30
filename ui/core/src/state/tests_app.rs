#[test]
fn a_pasted_image_uploads_rides_the_message_and_leaves_with_it() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    s.chat_mut("p").model = Some("deepseek-v4-flash".into());
    let mut s0 = AppState::default();
    reduce(&mut s0, Msg::PasteImage("p".into(), "paste-1.png".into(), "image/png", vec![1, 2, 3]));
    assert_eq!(s0.chat("p").hint.as_deref(), Some(strings::t("chat.pick_session")));
    assert!(s0.chat("p").attachments.items.is_empty());
    let fx = reduce(&mut s, Msg::PasteImage("p".into(), "paste-1.png".into(), "image/png", vec![1, 2, 3]));
    assert!(matches!(&fx[0], Effect::UploadAttachment(sid, _, name, "image/png", data) if sid == "s1" && name == "paste-1.png" && data == &vec![1, 2, 3]));
    s.chat_mut("p").draft = "what is this?".into();
    assert!(reduce(&mut s, Msg::SendDraft("p".into())).is_empty(), "a send waits while an upload is on");
    assert_eq!(s.chat("p").hint.as_deref(), Some(strings::t("attach.keep_waiting")));
    assert_eq!(s.chat("p").draft, "what is this?", "the text stays");
    reduce(&mut s, Msg::AttachmentUploaded("s1".into(), "paste-1.png".into(), Ok(crate::attach::Uploaded { id: "att-1".into(), name: "paste-1.png".into(), media_type: "image/png".into(), bytes: 3, ..Default::default() })));
    assert_eq!(s.chat("p").attachments.ready_ids(), vec!["att-1"]);
    let fx = reduce(&mut s, Msg::SendDraft("p".into()));
    assert_eq!(fx, vec![Effect::StreamMessage("s1".into(), "p".into(), "what is this?".into(), vec!["att-1".into()])]);
    assert!(matches!(&s.chat("p").items[0], ChatItem::User { attachments, .. } if attachments == &vec!["att-1".to_string()]));
    assert!(s.chat("p").attachments.items.is_empty(), "the chips went with the message");
    assert!(s.chat("p").streaming);
    reduce(&mut s, Msg::TurnStarted("p".into()));
    assert!(matches!(s.chat("p").items.last(), Some(ChatItem::Assistant { live: true, .. })));
    reduce(&mut s, Msg::SendNeedsVision("s1".into(), "model-no-vision".into(), "the model does not see images".into()));
    let c = s.chat("p");
    assert!(!c.streaming, "the turn rests");
    assert!(c.hint.is_none(), "said once, under the chip");
    assert!(c.items.is_empty(), "the unsent bubble goes");
    assert_eq!(c.draft, "what is this?", "the text comes back");
    assert_eq!(c.attachments.ready_ids(), vec!["att-1"], "the chip comes back");
    s.chat_mut("p").hint = None;
    reduce(&mut s, Msg::StreamFailed("p".into(), crate::api::ApiError::Refused { status: 400, code: "model-no-vision".into(), message: "nope".into() }));
    assert!(s.chat("p").turn_error.as_deref().unwrap().contains("model-no-vision"));
    assert_eq!(c.attachments.needs_vision.as_ref().map(|n| n.model.as_str()), Some("deepseek-v4-flash"));
    assert_eq!(reduce(&mut s, Msg::SendDraft("p".into())), vec![Effect::StreamMessage("s1".into(), "p".into(), "what is this?".into(), vec!["att-1".into()])]);
    s.chat_mut("p").attachments.restore("att-1");
    assert!(reduce(&mut s, Msg::SwitchForVision("p".into())).is_empty());
    s.chat_mut("p").models_available = vec![crate::model::ModelChoice { id: "deepseek-v4-flash".into(), vision: false }, crate::model::ModelChoice { id: "gpt-5".into(), vision: true }];
    let fx = reduce(&mut s, Msg::SwitchForVision("p".into()));
    assert!(matches!(&fx[0], Effect::SetModel(_, ref m) if m == "gpt-5"));
    assert_eq!(s.chat("p").model.as_deref(), Some("gpt-5"));
    let fx = reduce(&mut s, Msg::RemoveAttachment("p".into(), "att-1".into()));
    assert_eq!(fx, vec![Effect::DeleteAttachment("s1".into(), "att-1".into())]);
    assert!(s.chat("p").attachments.items.is_empty());
    s.chat_mut("p").attachments.pasted(crate::attach::Paste { name: "x.png".into(), media_type: "image/png", data: vec![] });
    reduce(&mut s, Msg::AttachmentUploaded("s1".into(), "x.png".into(), Err("too large".into())));
    reduce(&mut s, Msg::RemoveFailedAttachment("p".into(), "x.png".into()));
    assert!(s.chat("p").attachments.items.is_empty());
    for i in 0..4 {
        s.chat_mut("p").attachments.pasted(crate::attach::Paste { name: format!("{i}.png"), media_type: "image/png", data: vec![] }).unwrap();
    }
    let fx = reduce(&mut s, Msg::PasteImage("p".into(), "5.png".into(), "image/png", vec![]));
    assert!(fx.is_empty());
    assert_eq!(s.chat("p").hint.as_deref(), Some("4 images"));
}

#[test]
fn a_reloaded_session_names_the_images_its_messages_went_with() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    let mut session = crate::model::Session { id: "s1".into(), project: "p".into(), ..Default::default() };
    session.attachments = vec![crate::attach::Uploaded { id: "att-7".into(), name: "paste-1.png".into(), media_type: "image/png".into(), bytes: 10170, ..Default::default() }];
    session.messages = Some(vec![crate::model::Message { role: "user".into(), text: "what is this?".into(), attachments: Some(vec!["att-7".into()]), ..Default::default() }]);
    reduce(&mut s, Msg::SessionLoaded(Ok(session)));
    let c = s.chat("p");
    assert!(matches!(&c.items[0], ChatItem::User { attachments, .. } if attachments == &vec!["att-7".to_string()]));
    assert_eq!(c.attachments.sent_names.get("att-7"), Some(&("paste-1.png".to_owned(), 10170)), "the bubble can name it");
}

#[test]
fn a_wake_is_a_reminder_in_order_and_a_person_message_is_the_person_item() {
    let source = crate::model::WakeSource { kind: "task".into(), subscription: "261207-sub1".into(), condition: "landed".into(), coalesced: 3 };
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    let mut session = crate::model::Session { id: "s1".into(), project: "p".into(), ..Default::default() };
    session.messages = Some(vec![
        crate::model::Message { role: "user".into(), text: "start".into(), ..Default::default() },
        crate::model::Message { role: "user".into(), text: "📋 261207-tA01 landing completed\nlook".into(), source: Some(source.clone()), ..Default::default() },
        crate::model::Message { role: "user".into(), text: "go left".into(), ..Default::default() },
    ]);
    reduce(&mut s, Msg::SessionLoaded(Ok(session)));
    let items = &s.chat("p").items;
    assert!(matches!(&items[0], ChatItem::User { text, .. } if text == "start"));
    assert!(matches!(&items[1], ChatItem::Reminder { text, source: got, .. } if text.contains("landing completed") && got == &source), "{:?}", items[1]);
    assert!(matches!(&items[2], ChatItem::User { text, .. } if text == "go left"), "a person's message stays the person's item");
}

#[test]
fn a_turn_carries_its_meter_line_read_back_or_streamed_and_never_in_its_words() {
    let first = "turn 1 · this turn 100 in (40 cached) · 11 out · context 5 of a 150k window · session 100 in (40 cached) · 11 out · 0 s";
    let second = "turn 2 · this turn 200 in (80 cached) · 22 out · context 9 of a 150k window · session 300 in (120 cached) · 33 out · 1 s";
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    let mut session = crate::model::Session { id: "s1".into(), project: "p".into(), ..Default::default() };
    session.messages = Some(vec![
        crate::model::Message { role: "user".into(), text: "question".into(), ..Default::default() },
        crate::model::Message { role: "assistant".into(), text: "answer".into(), status: Some("done".into()), usage: Some(json!({"input": 100})), meter: Some(json!({"turn": 1, "input_tokens": 100, "line": first})), ..Default::default() },
    ]);
    reduce(&mut s, Msg::SessionLoaded(Ok(session)));
    let c = s.chat("p");
    assert_eq!(c.items.len(), 2, "the meter adds no row: {:?}", c.items);
    let ChatItem::Assistant { meter, parts, .. } = &c.items[1] else { panic!("the assistant row") };
    assert_eq!(meter.as_deref(), Some(first), "the line rides on its own turn");
    assert!(c.expanded_details.is_empty(), "folded by default: one quiet line the reader can open");
    assert_eq!(assistant_text(parts), "answer", "and is no part of the reply's words");

    reduce(&mut s, Msg::SendDraft("p".into()));
    reduce(&mut s, Msg::TurnStarted("p".into()));
    for ev in [StreamEvent::Text("again".into()), StreamEvent::Done(json!({"status": "done", "meter": {"turn": 2, "line": second}}))] {
        reduce(&mut s, Msg::ChatEvent("p".into(), ev));
    }
    let c = s.chat("p");
    let ChatItem::Assistant { meter, parts, live, .. } = c.items.last().unwrap() else { panic!("the streamed turn") };
    assert_eq!(meter.as_deref(), Some(second), "a finished turn shows its line without a reload");
    assert!(!*live);
    assert!(c.expanded_details.is_empty(), "a finished turn starts folded");
    assert_eq!(assistant_text(parts), "again");

    reduce(&mut s, Msg::SendDraft("p".into()));
    reduce(&mut s, Msg::TurnStarted("p".into()));
    for ev in [StreamEvent::Text("third".into()), StreamEvent::Done(json!({"status": "done"}))] {
        reduce(&mut s, Msg::ChatEvent("p".into(), ev));
    }
    let c = s.chat("p");
    let ChatItem::Assistant { meter, .. } = c.items.last().unwrap() else { panic!("the third turn") };
    assert!(meter.is_none(), "a turn that wrote no meter shows none: an older server, or a turn that opened no transcript");
}

#[test]
fn a_meter_line_needs_words() {
    assert_eq!(meter_line(None), None);
    assert_eq!(meter_line(Some(&json!({"turn": 3}))), None);
    assert_eq!(meter_line(Some(&json!({"line": "  "}))), None);
    assert_eq!(meter_line(Some(&json!({"line": "turn 3 · 1 s"}))), Some("turn 3 · 1 s".to_owned()));
    assert_eq!(meter_turn("turn 161 · this turn 1 s"), Some(161));
    assert_eq!(meter_turn("turn 2"), Some(2));
    assert_eq!(meter_turn("no turn here"), None);
}

#[test]
fn the_details_row_is_one_summary_and_only_when_a_turn_has_what_to_say() {
    assert_eq!(details_row(None, None, None, 0, 4, false), None, "a finished turn with no meter, usage or status draws no row");
    assert!(details_row(None, None, None, 0, 4, true).is_some(), "a live turn reserves its folded line from the start");
    let usage = json!({"input": 1_190_000, "output": 21_700, "cached": 1_130_000});
    assert_eq!(details_summary(Some(&usage), Some("done"), 3, 161), "1.19M in (1.13M cached) · 21.7k out · 3 tools · turn 161");
    assert_eq!(details_summary(None, Some("error"), 0, 2), "error · 0 tools · turn 2");
    assert_eq!(details_row(Some(&usage), Some("done"), Some("turn 161 · 13 s"), 3, 161, false).as_deref(), Some("1.19M in (1.13M cached) · 21.7k out · 3 tools · turn 161"), "the expanded meter stays out of the summary");
}

#[test]
fn findings_expand_one_at_a_time_and_unfold_opens_them_all() {
    let mut s = AppState::default();
    let detail: TaskDetail = serde_json::from_value(json!({"id": "t1", "project": "p", "state": "awaiting_ruling", "approval": {"waiting": true}, "review": {"rounds": 2, "blocking_now": 1, "findings": [{"blocking": true, "file": "a.rs", "line": 1, "title": "x"}, {"blocking": false, "file": "b.rs", "title": "y"}]}})).unwrap();
    let review = detail.review.clone().unwrap();
    assert_eq!(crate::review::header_line(&review), "Reviewer: 1 blocking · 1 note · round 2");
    assert!(crate::review::waits_on_review(&detail.task, &review));
    reduce(&mut s, Msg::TaskLoaded("t1".into(), Box::new(Ok(detail))));
    assert!(s.task_tabs["t1"].review_open.is_empty());
    reduce(&mut s, Msg::ToggleFinding("t1".into(), 1));
    assert_eq!(s.task_tabs["t1"].review_open.iter().copied().collect::<Vec<_>>(), vec![1]);
    reduce(&mut s, Msg::ToggleFinding("t1".into(), 1));
    assert!(s.task_tabs["t1"].review_open.is_empty());
    assert!(!s.task_tabs["t1"].review_notes_open);
    reduce(&mut s, Msg::ToggleReviewNotes("t1".into()));
    assert!(s.task_tabs["t1"].review_notes_open);
    reduce(&mut s, Msg::ToggleReviewNotes("t1".into()));
    assert!(!s.task_tabs["t1"].review_notes_open);
    assert!(!s.task_tabs["t1"].review_history_open);
    reduce(&mut s, Msg::ToggleReviewHistory("t1".into()));
    assert!(s.task_tabs["t1"].review_history_open);
    assert!(!s.task_tabs["t1"].review_notes_open, "the notes stay folded");
    reduce(&mut s, Msg::ToggleReviewHistory("t1".into()));
    assert!(!s.task_tabs["t1"].review_history_open);
    s.cfg.unfold = true;
    let detail: TaskDetail = serde_json::from_value(json!({"id": "t2", "project": "p", "review": {"rounds": 1, "findings": [{"file": "a.rs", "title": "x"}, {"file": "b.rs", "title": "y"}, {"file": "c.rs", "title": "z"}]}})).unwrap();
    reduce(&mut s, Msg::TaskLoaded("t2".into(), Box::new(Ok(detail))));
    assert_eq!(s.task_tabs["t2"].review_open.len(), 3);
    assert!(s.task_tabs["t2"].review_history_open, "and the earlier rounds' fold open");
}

#[test]
fn the_earlier_rounds_checks_fold_is_closed_until_asked_for() {
    let mut s = AppState::default();
    let detail: TaskDetail = serde_json::from_value(json!({"id": "t1", "project": "p", "state": "closed", "close_state": "failed", "approval": {"verifications": [{"id": "a", "round": 1, "status": "red"}, {"id": "a", "round": 2, "status": "green"}]}})).unwrap();
    reduce(&mut s, Msg::TaskLoaded("t1".into(), Box::new(Ok(detail))));
    assert!(!s.task_tabs["t1"].checks_earlier_open, "the fold is closed by default");
    reduce(&mut s, Msg::ToggleChecksEarlier("t1".into()));
    assert!(s.task_tabs["t1"].checks_earlier_open);
    reduce(&mut s, Msg::ToggleChecksEarlier("t1".into()));
    assert!(!s.task_tabs["t1"].checks_earlier_open);
    s.cfg.unfold = true;
    let again: TaskDetail = serde_json::from_value(json!({"id": "t2", "project": "p", "state": "closed", "close_state": "failed"})).unwrap();
    reduce(&mut s, Msg::TaskLoaded("t2".into(), Box::new(Ok(again))));
    assert!(!s.task_tabs["t2"].checks_earlier_open, "unfolding the review leaves the checks' fold closed");
}

#[test]
fn a_task_tab_opens_on_its_states_pane_and_a_hand_picked_one_gives_way_when_the_outcome_moves() {
    use crate::taskpane::TaskPane;
    let mut s = AppState::default();
    let running: TaskDetail = serde_json::from_value(json!({"id": "t1", "project": "p", "title": "t1", "state": "running"})).unwrap();
    reduce(&mut s, Msg::OpenTab("p".into(), CentreTab::Task("t1".into())));
    reduce(&mut s, Msg::TaskLoaded("t1".into(), Box::new(Ok(running))));
    assert_eq!(s.task_tabs["t1"].pane, Some(TaskPane::Steps), "a running task opens on its steps");

    reduce(&mut s, Msg::SelectTaskTab("t1".into(), TaskPane::Spec));
    assert_eq!(s.task_tabs["t1"].pane, Some(TaskPane::Spec));
    let again: TaskDetail = serde_json::from_value(json!({"id": "t1", "project": "p", "title": "t1", "state": "running"})).unwrap();
    reduce(&mut s, Msg::TaskLoaded("t1".into(), Box::new(Ok(again))));
    assert_eq!(s.task_tabs["t1"].pane, Some(TaskPane::Spec), "a hand-picked pane survives a re-render");

    let done: TaskDetail = serde_json::from_value(json!({"id": "t1", "project": "p", "title": "t1", "state": "closed", "close_state": "completed"})).unwrap();
    reduce(&mut s, Msg::TaskLoaded("t1".into(), Box::new(Ok(done))));
    assert_eq!(s.task_tabs["t1"].pane, Some(TaskPane::Changes), "a finished task opens on its changes");
    assert_eq!(s.task_tabs["t1"].pane_phase, Some(crate::taskpane::TaskPhase::Done));

    let blocked: TaskDetail = serde_json::from_value(json!({
        "id": "t2", "project": "p", "title": "t2", "state": "awaiting_ruling",
        "reason": "run_agent ended with status \"blocked\": Stopped.\nOpen questions:\n- Which way?",
        "approval": {"required": true, "waiting": true}
    })).unwrap();
    reduce(&mut s, Msg::TaskLoaded("t2".into(), Box::new(Ok(blocked))));
    assert_eq!(s.task_tabs["t2"].pane, Some(TaskPane::Spec), "questions need the spec");

    let t = task("t3", "closed", Some("failed"), &today());
    assert_eq!(TaskTab::default().pane(&t, None), TaskPane::Spec, "the fallback reads the same table: a closed task with no red check opens on the spec");
}

#[test]
fn a_pane_picked_before_the_detail_arrives_survives_its_arrival() {
    use crate::taskpane::{TaskPane, TaskPhase};
    let mut s = AppState::default();
    reduce(&mut s, Msg::OpenTab("p".into(), CentreTab::Task("t1".into())));
    reduce(&mut s, Msg::SelectTaskTab("t1".into(), TaskPane::Spec));
    let running: TaskDetail = serde_json::from_value(json!({"id": "t1", "project": "p", "title": "t1", "state": "running"})).unwrap();
    reduce(&mut s, Msg::TaskLoaded("t1".into(), Box::new(Ok(running))));
    assert_eq!(s.task_tabs["t1"].pane, Some(TaskPane::Spec), "the pane picked before the detail is kept");
    assert_eq!(s.task_tabs["t1"].pane_phase, Some(TaskPhase::Working), "and the detail says which phase it belongs to");
}

#[test]
fn a_knowledge_tab_key_names_its_repository_and_path() {
    assert_eq!(tab_key_knowledge("know:knowledge:specs/a.md"), Some(("knowledge".into(), "specs/a.md".into())));
    assert_eq!(tab_key_knowledge("file:knowledge:a"), None);
    assert_eq!(tab_key_knowledge("know:nocolon"), None);
    assert!(CentreTab::Knowledge { repo: "r".into(), path: "p".into(), title: "t".into() }.knowledge().is_some());
    assert!(CentreTab::File { repo: "r".into(), path: "p".into() }.knowledge().is_none());
}

#[test]
fn the_config_round_trips_and_selecting_a_project_persists_it() {
    let cfg = UiConfig { tab_order: vec!["b".into(), "a".into()], colours: [("a".to_owned(), "green".to_owned())].into_iter().collect(), rail_width: 700.0, sidebar_width: 150.0, selected: Some("b".into()), unfold: false, changed_only: false, titles: [("s1".to_owned(), "Orca".to_owned())].into_iter().collect(), appearance: Appearance::Dark, appearance_override: None, bot_block_open: false };
    assert_eq!(UiConfig::parse("{}").appearance, Appearance::System, "an old ui.json follows the system");
    assert_eq!(UiConfig::parse("{\"appearance\":\"light\"}").appearance, Appearance::Light);
    assert!(dark_appearance(Appearance::Dark, false) && !dark_appearance(Appearance::Light, true) && dark_appearance(Appearance::System, true));
    let text = serde_json::to_string(&cfg).unwrap();
    assert_eq!(UiConfig::parse(&text), cfg);
    assert_eq!(UiConfig::parse("not json"), UiConfig::default());
    let mut s = AppState::default();
    s.projects = vec![project("a"), project("b")];
    s.cfg = cfg;
    let fx = reduce(&mut s, Msg::SelectProject("a".into()));
    assert!(fx.contains(&Effect::SaveConfig) && fx.contains(&Effect::LoadSessions("a".into())));
    assert_eq!(s.cfg.selected.as_deref(), Some("a"));
    assert_eq!(s.ordered_projects().iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), vec!["b", "a"]);
    assert_eq!(reduce(&mut s, Msg::RailResize(100.0, 1440.0)), vec![], "a move writes nothing");
    assert_eq!(s.rail_width(), 360.0, "live, clamped");
    assert_eq!(s.cfg.rail_width, 700.0, "the stored width waits for the drag to end");
    reduce(&mut s, Msg::RailDragEnd);
    assert_eq!(s.cfg.rail_width, 360.0, "the drag ended: stored");
    assert_eq!(s.rail_live, None);
    assert_eq!(reduce(&mut s, Msg::RailResize(360.5, 1440.0)), vec![]);
    assert_eq!(s.rail_live, Some(360.5));
    assert_eq!(reduce(&mut s, Msg::RailDragEnd), vec![], "half a pixel is not a change: nothing written");
    assert_eq!(s.cfg.rail_width, 360.0);
    reduce(&mut s, Msg::RailResize(2000.0, 1440.0));
    assert_eq!(s.rail_width(), 960.0, "the centre keeps its 480");
    reduce(&mut s, Msg::RailReset);
    assert_eq!(s.cfg.rail_width, railgrip::DEFAULT_RAIL_WIDTH);
    assert_eq!(reduce(&mut s, Msg::SetAppearance(Appearance::Light)), vec![Effect::SaveConfig]);
    assert_eq!(s.cfg.appearance, Appearance::Light);
}

#[test]
fn a_full_headless_round_trip_through_the_mock_api() {
    let approved = Arc::new(std::sync::Mutex::new(false));
    let approved2 = approved.clone();
    let m = MockServer::start(move |req| match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/v1/projects") => (200, "application/json", r#"[{"id":"p","workspace":"/w","created_at":"2026-01-01T00:00:00Z","last_opened_at":"2026-01-01T00:00:00Z"}]"#.into()),
        ("GET", "/v1/projects/p") => (200, "application/json", project_json("p").to_string()),
        ("GET", "/v1/status") => (200, "application/json", r#"{"temporal":{"reachable":true},"gateway":{"reachable":true}}"#.into()),
        ("GET", "/v1/tasks?project=p") => {
            let t = if *approved2.lock().unwrap() { task_json("t1", "closed", Some("completed"), "") } else { task_json("t1", "awaiting_ruling", None, "") };
            (200, "application/json", json!([t]).to_string())
        }
        ("GET", "/v1/tasks/t1") => (200, "application/json", json!({"id":"t1","project":"p","title":"t1","state":"awaiting_ruling","worktrees":[{"repo":"app","branch":"main","base_commit":"b0","commit":null}],"approval":{"required":true,"waiting":true,"changes":[{"repo":"app","files":[{"path":"calc.py","additions":1,"deletions":2}]}]}}).to_string()),
        ("GET", "/v1/tasks/t1/diff?repo=app") => (200, "text/plain", "+ a\n- b\n".into()),
        ("GET", "/v1/tasks/t1/activities") => (200, "application/json", json!([{"id":1,"task_id":"t1","kind":"agent","started_at":"t","status":"finished","elapsed_s":3.0,"attempt":1}]).to_string()),
        ("POST", "/v1/tasks/t1/approve") => {
            *approved.lock().unwrap() = true;
            (200, "application/json", json!({"id":"t1","project":"p","title":"t1","state":"closed","close_state":"completed"}).to_string())
        }
        ("GET", "/v1/sessions?project=p") => (200, "application/json", "[]".into()),
        ("POST", "/v1/sessions") => (200, "application/json", json!({"id":"s1","project":"p","role":"developer"}).to_string()),
        ("GET", "/v1/sessions/s1") => (200, "application/json", json!({"id":"s1","project":"p","role":"developer","messages":[]}).to_string()),
        ("POST", "/v1/sessions/s1/messages") => (200, "text/event-stream", "event: text\ndata: \"pong\"\n\nevent: done\ndata: {\"status\":\"done\",\"turns\":1}\n\n".into()),
        _ => (404, "application/json", r#"{"error":"nope","message":req.path.clone()}"#.into()),
    });
    let client = Client::new(format!("http://{}/v1", m.addr()));
    let dir = std::env::temp_dir().join(format!("sandbar-ui-test-{}", std::process::id()));
    let cfg_path = dir.join("ui.json");
    let mut s = AppState::default();
    let mut queue: std::collections::VecDeque<Msg> = [Msg::Start].into();
    let mut steps = 0;
    while let Some(a) = queue.pop_front() {
        steps += 1;
        assert!(steps < 200, "runaway effects");
        for e in reduce(&mut s, a) {
            if matches!(e, Effect::PollEvents(_)) {
                continue;
            }
            let mut sunk: Vec<Msg> = Vec::new();
            let mut sink = |x: Msg| sunk.push(x);
            let next = perform(&e, &client, &cfg_path, &s.cfg, &mut sink);
            queue.extend(sunk);
            queue.push_back(next);
        }
    }
    assert_eq!(s.projects.len(), 1);
    assert_eq!(s.health.health, Health::Ok);
    assert_eq!(s.needs_you("p"), 1);
    assert!(cfg_path.exists());
    let run = |a: Msg, s: &mut AppState| {
        let mut q: std::collections::VecDeque<Msg> = [a].into();
        while let Some(a) = q.pop_front() {
            for e in reduce(s, a) {
                if matches!(e, Effect::PollEvents(_)) {
                    continue;
                }
                let mut sunk: Vec<Msg> = Vec::new();
                let mut sink = |x: Msg| sunk.push(x);
                let next = perform(&e, &client, &cfg_path, &s.cfg, &mut sink);
                q.extend(sunk);
                q.push_back(next);
            }
        }
    };
    run(Msg::OpenTab("p".into(), CentreTab::Task("t1".into())), &mut s);
    assert_eq!(s.task_tabs["t1"].diffs["app"].as_deref(), Ok("+ a\n- b\n"));
    assert_eq!(s.task_tabs["t1"].activities.len(), 1);
    assert!(s.task("t1").unwrap().approval.unwrap().waiting);
    run(Msg::Approve("t1".into()), &mut s);
    let t = s.task("t1").unwrap();
    if t.close_state.is_none() {
        panic!("approve did not close: tab={:?} tasks={:?}", s.task_tabs.get("t1").map(|x| (&x.deciding, &x.error)), s.tasks.get("p"));
    }
    assert_eq!(t.close_state.as_deref(), Some("completed"));
    assert_eq!(s.needs_you("p"), 0);
    run(Msg::NewSession("p".into(), "developer".into()), &mut s);
    s.chat_mut("p").draft = "ping".into();
    run(Msg::SendDraft("p".into()), &mut s);
    let c = s.chat("p");
    assert!(matches!(&c.items[1], ChatItem::Assistant { parts, status, .. } if assistant_text(parts) == "pong" && status.as_deref() == Some("done")), "{:?}", c.items);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_old_control_plane_is_a_notice_and_not_a_database_read() {
    for status in [404u16, 405] {
        let m = MockServer::start(move |req| {
            assert_eq!(req.method, "GET");
            assert_eq!(req.path, "/v1/projects", "the list is asked for once, with no database fallback");
            (status, "application/json", r#"{"error":"nope","message":"?"}"#.into())
        });
        let client = Client::new(format!("http://{}/v1", m.addr()));
        let e = load_projects(&client).unwrap_err();
        assert!(matches!(e, ApiError::Refused { status: s, .. } if s == status));
        let mut state = AppState::default();
        reduce(&mut state, Msg::ProjectsLoaded(Err(e)));
        assert!(state.projects.is_empty());
        assert_eq!(state.notice.as_ref().map(|n| n.text.as_str()), Some(strings::t("notice.projects_too_old")));
    }
}

#[test]
fn projects_come_from_the_list_endpoint_and_their_files_by_id() {
    let m = MockServer::start(|req| match req.path.as_str() {
        "/v1/projects" => (200, "application/json", r#"[{"id":"demo","workspace":"/w","created_at":"2026-01-01T00:00:00Z","last_opened_at":"2026-01-01T00:00:00Z"}]"#.into()),
        "/v1/projects/demo" => (200, "application/json", project_json("demo").to_string()),
        _ => (404, "application/json", "{}".into()),
    });
    let ps = load_projects(&Client::new(format!("http://{}/v1", m.addr()))).unwrap();
    assert_eq!(ps.len(), 1);
    assert_eq!(ps[0].id, "demo");
    assert_eq!(ps[0].workspace, "/w");
    assert_eq!(ps[0].repositories(), vec!["app"]);
}

#[test]
fn an_ended_session_leaves_the_list_is_not_renamed_and_can_only_be_deleted() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    let ended: Session = serde_json::from_value(json!({"id":"s1","project":"p","role":"developer","title":"Orca","ended":true,"ended_at":"2026-01-02T00:00:00Z"})).unwrap();
    let live: Session = serde_json::from_value(json!({"id":"s2","project":"p","role":"developer","title":"Manta"})).unwrap();
    reduce(&mut s, Msg::SessionsLoaded("p".into(), Ok(vec![ended, live])));
    assert_eq!(crate::sidebar::rows(&s.sessions["p"], None, None, &s.cfg, &[], &[], &s.bot_looks("p")).iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["s2"]);
    assert_eq!(crate::sessionlist::rows(&s.sessions["p"], None, None, &s.cfg, &[]).len(), 1);
    s.chat_mut("p").session_id = Some("s1".into());
    s.chat_mut("p").ended = true;
    reduce(&mut s, Msg::EditSession(Some("s1".into()), Some("Nemo".into())));
    let fx = reduce(&mut s, Msg::RenameSession("s1".into(), "Nemo".into()));
    assert!(fx.is_empty(), "nothing goes out for an ended session: {fx:?}");
    assert_eq!(s.notice.as_ref().map(|n| n.text.as_str()), Some(strings::t("session.ended_rename")));
    assert!(s.chat("p").editing.is_none(), "the editor closes with the reason");
    assert!(!s.cfg.titles.contains_key("s1"), "no local name is kept for it");
    s.sessions.get_mut("p").unwrap()[0].ended = false;
    reduce(&mut s, Msg::RenameSession("s2".into(), "Nemo".into()));
    let fx = reduce(&mut s, Msg::SessionRenamed("s2".into(), Err(ApiError::Refused { status: 409, code: "session-ended".into(), message: "session ended".into() })));
    assert!(fx.contains(&Effect::LoadSessions("p".into())) && fx.contains(&Effect::SaveConfig));
    assert_eq!(s.notice.as_ref().map(|n| n.text.as_str()), Some(strings::t("session.ended_refusal")), "not the raw code");
    reduce(&mut s, Msg::SessionsLoaded("p".into(), Ok(vec![serde_json::from_value(json!({"id":"s1","project":"p","role":"developer","title":"Orca","ended":true})).unwrap()])));
    let shown = s.notice.as_ref().map(|n| n.text.clone());
    assert_eq!(reduce(&mut s, Msg::DeleteSession("s1".into())), vec![Effect::DeleteSession("s1".into())], "a delete is the server's to do");
    assert_eq!(s.sessions["p"].len(), 1, "nothing is forgotten here before the server answers");
    assert_eq!(s.notice.as_ref().map(|n| n.text.as_str()), shown.as_deref(), "and nothing is said here before the server answers");
    reduce(&mut s, Msg::SessionDeleted("s1".into(), Ok(json!({ "id": "s1", "deleted": true }))));
    assert!(s.sessions["p"].is_empty() && s.chat("p").session_id.is_none(), "the ended session goes once the server says it did");
}

#[test]
fn deleting_a_session_asks_first_and_forgets_it_here_only_once_the_server_did() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    let bot: Session = serde_json::from_value(json!({"id":"s1","project":"p","role":"bot","title":"nightwatch (p)","kind":"bot","bot_name":"nightwatch","ended":true,"ended_at":"2026-01-02T00:00:00Z"})).unwrap();
    reduce(&mut s, Msg::SessionsLoaded("p".into(), Ok(vec![bot])));
    s.cfg.titles.insert("s1".into(), "an old local name".into());
    s.open_chat("p", "s1");
    s.chat_mut("p").ended = true;
    s.bots.insert("p".into(), vec![Bot { id: "s1".into(), name: "nightwatch".into(), ..Default::default() }]);
    reduce(&mut s, Msg::OpenSheet(Sheet::ConfirmDelete { id: "s1".into() }));
    assert!(matches!(s.sheet, Some(Sheet::ConfirmDelete { ref id }) if id == "s1"), "Delete asks first, as End does");
    assert_eq!(reduce(&mut s, Msg::SheetSubmit), vec![Effect::DeleteSession("s1".into())]);
    assert!(s.sheet.is_none());

    let refused = ApiError::Refused { status: 500, code: "session-delete-failed".into(), message: "session s1 has ended but is not deleted, and stays in the list: removing the transcript failed: cannot remove /data/s1".into() };
    let fx = reduce(&mut s, Msg::SessionDeleted("s1".into(), Err(refused.clone())));
    assert!(fx.is_empty(), "a refused delete changes nothing here: {fx:?}");
    assert_eq!(s.sessions["p"].len(), 1, "the session stays listed");
    assert_eq!(s.chat("p").session_id.as_deref(), Some("s1"), "and stays the open chat");
    assert_eq!(s.notice.as_ref().map(|n| n.text.as_str()), Some(plain_error(&refused).as_str()), "the notice is the server's message");

    let fx = reduce(&mut s, Msg::SessionDeleted("s1".into(), Ok(json!({"id": "s1", "deleted": true, "ended_now": false}))));
    assert_eq!(fx, vec![Effect::LoadSessions("p".into()), Effect::LoadBots("p".into()), Effect::SaveConfig], "the lists are read again and the local name is dropped: {fx:?}");
    assert!(s.sessions["p"].is_empty() && s.bots["p"].is_empty(), "no row and no bot is left here");
    assert!(s.chat_open.get("p").is_none() && !s.chat.contains_key("s1"), "it is no one's open chat");
    assert_eq!(s.chat("p").session_id, None, "the pane is the empty state, ready for a new session");
    assert!(!s.cfg.titles.contains_key("s1"));
    assert_eq!(s.notice.as_ref().map(|n| n.text.as_str()), Some(plain_error(&refused).as_str()), "a delete that then goes through raises nothing new: the refusal before it stays until it is dismissed");

    s.sessions.insert("q".into(), vec![serde_json::from_value(json!({"id":"s2","project":"q","ended":true})).unwrap()]);
    s.chat_open.insert("q".into(), "s2".into());
    s.chat.insert("s2".into(), ChatState { project: "q".into(), session_id: Some("s2".into()), ended: true, ..Default::default() });
    let fx = reduce(&mut s, Msg::SessionDeleted("s2".into(), Ok(json!({"id": "s2", "deleted": true}))));
    assert_eq!(fx, vec![Effect::LoadSessions("q".into()), Effect::LoadBots("q".into())], "another project's deleted session touches that project alone: {fx:?}");
    assert!(s.sessions["q"].is_empty() && s.chat_open.get("q").is_none() && !s.chat.contains_key("s2"));
    assert_eq!(reduce(&mut s, Msg::SessionDeleted("s9".into(), Ok(json!({})))).iter().filter(|e| matches!(e, Effect::SaveConfig)).count(), 0, "an unknown session saves nothing");
}

#[test]
fn ending_a_session_from_its_row_reads_the_list_again_though_its_chat_is_not_open() {
    let mut s = AppState::default();
    s.projects = vec![project("p"), project("q")];
    let bot: Session = serde_json::from_value(json!({"id":"s1","project":"p","role":"bot","title":"nightwatch (p)","kind":"bot","bot_name":"nightwatch","ended":false})).unwrap();
    reduce(&mut s, Msg::SessionsLoaded("p".into(), Ok(vec![bot])));
    assert_eq!(crate::sessionlist::menu_items(s.sessions["p"][0].ended), vec![crate::sessionlist::SessionMenuItem::Rename, crate::sessionlist::SessionMenuItem::End], "a live bot's menu offers End");
    assert_eq!(reduce(&mut s, Msg::EndSession("s1".into())), vec![Effect::EndSession("s1".into())]);
    assert_eq!(reduce(&mut s, Msg::SessionEnded("s1".into(), Ok(json!({"id": "s1", "ended": true, "ended_now": true})))), vec![Effect::LoadSessions("p".into())], "the row's state is the server's: its project's list is read again though no chat of it is open here");
    reduce(&mut s, Msg::SessionsLoaded("p".into(), Ok(vec![serde_json::from_value(json!({"id":"s1","project":"p","role":"bot","title":"nightwatch (p)","kind":"bot","bot_name":"nightwatch","ended":true,"ended_at":"2026-01-02T00:00:00Z"})).unwrap()])));
    assert_eq!(s.sidebar_rows("p").iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["s1"], "the ended bot stays listed");
    assert_eq!(crate::sessionlist::menu_items(s.sessions["p"][0].ended), vec![crate::sessionlist::SessionMenuItem::Delete], "and its menu now offers Delete, and nothing else");
    assert!(reduce(&mut s, Msg::SessionEnded("s-unlisted".into(), Ok(json!({})))).is_empty(), "a session this window neither lists nor has open reads nothing");
}

#[test]
fn a_session_deleted_in_another_window_leaves_this_list_at_the_event() {
    let mut s = AppState::default();
    s.projects = vec![project("p"), project("q")];
    let bot: Session = serde_json::from_value(json!({"id":"s1","project":"p","role":"bot","title":"Orca (p)","kind":"bot","bot_name":"Orca","ended":true,"ended_at":"2026-01-02T00:00:00Z"})).unwrap();
    s.sessions.insert("p".into(), vec![bot]);
    assert_eq!(s.sidebar_rows("p").iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["s1"], "an ended bot stays listed, saying ended");
    s.open_chat("p", "s1");
    s.cfg.titles.insert("s1".into(), "an old local name".into());
    let page = EventsPage { events: vec![serde_json::from_value(json!({"id": 9, "at": "t", "task": "s1", "kind": "session", "change": {"state": "deleted", "project": "p"}})).unwrap()], next: 9, first: 1 };
    let fx = reduce(&mut s, Msg::EventsLoaded(Ok(page)));
    assert!(fx.contains(&Effect::LoadSessions("p".into())) && fx.contains(&Effect::LoadBots("p".into())), "the window that did not delete reads its lists again: {fx:?}");
    assert!(!fx.contains(&Effect::LoadSessions("q".into())), "the event touches the session's project alone: {fx:?}");
    assert!(fx.contains(&Effect::PollEvents(9)));
    assert!(s.chat_open.get("p").is_none() && !s.chat.contains_key("s1") && !s.sessions["p"].iter().any(|x| x.id == "s1"), "a session deleted elsewhere is no one's open chat here: its transcript is gone for good");
    assert!(fx.contains(&Effect::SaveConfig) && !s.cfg.titles.contains_key("s1"), "its local name goes with it");
    s.sessions.insert("p".into(), vec![]);
    assert!(s.sidebar_rows("p").is_empty(), "and the list the server answers without the bot has no row to draw");
    let unknown = EventsPage { events: vec![serde_json::from_value(json!({"id": 10, "at": "t", "task": "s-gone", "kind": "session", "change": {"state": "deleted", "project": "p"}})).unwrap()], next: 10, first: 1 };
    let fx = reduce(&mut s, Msg::EventsLoaded(Ok(unknown)));
    assert!(fx.contains(&Effect::LoadSessions("p".into())) && fx.contains(&Effect::LoadSessions("q".into())), "a session this window never listed may be any project's: every list is read again: {fx:?}");
}

#[test]
fn a_session_is_named_here_until_the_server_names_it_and_can_be_renamed() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    let sess: Session = serde_json::from_value(json!({"id":"s1","project":"p","role":"developer"})).unwrap();
    let fx = reduce(&mut s, Msg::SessionCreated(Ok(sess)));
    assert!(fx.contains(&Effect::SaveConfig));
    let first = s.cfg.titles["s1"].clone();
    assert!(crate::names::NAMES.contains(&first.as_str()), "the local name is a sea animal: {first}");
    assert_eq!(crate::sessionlist::session_title(&s.sessions["p"][0], s.cfg.titles.get("s1").map(String::as_str)), first);
    let sess2: Session = serde_json::from_value(json!({"id":"s2","project":"p","role":"developer"})).unwrap();
    reduce(&mut s, Msg::SessionCreated(Ok(sess2)));
    let second = s.cfg.titles["s2"].clone();
    assert_ne!(second, first, "the second session avoids the first name");
    let many: Vec<Session> = (0..3).map(|i| serde_json::from_value(json!({"id": format!("m{i}"), "project":"p", "role":"developer"})).unwrap()).collect();
    reduce(&mut s, Msg::SessionsLoaded("p".into(), Ok(many)));
    let names: Vec<String> = ["m0", "m1", "m2"].iter().map(|id| s.cfg.titles[*id].clone()).collect();
    assert_eq!(names.len(), 3);
    let taken = [first, second];
    for (i, n) in names.iter().enumerate() {
        assert!(!names[..i].contains(n) && !taken.contains(n), "{names:?}");
    }
    let sess3: Session = serde_json::from_value(json!({"id":"s3","project":"p","role":"developer","title":"Narwhal"})).unwrap();
    reduce(&mut s, Msg::SessionCreated(Ok(sess3)));
    assert!(!s.cfg.titles.contains_key("s3"));
    assert_eq!(crate::sessionlist::session_title(&s.sessions["p"][0], None), "Narwhal");
    let mut listed: Session = serde_json::from_value(json!({"id":"s9","project":"p","role":"developer"})).unwrap();
    listed.id = "s9".into();
    let fx = reduce(&mut s, Msg::SessionsLoaded("p".into(), Ok(vec![listed])));
    let again = s.sessions["p"].clone();
    assert!(fx.contains(&Effect::SaveConfig) && s.cfg.titles.contains_key("s9"));
    assert!(reduce(&mut s, Msg::SessionsLoaded("p".into(), Ok(again))).is_empty(), "already named: nothing written again");
    s.open_chat("p", "s1");
    reduce(&mut s, Msg::EditSession(Some("s1".into()), Some("".into())));
    assert!(reduce(&mut s, Msg::RenameSession("s1".into(), "  ".into())).is_empty());
    assert_eq!(s.notice.as_ref().map(|n| n.text.as_str()), Some(strings::t("session.name_needed")));
    assert_eq!(s.chat("p").editing, Some(("s1".into(), String::new())), "the editor stays");
    reduce(&mut s, Msg::EditSession(Some("s1".into()), Some("Divider work".into())));
    let fx = reduce(&mut s, Msg::RenameSession("s1".into(), " Divider work ".into()));
    assert_eq!(fx, vec![Effect::SaveConfig, Effect::RenameSession("s1".into(), "Divider work".into())]);
    assert_eq!(s.cfg.titles["s1"], "Divider work", "the name is kept at once");
    assert_eq!(s.chat("p").editing, None, "the editor closed");
    assert!(reduce(&mut s, Msg::SessionRenamed("s1".into(), Err(crate::api::ApiError::Refused { status: 405, code: String::new(), message: String::new() }))).is_empty(), "an older server: the local name stands");
    assert_eq!(s.cfg.titles["s1"], "Divider work");
    reduce(&mut s, Msg::SessionRenamed("s1".into(), Ok(json!({"title": "Narwhal"}))));
    assert_eq!(s.cfg.titles["s1"], "Narwhal", "the server's answer wins when it has one");
    s.notice = None;
    s.sessions.insert("p".into(), vec![serde_json::from_value(json!({"id": "s1", "project": "p", "title": "Narwhal"})).unwrap()]);
    reduce(&mut s, Msg::EditSession(Some("s1".into()), Some("Divider work".into())));
    reduce(&mut s, Msg::RenameSession("s1".into(), "Divider work".into()));
    assert_eq!(s.cfg.titles["s1"], "Divider work", "shown at once while the call is out");
    let taken = "title \"Turtle\" is already used by an open session; the next free generated name is \"Marlin\"";
    let fx = reduce(&mut s, Msg::SessionRenamed("s1".into(), Err(crate::api::ApiError::Refused { status: 409, code: "session-title-taken".into(), message: taken.into() })));
    assert_eq!(fx, vec![Effect::SaveConfig, Effect::LoadSessions("p".into())], "the server's title is put back and saved; the list is read again");
    assert_eq!(s.cfg.titles["s1"], "Narwhal");
    assert_eq!(s.sessions["p"][0].title.as_deref(), Some("Narwhal"), "the row shows the server's title again");
    let c = s.chat("p");
    assert_eq!(c.editing, Some(("s1".into(), "Divider work".into())), "the editor is back with the refused text");
    assert_eq!(c.rename_error, Some(("s1".into(), taken.into())));
    assert!(s.notice.is_none(), "no toast: the message is under the field");
    reduce(&mut s, Msg::EditSession(None, None));
    assert!(s.chat("p").rename_error.is_none(), "closing the editor clears the message");
    reduce(&mut s, Msg::RenameSession("s1".into(), "Narwhal".into()));
    reduce(&mut s, Msg::SessionRenamed("s1".into(), Err(crate::api::ApiError::Refused { status: 400, code: "session-refused".into(), message: "bad".into() })));
    assert_eq!(s.chat("p").turn_error.as_deref(), Some("bad"), "another refusal is the session's own error row: the server's words, not its status and code");
    assert!(s.notice.is_none(), "the rename's failure is not a window notice");
    assert_eq!(plain_error(&crate::api::ApiError::Refused { status: 409, code: "x".into(), message: "  ".into() }), "409 x:   ", "no words: the code and status");
    reduce(&mut s, Msg::OpenSheet(Sheet::ConfirmEnd { id: "s1".into() }));
    assert_eq!(reduce(&mut s, Msg::SheetSubmit), vec![Effect::EndSession("s1".into())]);
    assert!(s.sheet.is_none());
}

#[test]
fn used_bot_names_reads_open_sessions_bots_and_bot_branches() {
    let mut s = AppState::default();
    s.sessions.insert("p".into(), vec![
        Session { id: "s1".into(), project: "p".into(), title: Some("Manta".into()), ..Default::default() },
        Session { id: "s2".into(), project: "p".into(), title: Some("Nemo".into()), ended: true, ..Default::default() },
    ]);
    s.bots.insert("p".into(), vec![Bot { name: "nightwatch".into(), ..Default::default() }]);
    s.tasks.insert("p".into(), vec![Task { worktrees: vec![json!({"branch": "bot/Krill"}), json!({"merge_source": "bot/Heron"})], ..Default::default() }]);
    let used = used_bot_names(&s, "p");
    assert!(used.contains("Manta") && used.contains("nightwatch") && used.contains("Krill") && used.contains("Heron"));
    assert!(!used.contains("Nemo"), "an ended session is not in use");
}

#[test]
fn a_first_switch_to_full_access_asks_first_and_later_switches_in_the_session_do_not() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    s.chat_mut("p").permission = Some("workspace-write".into());
    assert!(reduce(&mut s, Msg::SetPermission("s1".into(), "extended".into())).is_empty());
    assert!(reduce(&mut s, Msg::SetPermission("s1".into(), "full-access".into())).is_empty());
    assert!(matches!(&s.sheet, Some(Sheet::ConfirmFullAccess { id }) if id == "s1"));
    assert_eq!(s.chat("p").permission.as_deref(), Some("workspace-write"), "nothing changed yet");
    reduce(&mut s, Msg::CloseSheet);
    assert!(s.sheet.is_none() && s.full_access_confirmed.is_empty());
    reduce(&mut s, Msg::SetPermission("s1".into(), "full-access".into()));
    assert_eq!(reduce(&mut s, Msg::SheetSubmit), vec![Effect::SetPermission("s1".into(), "full-access".into())]);
    assert!(s.sheet.is_none());
    assert_eq!(s.chat("p").permission.as_deref(), Some("workspace-write"), "not before the server answered");
    reduce(&mut s, Msg::PermissionSet("s1".into(), Ok(json!({"id": "s1", "permission": "full-access"}))));
    assert_eq!(s.chat("p").permission.as_deref(), Some("full-access"));
    assert_eq!(reduce(&mut s, Msg::SetPermission("s1".into(), "read-only".into())), vec![Effect::SetPermission("s1".into(), "read-only".into())]);
    reduce(&mut s, Msg::PermissionSet("s1".into(), Ok(json!({"permission": "read-only"}))));
    assert_eq!(reduce(&mut s, Msg::SetPermission("s1".into(), "full-access".into())), vec![Effect::SetPermission("s1".into(), "full-access".into())], "no sheet the second time");
    assert!(s.sheet.is_none());
    s.chat_mut("p").session_id = Some("s2".into());
    assert!(reduce(&mut s, Msg::SetPermission("s2".into(), "full-access".into())).is_empty());
    assert!(matches!(&s.sheet, Some(Sheet::ConfirmFullAccess { id }) if id == "s2"));
    s.sheet = None;
    s.chat_mut("p").session_id = Some("s3".into());
    s.chat_mut("p").permission = Some("full-access".into());
    assert_eq!(reduce(&mut s, Msg::SetPermission("s3".into(), "full-access".into())), vec![Effect::SetPermission("s3".into(), "full-access".into())]);
    assert!(s.sheet.is_none());
    s.chat_mut("p").session_id = Some("s2".into());
    s.sheet = Some(Sheet::ConfirmFullAccess { id: "s2".into() });
    reduce(&mut s, Msg::SheetSubmit);
    let fx = reduce(&mut s, Msg::PermissionSet("s2".into(), Err(crate::api::ApiError::Refused { status: 400, code: "permission-invalid".into(), message: "no such permission".into() })));
    assert_eq!(fx, vec![Effect::LoadSession("s2".into())]);
    assert_eq!(s.chat("p").turn_error.as_deref(), Some("no such permission"));
    assert!(s.notice.is_none(), "a session's own failure is not a window notice");
}

#[test]
fn a_model_change_goes_out_and_a_failed_one_learns_the_real_model() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    s.chat_mut("p").model = Some("old".into());
    assert!(reduce(&mut s, Msg::SetModel("s1".into(), "  ".into())).is_empty());
    assert_eq!(reduce(&mut s, Msg::SetModel("s1".into(), "new".into())), vec![Effect::SetModel("s1".into(), "new".into())]);
    assert_eq!(s.chat("p").model.as_deref(), Some("new"), "shown at once");
    assert!(s.chat("p").model_changing);
    reduce(&mut s, Msg::ModelSet("s1".into(), Ok(json!({"model": "new"}))));
    assert!(!s.chat("p").model_changing);
    reduce(&mut s, Msg::SetModel("s1".into(), "other".into()));
    let fx = reduce(&mut s, Msg::ModelSet("s1".into(), Err(crate::api::ApiError::Refused { status: 400, code: "model-unknown".into(), message: "no such model".into() })));
    assert_eq!(fx, vec![Effect::LoadSession("s1".into())]);
    assert_eq!(s.chat("p").turn_error.as_deref(), Some("no such model"));
    assert!(s.notice.is_none(), "a session's own failure is not a window notice");
    let sess: Session = serde_json::from_value(json!({"id":"s1","project":"p","role":"developer","model":"new","models_available":["new",{"id":"old","vision":true}],
        "messages":[{"id":1,"at":"t","role":"system","text":"model set to new"},{"id":2,"at":"t","role":"user","text":"hi"}]})).unwrap();
    reduce(&mut s, Msg::SessionLoaded(Ok(sess)));
    let c = s.chat("p");
    assert_eq!(c.notices, vec![("t".to_owned(), "model set to new".to_owned())]);
    assert_eq!(c.items.len(), 1);
    assert_eq!(c.models_available, vec![ModelChoice { id: "new".into(), vision: false }, ModelChoice { id: "old".into(), vision: true }]);
    reduce(&mut s, Msg::ModelsLoaded(Err(crate::api::ApiError::Unreachable("x".into()))));
    assert!(s.models_error);
    reduce(&mut s, Msg::ModelsLoaded(Ok(vec![ModelEntry { id: "new".into(), provider: Some("deepseek".into()), health: None }])));
    assert!(!s.models_error && s.models[0].id == "new");
}

#[test]
fn add_project_offers_to_create_the_file_when_the_folder_can_hold_one() {
    let mut s = AppState::default();
    let root = std::env::temp_dir().join(format!("sandbar-add-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let app = root.join("app");
    std::fs::create_dir_all(app.join(".git/refs/heads")).unwrap();
    std::fs::write(app.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(app.join(".git/refs/heads/main"), "0123456789abcdef0123456789abcdef01234567\n").unwrap();
    let p = root.to_string_lossy().to_string();
    reduce(&mut s, Msg::OpenSheet(Sheet::AddProject { path: p.clone(), error: None, offer: None }));
    let live = "project-link: /private/tmp/x/sandbar.project is missing (a workspace root needs a sandbar.project link): No such file or directory (os error 2)";
    let fx = reduce(&mut s, Msg::ProjectAdded(Err(crate::api::ApiError::Refused { status: 400, code: "project-refused".into(), message: live.into() })));
    assert!(matches!(&fx[0], Effect::ExamineFolder(path, _, _) if path == &root), "{fx:?}");
    let next = perform(&fx[0].clone(), &Client::new("http://127.0.0.1:1/v1"), &std::env::temp_dir(), &s.cfg, &mut |_| panic!("no stream"));
    assert!(matches!(next, Msg::FolderExamined(crate::projectfile::Next::OfferCreate(_))), "a missing link in a folder with a repository is the create offer");
    reduce(&mut s, Msg::ProjectAdded(Err(crate::api::ApiError::Refused { status: 400, code: "project-refused".into(), message: "repository-git: app has no commits".into() })));
    assert!(matches!(&s.sheet, Some(Sheet::AddProject { error: Some(e), .. }) if e.ends_with("repository-git: app has no commits")));
    reduce(&mut s, Msg::ProjectAdded(Err(crate::api::ApiError::Refused { status: 400, code: "project-refused".into(), message: live.into() })));
    assert!(matches!(&s.sheet, Some(Sheet::AddProject { offer: None, .. })), "nothing is offered before the folder is examined");
    let next = crate::projectfile::next_step("project-link", "missing", &root);
    reduce(&mut s, Msg::FolderExamined(next));
    let Some(Sheet::AddProject { offer: Some(o), error, .. }) = s.sheet.clone() else { panic!("{:?}", s.sheet) };
    assert!(error.is_none() && !o.confirm && o.folder.repos[0].id == "app");
    assert_eq!(reduce(&mut s, Msg::SheetSubmit), vec![Effect::AddProject(p.clone())], "before confirming, nothing is written");
    reduce(&mut s, Msg::OfferCreate);
    assert!(matches!(&s.sheet, Some(Sheet::AddProject { offer: Some(o), .. }) if o.confirm));
    assert_eq!(reduce(&mut s, Msg::SheetSubmit), vec![Effect::WriteProjectFile(root.clone())]);
    let cfg_path = std::env::temp_dir().join("sandbar-add-ui.json");
    let mut sunk = Vec::new();
    let written = perform(&Effect::WriteProjectFile(root.clone()), &Client::new("http://127.0.0.1:1/v1"), &cfg_path, &s.cfg, &mut |m| sunk.push(m));
    assert!(matches!(written, Msg::ProjectFileWritten(Ok(()))));
    assert_eq!(reduce(&mut s, written), vec![Effect::AddProject(p.clone())], "written: the project is added again");
    assert!(root.join("app/sandbar.project").exists() && root.join("sandbar.project").is_symlink());
    assert!(sunk.is_empty());
    let added: Project = serde_json::from_value(project_json("app")).unwrap();
    reduce(&mut s, Msg::ProjectAdded(Ok(added)));
    assert!(s.sheet.is_none() && s.selected.as_deref() == Some("app"));
    let bare = root.join("bare");
    std::fs::create_dir_all(&bare).unwrap();
    let next = crate::projectfile::next_step("project-link", "missing", &bare);
    assert!(matches!(next, crate::projectfile::Next::NoRepository(_)));
    assert!(add_refusal_text(&crate::api::ApiError::Refused { status: 422, code: "repository-git".into(), message: "no commits".into() }).ends_with("no commits"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn picking_a_file_keeps_it_for_the_task() {
    let mut s = AppState::default();
    reduce(&mut s, Msg::SelectDiffFile("t1".into(), "app".into(), "calc.py".into()));
    reduce(&mut s, Msg::SelectDiffFile("t1".into(), "app".into(), "lib.py".into()));
    assert_eq!(s.task_tabs["t1"].diff_file["app"], "lib.py");
}

#[test]
fn reopening_a_closed_task_prefills_a_new_one_and_the_repo_choice_is_kept() {
    let mut s = AppState::default();
    s.tasks.insert("p".into(), vec![task("t1", "closed", Some("canceled"), "")]);
    reduce(&mut s, Msg::ReopenTask("t1".into()));
    assert_eq!(s.sheet, Some(Sheet::NewTask { title: "t1".into(), desc: String::new(), workflow: None, error: None }));
    reduce(&mut s, Msg::SelectDiffRepo("t1".into(), "lib".into()));
    assert_eq!(s.task_tabs["t1"].diff_repo.as_deref(), Some("lib"));
}

#[test]
fn task_details_merge_with_the_list_row() {
    let mut s = AppState::default();
    s.tasks.insert("p".into(), vec![task("t1", "running", None, "")]);
    let d: TaskDetail = serde_json::from_value(json!({"id":"t1","project":"p","title":"renamed","state":"","approval":{"waiting":false}})).unwrap();
    reduce(&mut s, Msg::TaskLoaded("t1".into(), Box::new(Ok(d))));
    let t = s.task("t1").unwrap();
    assert_eq!(t.title, "renamed");
    assert_eq!(t.state, "running", "an empty detail state keeps the list's");
    assert!(t.approval.is_some());
}

#[test]
fn a_reloaded_list_keeps_a_waiting_rows_action() {
    let listed = |waiting_for: &str| -> Vec<Task> {
        serde_json::from_value(json!([{
            "id": "t1", "project": "p", "title": "t1", "state": "awaiting_ruling",
            "approval": {"required": true, "waiting": true, "waiting_for": waiting_for, "changes": []},
        }]))
        .unwrap()
    };
    let mut s = AppState::default();
    reduce(&mut s, Msg::TasksLoaded("p".into(), Ok(listed("approval"))));
    assert_eq!(crate::tasklist::wait_action(&s.tasks["p"][0]), Some(crate::taskactions::TaskAction::Approve), "the list row alone offers the approve");
    reduce(&mut s, Msg::TasksLoaded("p".into(), Ok(listed("approval"))));
    assert_eq!(crate::tasklist::wait_action(&s.tasks["p"][0]), Some(crate::taskactions::TaskAction::Approve), "the reload keeps the decision the row carries");
    assert_eq!(s.tasks["p"][0].approval.as_ref().and_then(|a| a.waiting_for.as_deref()), Some("approval"));
    reduce(&mut s, Msg::TasksLoaded("p".into(), Ok(listed("round"))));
    reduce(&mut s, Msg::TasksLoaded("p".into(), Ok(listed("round"))));
    assert_eq!(crate::tasklist::wait_action(&s.tasks["p"][0]), Some(crate::taskactions::TaskAction::Continue));
}

#[test]
fn a_running_round_is_kept_with_its_arrival_and_the_tick_reads_the_rows_again() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    let live = json!({"kind": "agent", "round": 1, "elapsed_s": 100.0, "model": "glm-5.4", "model_calls": 3, "tool_calls": 5,
                      "tokens": {"input": 1000, "output": 100, "cached": 900},
                      "step": {"number": 4, "phase": "tool", "for_s": 2.0, "tool": {"name": "edit", "path": "src/rail.rs"}},
                      "files": [{"repo": "app", "additions": 10, "deletions": 3, "files": [{"path": "src/rail.rs", "status": "modified", "additions": 10, "deletions": 3}]}],
                      "timeline": [{"id": "worked", "status": "current", "elapsed_s": 100.0}]});
    let listed: Vec<Task> = serde_json::from_value(json!([{"id":"t1","project":"p","title":"Sort the rail","state":"running","created_at":"","modified_at":"","worktrees":[{"repo":"app"}],"live": live}])).unwrap();
    assert_eq!(listed[0].live_at_ms, 0, "the server sends no clock");
    reduce(&mut s, Msg::TasksLoaded("p".into(), Ok(listed)));
    let row = &s.tasks["p"][0];
    assert!(row.live.is_some() && row.live_at_ms > 0, "a list row that carries a round is stamped when it arrives");
    assert_eq!(row.live.as_ref().unwrap().step.tool.as_ref().and_then(|t| t.path.as_deref()), Some("src/rail.rs"));

    let d: TaskDetail = serde_json::from_value(json!({"id":"t1","project":"p","title":"Sort the rail","state":"running","worktrees":[{"repo":"app"}],"live": live})).unwrap();
    reduce(&mut s, Msg::TaskLoaded("t1".into(), Box::new(Ok(d))));
    assert!(s.task("t1").unwrap().live_at_ms > 0, "the detail's round is stamped too");
    s.selected = Some("p".into());
    s.open_tab("p", CentreTab::Task("t1".into()));
    let fx = reduce(&mut s, Msg::Tick);
    assert!(fx.contains(&Effect::LoadTask("t1".into())) && fx.contains(&Effect::LoadDiff("t1".into(), "app".into())));
    assert!(fx.contains(&Effect::LoadActivities("t1".into())), "the open tab's rows are read again with it: {fx:?}");

    let d: TaskDetail = serde_json::from_value(json!({"id":"t1","project":"p","title":"Sort the rail","state":"verifying","worktrees":[{"repo":"app"}]})).unwrap();
    reduce(&mut s, Msg::TaskLoaded("t1".into(), Box::new(Ok(d))));
    assert!(s.task("t1").unwrap().live.is_none(), "the detail says there is no round any more");
    assert!(s.tasks["p"][0].live.is_none(), "and so does the rail's row: {:?}", s.tasks["p"][0].live);
    assert_eq!(s.task("t1").unwrap().state, "verifying");
}

#[test]
fn a_tooltip_covers_the_live_pages_like_a_sheet_and_its_close_shows_them_again() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    s.live = crate::livehtml::LiveState { for_: Some(("p".into(), None)), live: vec!["a".to_owned()], ..Default::default() };
    reduce(&mut s, Msg::Noop);
    assert!(!s.live.covered && s.live.visible() == vec!["a"], "a page in view is shown: {:?}", s.live);
    reduce(&mut s, Msg::LiveTooltip(true));
    assert!(s.live.tooltip && s.live.covered && s.live.visible().is_empty(), "so every page is hidden: {:?}", s.live);
    assert!(s.live.is_live("a"), "…but stays live: it comes back with the tooltip");
    reduce(&mut s, Msg::OpenSheet(Sheet::NewTask { title: String::new(), desc: String::new(), workflow: None, error: None }));
    reduce(&mut s, Msg::CloseSheet);
    assert!(s.live.covered, "the tooltip still covers: {:?}", s.live);
    reduce(&mut s, Msg::LiveTooltip(false));
    assert!(!s.live.tooltip && !s.live.covered && s.live.visible() == vec!["a"], "the tooltip is gone: {:?}", s.live);
    s.notice = Some(Notice { text: "copied".into() });
    reduce(&mut s, Msg::Noop);
    assert!(!s.live.covered && s.live.visible() == vec!["a"], "a notice does not hide the pages: {:?}", s.live);
}

#[test]
fn leaving_the_chat_clears_the_live_pages_by_any_way_out() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    s.live = crate::livehtml::LiveState { for_: Some(("p".into(), None)), wanted: vec!["a".to_owned(), "b".to_owned()], live: vec!["a".to_owned()], failed: ["b".to_owned()].into_iter().collect(), ..Default::default() };
    reduce(&mut s, Msg::Noop);
    assert_eq!(s.live.visible(), vec!["a"], "a page in view is shown: {:?}", s.live);
    reduce(&mut s, Msg::OpenTab("p".into(), CentreTab::Task("t1".into())));
    assert!(matches!(s.active_of("p"), CentreTab::Task(_)) && s.live.wanted.is_empty() && s.live.live.is_empty() && s.live.failed.is_empty() && s.live.visible().is_empty(), "nothing is live under another tab: {:?}", s.live);
    reduce(&mut s, Msg::CloseActiveTab);
    assert!(matches!(s.active_of("p"), CentreTab::Chat) && s.live.live.is_empty(), "the window reports what is live again: {:?}", s.live);
    s.live.live = vec!["a".to_owned()];
    reduce(&mut s, Msg::ProjectRemoved("p".into(), Ok(Value::Null)));
    assert!(s.projects.is_empty() && s.selected_id().is_none());
    assert!(s.live.wanted.is_empty() && s.live.live.is_empty() && s.live.visible().is_empty(), "no project, nothing live: {:?}", s.live);
}

fn running_row(elapsed_s: f64) -> Task {
    Task { id: "t".into(), project: "p".into(), title: "t".into(), state: "running".into(), live: Some(crate::model::LiveRound { kind: "agent".into(), elapsed_s, ..Default::default() }), ..Default::default() }
}

#[test]
fn a_refresh_whose_answer_says_the_same_changes_nothing_the_window_draws() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    reduce(&mut s, Msg::TasksLoaded("p".into(), Ok(vec![running_row(10.0)])));
    assert!(!s.unchanged, "the first answer is a change");
    let arriving = s.tasks["p"][0].live_at_ms;
    assert!(arriving > 0, "a running round's reading is stamped with its arrival");

    reduce(&mut s, Msg::TasksLoaded("p".into(), Ok(vec![running_row(10.0)])));
    assert!(s.unchanged, "the same rows ask the window for no frame");
    assert_eq!(s.tasks["p"][0].live_at_ms, arriving, "…and the reading keeps the time it arrived, not the time it was re-read");

    reduce(&mut s, Msg::TasksLoaded("p".into(), Ok(vec![running_row(15.0)])));
    assert!(!s.unchanged, "a round that moved on is a change the window draws");
    assert!(s.tasks["p"][0].live_at_ms >= arriving, "…and its reading is stamped");
    assert_eq!(s.tasks["p"][0].live.as_ref().map(|l| l.elapsed_s), Some(15.0), "…and reads the round that moved on");
}

#[test]
fn an_idle_tick_changes_nothing_and_a_task_confined_to_its_tab_is_not_read() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    let fx = reduce(&mut s, Msg::Tick);
    assert!(s.unchanged, "a refresh that reads nothing new asks for no frame");
    assert!(fx.iter().all(|e| !matches!(e, Effect::LoadTask(_) | Effect::LoadActivities(_))), "no task is on screen, so no task detail is read: {fx:?}");

    s.task_tabs.insert("t".into(), TaskTab::default());
    let fx = reduce(&mut s, Msg::Tick);
    assert!(fx.iter().all(|e| !matches!(e, Effect::LoadTask(_))), "a task in a tab behind the chat is not read: {fx:?}");

    s.open_tab("p", CentreTab::Task("t".into()));
    let fx = reduce(&mut s, Msg::Tick);
    assert!(fx.contains(&Effect::LoadTask("t".into())), "the task on screen is read: {fx:?}");
}

fn listed(id: &str, busy: bool) -> Session {
    serde_json::from_value(json!({"id": id, "project": "p", "role": "developer", "title": "Orca", "busy": busy})).unwrap()
}

fn answer(id: &str, busy: bool) -> Session {
    serde_json::from_value(json!({"id": id, "project": "p", "role": "developer", "busy": busy})).unwrap()
}

fn opened(s: &mut AppState, id: &str, busy: bool) {
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    s.sessions.insert("p".into(), vec![listed(id, busy)]);
    reduce(s, Msg::PickSession("p".into(), id.into()));
    reduce(s, Msg::SessionLoaded(Ok(answer(id, busy))));
    let c = s.chat("p");
    assert!(c.loaded && c.streaming == busy && c.session_id.as_deref() == Some(id), "the window read the session from the server, and shows what it said");
}

#[test]
fn a_list_refresh_that_disagrees_with_the_open_chat_asks_for_that_session_again() {
    let mut s = AppState::default();
    opened(&mut s, "s", true);

    let fx = reduce(&mut s, Msg::SessionsLoaded("p".into(), Ok(vec![listed("s", false)])));
    assert_eq!(fx, vec![Effect::LoadSession("s".into())], "the server no longer runs the turn the chat still shows: that one session is read again, and nothing else");
    assert!(!s.unchanged, "a refresh that asks for a read again is not an idle one");
    assert!(s.chat("p").streaming, "the list alone cuts nothing: the chat waits for the answer");

    let fx = reduce(&mut s, Msg::SessionLoaded(Ok(answer("s", false))));
    assert!(fx.is_empty(), "a session at rest asks for nothing more: {fx:?}");
    let c = s.chat("p");
    assert!(!c.streaming && !c.turn.is_running(), "the thinking line is gone: the chat shows the session the server answered");
    let row = s.sessions["p"].iter().find(|r| r.id == "s").unwrap();
    assert!(!row.busy && row.busy == c.streaming, "…and the sidebar says the same");
}

#[test]
fn a_turn_that_started_while_the_list_was_in_flight_is_not_cut_by_it() {
    let mut s = AppState::default();
    opened(&mut s, "s", false);
    reduce(&mut s, Msg::TurnStarted("s".into()));
    assert!(s.chat("p").streaming, "a turn began while the list was on its way");

    let fx = reduce(&mut s, Msg::SessionsLoaded("p".into(), Ok(vec![listed("s", false)])));
    assert_eq!(fx, vec![Effect::LoadSession("s".into())], "the list is older than the chat: the server is asked again, not obeyed");
    assert!(!s.unchanged, "the same list, but a read again: the window does not rest");
    assert!(s.chat("p").streaming, "the list alone cuts nothing");

    let fx = reduce(&mut s, Msg::SessionLoaded(Ok(answer("s", true))));
    assert!(fx.is_empty(), "a turn the window is not asked to move: {fx:?}");
    let c = s.chat("p");
    assert!(c.streaming && c.turn.is_running(), "the server runs the turn: the chat still shows it, and its thinking line stays");
}

#[test]
fn a_list_refresh_that_agrees_with_the_open_chat_asks_for_nothing() {
    let mut s = AppState::default();
    opened(&mut s, "s", false);
    let fx = reduce(&mut s, Msg::SessionsLoaded("p".into(), Ok(vec![listed("s", false)])));
    assert!(fx.is_empty() && s.unchanged, "both at rest, and the same list: nothing is asked and no frame is wanted: {fx:?}");

    reduce(&mut s, Msg::TurnStarted("s".into()));
    let fx = reduce(&mut s, Msg::SessionsLoaded("p".into(), Ok(vec![listed("s", true)])));
    assert!(fx.is_empty(), "the list caught up with the turn: {fx:?}");
    let fx = reduce(&mut s, Msg::SessionsLoaded("p".into(), Ok(vec![listed("s", true)])));
    assert!(fx.is_empty() && s.unchanged, "both running, and the same list: nothing is asked and no frame is wanted: {fx:?}");
    assert!(s.chat("p").streaming, "and the turn goes on");
}

#[test]
fn a_turn_started_elsewhere_is_shown_by_the_open_chat_after_one_refresh() {
    let mut s = AppState::default();
    opened(&mut s, "s", false);

    let fx = reduce(&mut s, Msg::SessionsLoaded("p".into(), Ok(vec![listed("s", true)])));
    assert_eq!(fx, vec![Effect::LoadSession("s".into())], "the sidebar sees a turn the open chat does not: that one session is read again");
    assert!(!s.chat("p").streaming, "the list alone shows nothing: the chat waits for the answer");

    let fx = reduce(&mut s, Msg::SessionLoaded(Ok(answer("s", true))));
    assert!(fx.is_empty(), "a turn the window does not own asks for nothing more: {fx:?}");
    let c = s.chat("p");
    assert!(c.streaming && c.turn.is_running() && !c.turn.attached, "the open chat shows the turn now, as one it found running");
}

#[test]
fn a_chat_with_no_session_or_one_the_list_lacks_asks_for_nothing() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    reduce(&mut s, Msg::SessionsLoaded("p".into(), Ok(vec![listed("s", true)])));
    let fx = reduce(&mut s, Msg::SessionsLoaded("p".into(), Ok(vec![listed("s", true)])));
    assert!(fx.is_empty() && s.unchanged, "no chat is open on the project, and the list is the same: nothing is asked and no frame is wanted: {fx:?}");

    s.chat_mut("p").draft = "typed before a session is picked".into();
    let fx = reduce(&mut s, Msg::SessionsLoaded("p".into(), Ok(vec![listed("s", true)])));
    assert!(fx.is_empty() && s.unchanged, "a chat with no session of its own: {fx:?}");

    reduce(&mut s, Msg::PickSession("p".into(), "gone".into()));
    reduce(&mut s, Msg::SessionLoaded(Ok(answer("gone", true))));
    assert!(s.chat("p").streaming, "the chat shows a turn of its own session");
    let fx = reduce(&mut s, Msg::SessionsLoaded("p".into(), Ok(vec![listed("s", true)])));
    assert!(fx.is_empty() && s.unchanged, "a list that does not carry the open chat's session says nothing about it: {fx:?}");
    assert!(s.chat("p").streaming, "…and the chat goes on as it was");
}

#[test]
fn a_read_already_on_its_way_is_not_asked_for_twice() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    s.sessions.insert("p".into(), vec![listed("s", false)]);
    let fx = reduce(&mut s, Msg::PickSession("p".into(), "s".into()));
    assert_eq!(fx, vec![Effect::LoadSession("s".into())], "a switch asks for the session's read");

    let fx = reduce(&mut s, Msg::SessionsLoaded("p".into(), Ok(vec![listed("s", true)])));
    assert!(fx.is_empty(), "the chat has not read its session yet: the read on its way answers the list too: {fx:?}");
}

fn user_words(c: &ChatState) -> Vec<String> {
    c.items.iter().filter_map(|i| match i {
        ChatItem::User { text, .. } => Some(text.clone()),
        _ => None,
    }).collect()
}

#[test]
fn two_sessions_of_one_project_keep_their_own_chat() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    s.sessions.insert("p".into(), vec![
        serde_json::from_value(json!({"id": "261208-piG7", "project": "p", "role": "developer", "title": "Pollock"})).unwrap(),
        serde_json::from_value(json!({"id": "261208-nhKl", "project": "p", "role": "developer", "title": "Conch"})).unwrap(),
    ]);
    let a: Session = serde_json::from_value(json!({"id": "261208-piG7", "project": "p", "role": "developer", "messages": [{"id": 1, "at": "t", "role": "user", "text": "only the first"}]})).unwrap();
    let b: Session = serde_json::from_value(json!({"id": "261208-nhKl", "project": "p", "role": "developer", "messages": [{"id": 1, "at": "t", "role": "user", "text": "only the second"}]})).unwrap();

    reduce(&mut s, Msg::PickSession("p".into(), "261208-piG7".into()));
    reduce(&mut s, Msg::SessionLoaded(Ok(a.clone())));
    assert_eq!(user_words(&s.chat("p")), vec!["only the first".to_string()]);
    s.chat_mut("p").draft = "a draft for the first".into();
    s.chat_mut("p").reader = Some(Reader { top: 120., following: false, unseen: true });
    s.chat_mut("p").expanded_tool_groups.insert((0, 0));
    s.chat_mut("p").expanded_details.insert(0);
    s.chat_mut("p").strip_folded = true;

    reduce(&mut s, Msg::PickSession("p".into(), "261208-nhKl".into()));
    reduce(&mut s, Msg::SessionLoaded(Ok(b.clone())));
    let second = s.chat("p");
    assert_eq!(user_words(&second), vec!["only the second".to_string()], "the second session shows its own stream");
    assert_eq!(second.draft, "", "and its own draft, which is empty");
    assert!(second.reader.is_none());
    s.chat_mut("p").draft = "a draft for the second".into();
    s.chat_mut("p").reader = Some(Reader { top: 40., following: true, unseen: false });

    reduce(&mut s, Msg::PickSession("p".into(), "261208-piG7".into()));
    reduce(&mut s, Msg::SessionLoaded(Ok(a)));
    let first = s.chat("p");
    assert_eq!(user_words(&first), vec!["only the first".to_string()], "back on the first, its stream is the one shown");
    assert_eq!(first.draft, "a draft for the first", "its draft came back");
    assert_eq!(first.reader, Some(Reader { top: 120., following: false, unseen: true }), "its reading place came back");
    assert!(first.expanded_tool_groups.contains(&(0, 0)) && first.expanded_details.contains(&0) && first.strip_folded, "its folded state came back");
}

#[test]
fn a_bot_and_a_person_session_of_one_project_do_not_mix() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    s.sessions.insert("p".into(), vec![
        serde_json::from_value(json!({"id": "person", "project": "p", "role": "developer", "title": "Orca"})).unwrap(),
        serde_json::from_value(json!({"id": "bot", "project": "p", "role": "developer", "title": "Pollock", "kind": "bot", "bot_name": "Pollock", "bot_goal": "watch the pier"})).unwrap(),
    ]);
    let person: Session = serde_json::from_value(json!({"id": "person", "project": "p", "role": "developer", "messages": [{"id": 1, "at": "t", "role": "user", "text": "the person's words"}]})).unwrap();
    let bot: Session = serde_json::from_value(json!({"id": "bot", "project": "p", "role": "developer", "kind": "bot", "bot_name": "Pollock", "bot_goal": "watch the pier", "messages": [{"id": 1, "at": "t", "role": "user", "text": "the bot's words"}]})).unwrap();

    reduce(&mut s, Msg::PickSession("p".into(), "person".into()));
    reduce(&mut s, Msg::SessionLoaded(Ok(person)));
    assert_eq!(user_words(&s.chat("p")), vec!["the person's words".to_string()]);
    assert!(s.chat("p").bot_name.is_none());

    reduce(&mut s, Msg::PickSession("p".into(), "bot".into()));
    reduce(&mut s, Msg::SessionLoaded(Ok(bot)));
    let b = s.chat("p");
    assert_eq!(user_words(&b), vec!["the bot's words".to_string()]);
    assert_eq!(b.bot_name.as_deref(), Some("Pollock"));
    assert_eq!(b.bot_goal.as_deref(), Some("watch the pier"));

    reduce(&mut s, Msg::PickSession("p".into(), "person".into()));
    let c = s.chat("p");
    assert_eq!(user_words(&c), vec!["the person's words".to_string()], "the person's session is unchanged");
    assert!(c.bot_name.is_none(), "and is not the bot's console");
}

fn two_sessions(s: &mut AppState) -> (Session, Session) {
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    s.sessions.insert("p".into(), vec![
        serde_json::from_value(json!({"id": "a", "project": "p", "role": "developer", "title": "A"})).unwrap(),
        serde_json::from_value(json!({"id": "b", "project": "p", "role": "developer", "title": "B"})).unwrap(),
    ]);
    (
        serde_json::from_value(json!({"id": "a", "project": "p", "role": "developer"})).unwrap(),
        serde_json::from_value(json!({"id": "b", "project": "p", "role": "developer"})).unwrap(),
    )
}

#[test]
fn an_inline_rename_is_found_on_whichever_session_of_the_project_it_is() {
    let mut s = AppState::default();
    let (a, b) = two_sessions(&mut s);
    reduce(&mut s, Msg::PickSession("p".into(), "a".into()));
    reduce(&mut s, Msg::SessionLoaded(Ok(a)));
    reduce(&mut s, Msg::PickSession("p".into(), "b".into()));
    reduce(&mut s, Msg::SessionLoaded(Ok(b)));
    reduce(&mut s, Msg::EditSession(Some("b".into()), Some("Pollock".into())));
    assert_eq!(s.editing_of("p").cloned(), Some(("b".to_string(), "Pollock".to_string())), "the second session's rename is found, not the first chat's empty editor");
    assert_eq!(s.editing_any().map(|(id, _)| id.as_str()), Some("b"));
    assert_eq!(s.sidebar_rows("p").iter().filter(|r| r.editing).map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["b"], "the sidebar marks that session's row");
    reduce(&mut s, Msg::EditSession(Some("a".into()), Some("Conch".into())));
    assert_eq!(s.editing_of("p").cloned(), Some(("a".to_string(), "Conch".to_string())));
    reduce(&mut s, Msg::EditSession(None, None));
    assert_eq!(s.editing_of("p").cloned(), None, "closing the editor clears it");
}

#[test]
fn an_upload_s_answer_goes_to_the_session_that_pasted_the_image() {
    let mut s = AppState::default();
    let (a, b) = two_sessions(&mut s);
    reduce(&mut s, Msg::PickSession("p".into(), "a".into()));
    reduce(&mut s, Msg::SessionLoaded(Ok(a)));
    let fx = reduce(&mut s, Msg::PasteImage("p".into(), "paste-1.png".into(), "image/png", vec![1, 2, 3]));
    let Effect::UploadAttachment(key, _, name, _, _) = &fx[0] else { panic!("the paste uploads: {fx:?}") };
    let (key, name) = (key.clone(), name.clone());
    assert_eq!(key, "a", "the upload names the session that pasted it");
    reduce(&mut s, Msg::PickSession("p".into(), "b".into()));
    reduce(&mut s, Msg::SessionLoaded(Ok(b)));
    reduce(&mut s, Msg::AttachmentUploaded(key, name, Ok(crate::attach::Uploaded { id: "att-1".into(), name: "paste-1.png".into(), media_type: "image/png".into(), bytes: 3, ..Default::default() })));
    assert!(s.chat("p").attachments.items.is_empty(), "the second session gets no chip of the first's image");
    reduce(&mut s, Msg::PickSession("p".into(), "a".into()));
    assert_eq!(s.chat("p").attachments.ready_ids(), vec!["att-1"], "the chip the paste made is ready on its own session");
    s.chat_mut("p").draft = "what is this?".into();
    assert_eq!(reduce(&mut s, Msg::SendDraft("p".into())), vec![Effect::StreamMessage("a".into(), "p".into(), "what is this?".into(), vec!["att-1".into()])], "the session that pasted can still send");
}

#[test]
fn a_no_vision_refusal_rests_the_turn_of_the_session_that_sent_it() {
    let mut s = AppState::default();
    let (a, b) = two_sessions(&mut s);
    reduce(&mut s, Msg::PickSession("p".into(), "a".into()));
    reduce(&mut s, Msg::SessionLoaded(Ok(a)));
    s.chat_mut("p").model = Some("deepseek-v4-flash".into());
    let fx = reduce(&mut s, Msg::PasteImage("p".into(), "paste-1.png".into(), "image/png", vec![1, 2, 3]));
    let Effect::UploadAttachment(key, _, name, _, _) = &fx[0] else { panic!("the paste uploads: {fx:?}") };
    reduce(&mut s, Msg::AttachmentUploaded(key.clone(), name.clone(), Ok(crate::attach::Uploaded { id: "att-1".into(), name: "paste-1.png".into(), media_type: "image/png".into(), bytes: 3, ..Default::default() })));
    s.chat_mut("p").draft = "what is this?".into();
    reduce(&mut s, Msg::SendDraft("p".into()));
    reduce(&mut s, Msg::TurnStarted("a".into()));
    assert!(s.chat("p").streaming, "the turn runs on the session that sent");
    reduce(&mut s, Msg::PickSession("p".into(), "b".into()));
    reduce(&mut s, Msg::SessionLoaded(Ok(b)));
    s.chat_mut("p").model = Some("gpt-5".into());
    reduce(&mut s, Msg::SendNeedsVision("a".into(), "model-cannot-see-images".into(), "the model does not see images".into()));
    let other = s.chat("p");
    assert!(other.attachments.needs_vision.is_none(), "the second session is not the one refused");
    assert!(!other.streaming, "and nothing of it was streaming");
    assert!(other.attachments.items.is_empty(), "and no image was restored into its composer");
    reduce(&mut s, Msg::PickSession("p".into(), "a".into()));
    let c = s.chat("p");
    assert!(!c.streaming, "the turn that was refused rests: no stream of ours would end it");
    assert!(c.turn_started_ms.is_none());
    assert_eq!(c.draft, "what is this?", "the words come back to the session that sent them");
    assert_eq!(c.attachments.ready_ids(), vec!["att-1"], "and its image as a chip");
    assert_eq!(c.attachments.needs_vision.as_ref().map(|n| n.model.as_str()), Some("deepseek-v4-flash"), "the model named is the one that session would send to");
    assert!(c.items.is_empty(), "the unsent bubble goes: {:?}", c.items);
}

#[test]
fn the_answers_to_an_upload_and_a_refused_send_name_their_session() {
    let m = MockServer::start(|req| match (req.method.as_str(), req.path.as_str()) {
        ("POST", "/v1/sessions/a/attachments") => (200, "application/json", json!({"id": "att-1", "name": "paste-1.png", "media_type": "image/png", "bytes": 3}).to_string()),
        ("POST", "/v1/sessions/a/messages") => (400, "application/json", json!({"error": "model-cannot-see-images", "message": "the model does not see images"}).to_string()),
        _ => (404, "application/json", r#"{"error":"nope","message":"nope"}"#.into()),
    });
    let client = Client::new(format!("http://{}/v1", m.addr()));
    let mut sink = |_: Msg| {};
    let answer = perform(&Effect::UploadAttachment("a".into(), "p".into(), "paste-1.png".into(), "image/png", vec![1, 2, 3]), &client, &std::env::temp_dir(), &UiConfig::default(), &mut sink);
    assert!(matches!(&answer, Msg::AttachmentUploaded(key, name, Ok(u)) if key == "a" && name == "paste-1.png" && u.id == "att-1"), "the upload's answer names its session: {answer:?}");
    let refused = perform(&Effect::StreamMessage("a".into(), "p".into(), "what is this?".into(), vec!["att-1".into()]), &client, &std::env::temp_dir(), &UiConfig::default(), &mut sink);
    assert!(matches!(&refused, Msg::SendNeedsVision(key, code, _) if key == "a" && code == "model-cannot-see-images"), "the refusal names its session: {refused:?}");
}

#[test]
fn a_quit_asks_only_while_something_runs_and_goes_on_the_persons_yes() {
    let mut s = AppState::default();
    s.tasks.insert("p".into(), vec![task("t-running", "running", None, "")]);
    reduce(&mut s, Msg::QuitRequested);
    assert_eq!(s.quit, Quit::Asking, "a running round is asked about");
    assert_eq!(s.sheet, Some(Sheet::ConfirmQuit), "the confirmation is the sheet on screen");
    assert!(crate::quit::line(&s).contains("t-running"), "{}", crate::quit::line(&s));
    reduce(&mut s, Msg::QuitRequested);
    assert_eq!(s.quit, Quit::Asking, "a second press while the question is open asks nothing twice");
    reduce(&mut s, Msg::CloseSheet);
    assert_eq!((s.quit, s.sheet.clone()), (Quit::Idle, None), "cancelling is no quit");
    reduce(&mut s, Msg::QuitRequested);
    reduce(&mut s, Msg::SheetSubmit);
    assert_eq!((s.quit, s.sheet.clone()), (Quit::Go, None), "yes stops the stack and goes");

    let mut idle = AppState::default();
    reduce(&mut idle, Msg::QuitRequested);
    assert_eq!((idle.quit, idle.sheet.clone()), (Quit::Go, None), "nothing runs: no question");

    let mut waiting = AppState::default();
    waiting.tasks.insert("p".into(), vec![task("t-waiting", "awaiting_ruling", None, "")]);
    reduce(&mut waiting, Msg::QuitRequested);
    assert_eq!(waiting.quit, Quit::Go, "a task waiting for the person runs no round, so it is not a surprise");
}

#[test]
fn escape_off_the_quit_question_is_no_quit() {
    let mut s = AppState::default();
    s.tasks.insert("p".into(), vec![task("t-running", "running", None, "")]);
    reduce(&mut s, Msg::QuitRequested);
    reduce(&mut s, Msg::Escape);
    assert_eq!((s.quit, s.sheet.clone()), (Quit::Idle, None));
    reduce(&mut s, Msg::QuitRequested);
    reduce(&mut s, Msg::CloseSheet);
    assert_eq!((s.quit, s.sheet.clone()), (Quit::Idle, None));
}

#[test]
fn an_answer_that_lands_on_the_quit_question_does_not_leave_quit_inert() {
    fn asking() -> AppState {
        let mut s = AppState::default();
        s.projects = vec![project("p")];
        s.selected = Some("p".into());
        s.tasks.insert("p".into(), vec![task("t-running", "running", None, "")]);
        reduce(&mut s, Msg::QuitRequested);
        assert_eq!((s.quit, s.sheet.clone()), (Quit::Asking, Some(Sheet::ConfirmQuit)));
        s
    }

    let t: Task = serde_json::from_value(json!({"id": "n1", "project": "p", "title": "T", "state": "pending"})).unwrap();
    let b: Bot = serde_json::from_value(json!({"id": "b1", "name": "Heron", "project": "p", "role": "developer", "model": "m", "kind": "bot"})).unwrap();

    let mut s = asking();
    reduce(&mut s, Msg::TaskCreated(Ok(t)));
    assert_eq!((s.quit, s.sheet.clone()), (Quit::Idle, None), "a created task's answer takes the quit question with the sheet");
    reduce(&mut s, Msg::QuitRequested);
    assert_eq!((s.quit, s.sheet.clone()), (Quit::Asking, Some(Sheet::ConfirmQuit)), "and Cmd-Q after it asks again instead of doing nothing");

    let mut s = asking();
    reduce(&mut s, Msg::ProjectAdded(Ok(project("q"))));
    assert_eq!(s.quit, Quit::Idle, "an added project's answer drops the quit question");
    reduce(&mut s, Msg::QuitRequested);
    assert_eq!(s.quit, Quit::Asking, "and a later Cmd-Q still asks");

    let mut s = asking();
    reduce(&mut s, Msg::ProjectRemoved("p".into(), Ok(json!({"id": "p", "removed": true}))));
    assert_eq!(s.quit, Quit::Idle, "a removed project's answer drops the quit question");
    reduce(&mut s, Msg::QuitRequested);
    assert_eq!(s.quit, Quit::Asking, "and a later Cmd-Q still asks");

    let mut s = asking();
    reduce(&mut s, Msg::BotCreated(Ok(b)));
    assert_eq!(s.quit, Quit::Idle, "a created bot's answer drops the quit question");
    reduce(&mut s, Msg::QuitRequested);
    assert_eq!(s.quit, Quit::Asking, "and a later Cmd-Q still asks");

    let mut s = asking();
    reduce(&mut s, Msg::OpenSheet(Sheet::Settings { section: SettingsSection::Models }));
    assert_eq!((s.quit, s.sheet.as_ref().map(Sheet::key)), (Quit::Idle, Some("settings")), "another sheet replacing the confirmation drops the quit question");
    reduce(&mut s, Msg::QuitRequested);
    assert_eq!((s.quit, s.sheet.as_ref().map(Sheet::key)), (Quit::Asking, Some("quit")), "and a later Cmd-Q asks again");
}

#[test]
fn the_ordinary_send_of_a_running_turn_reports_steered_and_opens_no_stream() {
    let m = MockServer::start(|req| match (req.method.as_str(), req.path.as_str()) {
        ("POST", "/v1/sessions/a/messages") => (202, "application/json", json!({"id": "a", "status": "steered", "text": "go left"}).to_string()),
        _ => (404, "application/json", r#"{"error":"nope","message":"nope"}"#.into()),
    });
    let client = Client::new(format!("http://{}/v1", m.addr()));
    let mut sunk: Vec<Msg> = Vec::new();
    let answer = perform(&Effect::StreamMessage("a".into(), "p".into(), "go left".into(), vec![]), &client, &std::env::temp_dir(), &UiConfig::default(), &mut |msg| sunk.push(msg));
    assert!(matches!(&answer, Msg::SendSteered(key, text, attachments) if key == "a" && text == "go left" && attachments.is_empty()), "the ordinary path reports the steer, not a failure: {answer:?}");
    assert!(matches!(sunk.as_slice(), [Msg::TurnStarted(key)] if key == "a"), "the optimistic turn block is the only thing the send emitted: {sunk:?}");
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("a".into());
    s.chat_mut("p").items.push(ChatItem::User { id: None, at: "t".into(), text: "go left".into(), attachments: Vec::new(), steered: false, delivery: None, sent_after: 0 });
    for msg in sunk {
        reduce(&mut s, msg);
    }
    reduce(&mut s, answer);
    let c = s.chat("p");
    assert!(matches!(c.items.as_slice(), [ChatItem::User { text, steered: true, .. }] if text == "go left"), "one row, marked steered: {:?}", c.items);
    assert!(c.turn_error.is_none() && c.streaming);
}

#[test]
fn the_live_page_belongs_to_the_opened_session() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    s.open_chat("p", "a");
    reduce(&mut s, Msg::Noop);
    assert_eq!(s.live.for_, Some(("p".to_string(), Some("a".to_string()))), "the live pages name the opened session");
    let viewport = crate::livehtml::Rect::new(0., 600.);
    reduce(&mut s, Msg::LiveLayout { project: "p".into(), session: Some("b".into()), viewport, blocks: vec![] });
    assert_eq!(s.live.for_, Some(("p".to_string(), Some("a".to_string()))), "a report for another session is late, not the page on screen");
    reduce(&mut s, Msg::LiveLayout { project: "p".into(), session: Some("a".into()), viewport, blocks: vec![] });
    assert_eq!(s.live.for_, Some(("p".to_string(), Some("a".to_string()))));
    reduce(&mut s, Msg::PickSession("p".into(), "b".into()));
    assert_eq!(s.live.for_, Some(("p".to_string(), Some("b".to_string()))), "another session's live page replaces it");
}

#[test]
fn a_projects_bot_looks_are_read_from_its_bots_its_bot_sessions_and_its_tasks_owners() {
    let mut s = AppState::default();
    assert!(s.bot_names("p").is_empty() && s.bot_looks("p").is_empty(), "a project that holds no bot");
    s.bots.insert("p".into(), vec![Bot { id: "s1".into(), name: "nightwatch".into(), ..Default::default() }]);
    let mut otter = Session::default();
    otter.id = "s2".into();
    otter.kind = Some("bot".into());
    otter.bot_name = Some("Otter".into());
    let person = Session { id: "s3".into(), title: Some("Orca".into()), ..Default::default() };
    s.sessions.insert("p".into(), vec![otter, person]);
    let owned = |id: &str, owner: Option<&str>| Task { id: id.into(), owner: owner.map(str::to_owned), ..Default::default() };
    s.tasks.insert("p".into(), vec![owned("t1", Some("Cod")), owned("t2", None), owned("t3", Some(" nightwatch "))]);
    s.tasks.insert("q".into(), vec![owned("t4", Some("drifter"))]);
    let names: Vec<String> = s.bot_names("p").into_iter().collect();
    assert_eq!(names, vec!["Cod", "Otter", "nightwatch"], "the bots list, the bot sessions and the tasks' owners, each name once");
    assert_eq!(s.bot_names("q").into_iter().collect::<Vec<_>>(), vec!["drifter"], "another project's bots are that project's");
    let looks = s.bot_looks("p");
    assert_eq!(looks, crate::botlook::assign(["nightwatch", "Otter", "Cod"]), "the rule runs over the whole project");
    let colours: std::collections::BTreeSet<usize> = looks.values().map(|l| l.colour).collect();
    assert_eq!(colours.len(), 3, "three bots, three colours");
    assert_eq!(s.bot_looks("p"), s.bot_looks("p"), "and the same on every read");

    let mut fresh = AppState::default();
    fresh.chat_mut("p").bot_name = Some("Otter".into());
    assert_eq!(fresh.bot_names("p").into_iter().collect::<Vec<_>>(), vec!["Otter"], "a bot's pane that is open before its session list arrives still knows its bot");
}

#[test]
fn the_sidebar_wears_the_same_map_of_looks_as_the_rail_and_the_task_page() {
    let mut s = AppState::default();
    let bot = |id: &str, name: &str| Session { id: id.into(), title: Some(name.into()), kind: Some("bot".into()), bot_name: Some(name.into()), ..Default::default() };
    s.sessions.insert("p".into(), vec![bot("s1", "Eel"), bot("s2", "Herring")]);
    s.bots.insert("p".into(), vec![Bot { id: "s1".into(), name: "Eel".into(), ..Default::default() }, Bot { id: "s2".into(), name: "Herring".into(), ..Default::default() }]);
    let worn = |s: &AppState| {
        let looks = s.bot_looks("p");
        s.sidebar_rows("p").into_iter().map(|r| (r.title.clone(), r.look, looks[&r.title])).collect::<Vec<_>>()
    };
    let (eel, herring) = (crate::botlook::of_name("Eel"), crate::botlook::of_name("Herring"));
    assert_eq!(worn(&s), vec![("Eel".into(), Some(eel), eel), ("Herring".into(), Some(herring), herring)], "each card wears the look the map gives its bot");

    s.chat_mut("p").bot_name = Some("Anemone".into());
    let moved = crate::botlook::assign(["Anemone", "Eel", "Herring"])["Eel"];
    assert_ne!(moved, eel, "Anemone hashes to Eel's pair and sorts first: Eel takes another");
    assert_eq!(worn(&s), vec![("Eel".into(), Some(moved), moved), ("Herring".into(), Some(herring), herring)], "…and Eel's card wears its new look too: the sidebar reads the one map the rail and the task page read");
}

#[test]
fn a_failed_bots_poll_keeps_known_bots_and_only_a_first_failure_leaves_them_unknown() {
    let mut s = AppState::default();
    reduce(&mut s, Msg::BotsLoaded("fresh".into(), Err(crate::api::ApiError::Unreachable("offline".into()))));
    assert!(!s.bots_supported("fresh"), "a project that never loaded bots stays unknown");
    assert!(s.bots_of("fresh").is_empty() && !s.bots.contains_key("fresh"));

    let known = vec![
        Bot { id: "s1".into(), name: "nightwatch".into(), ..Default::default() },
        Bot { id: "s2".into(), name: "watcher".into(), ..Default::default() },
    ];
    reduce(&mut s, Msg::BotsLoaded("p".into(), Ok(known.clone())));
    assert!(s.bots_supported("p"));
    for i in 0..5 {
        reduce(&mut s, Msg::BotsLoaded("p".into(), Err(crate::api::ApiError::Unreachable(format!("poll {i} timed out")))));
        assert!(s.bots_supported("p"), "transient failure {i} keeps the New bot affordance known");
        assert_eq!(s.bots_of("p"), known.as_slice(), "transient failure {i} keeps the cached bots");
        assert_eq!(s.bot_names("p"), known.iter().map(|b| b.name.clone()).collect(), "the known bot names survive");
    }
    reduce(&mut s, Msg::BotsLoaded("p".into(), Ok(Vec::new())));
    assert_eq!(s.bots_of("p"), &[] as &[Bot], "a real empty answer still replaces the cached bots");
    assert!(s.bots_supported("p"));

    let server_err = crate::api::ApiError::Refused { status: 500, code: "store".into(), message: "all 32 read connections are checked out".into() };
    reduce(&mut s, Msg::BotsLoaded("p".into(), Ok(known.clone())));
    reduce(&mut s, Msg::BotsLoaded("p".into(), Err(server_err)));
    assert_eq!(s.bots_of("p"), known.as_slice(), "a 500 read-pool failure also keeps the known bots");

    let no_route = crate::api::ApiError::Refused { status: 404, code: "http-404".into(), message: "not found".into() };
    reduce(&mut s, Msg::BotsLoaded("p".into(), Err(no_route)));
    assert!(!s.bots_supported("p"), "a control plane without the bots route still hides New bot");
    assert!(s.bots_of("p").is_empty() && !s.bots.contains_key("p"));
}
