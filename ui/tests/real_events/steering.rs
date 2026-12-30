#[gpui::test]
fn the_steering_tray_shows_the_session_s_queue_and_lets_the_waiting_rows_be_changed(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "steering-tray", W, H);
    h.fake.set_steering("s-orca", true);
    open_session(&mut h, "s-orca");
    let queue = |h: &mut Harness| h.read(|s| s.state.chat("harbor").queue.iter().map(|q| (q.id, q.text.clone())).collect::<Vec<_>>());
    let typed = |h: &mut Harness, text: &str| {
        h.click("chat-box");
        h.type_text(text);
        h.keys("enter");
    };
    let transcript = |h: &mut Harness, text: &str| h.read(|s| s.state.chat("harbor").items.iter().any(|i| matches!(i, sandbar_ui::state::ChatItem::User { text: t, .. } if t == text)));
    h.dispatch(Msg::TurnStarted("harbor".into()));
    assert!(h.has_text(strings::t("chat.placeholder_steer")), "while a turn runs the placeholder says steering:\n{}", h.text_snapshot());
    assert!(h.has_text(strings::t("chat.hint.queue")), "…and the key hint says the message is queued:\n{}", h.text_snapshot());
    assert!(!h.has_text("sent one at a time"), "nothing waits: no tray:\n{}", h.text_snapshot());

    typed(&mut h, "first");
    assert_eq!(h.fake.sent_texts(), vec!["first".to_owned()], "the head went to the running turn");
    assert_eq!(h.fake.held("s-orca"), vec![], "and the turn took it: the session's queue holds nothing");
    assert_eq!(queue(&mut h), vec![], "so the tray holds nothing either: it shows the session's queue, never a row the server no longer holds, on its way or not");
    assert!(!h.has_text("sent one at a time") && !h.has_text(strings::t("chat.queue.posted")), "nothing waits and nothing is on its way:\n{}", h.text_snapshot());
    assert!(transcript(&mut h, "first"), "the message is in the transcript from the moment the turn took it:\n{}", h.text_snapshot());
    assert!(h.read(|s| s.state.chat("harbor").items.iter().any(|i| matches!(i, sandbar_ui::state::ChatItem::User { text, steered, .. } if text == "first" && *steered))), "the first is the person's message, marked steered");
    assert!(h.has_text(strings::t("chat.steered")), "the view says it was steered:\n{}", h.text_snapshot());
    h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Steered("first".into())));
    assert_eq!(h.read(|s| s.state.chat("harbor").items.iter().filter(|i| matches!(i, sandbar_ui::state::ChatItem::User { text, .. } if text == "first")).count()), 1, "the stream's `steered` for it, when the loop delivers it, adds no second row");

    h.dispatch(Msg::StopTurn("harbor".into()));
    typed(&mut h, "second");
    assert_eq!(h.fake.sent_texts(), vec!["first".to_owned()], "a turn that is stopping takes nothing: the session holds the row");
    assert_eq!(queue(&mut h), vec![(2, "second".to_owned())]);
    assert!(h.has_text("1 queued · sent one at a time, top first"), "the tray says what waits:\n{}", h.text_snapshot());
    assert!(!transcript(&mut h, "second"), "a queued message is never in the transcript");
    for text in ["third", "fourth", "fifth"] {
        typed(&mut h, text);
    }
    let words = |rows: Vec<(u64, String)>| rows.into_iter().map(|q| q.1).collect::<Vec<_>>();
    assert_eq!(words(queue(&mut h)), vec!["second", "third", "fourth", "fifth"]);
    assert_eq!(words(h.fake.held("s-orca")), vec!["second", "third", "fourth", "fifth"], "the tray is the session's queue, row for row");
    h.click("queue-edit-3");
    assert!(h.read(|s| s.state.chat("harbor").queue_edit) == Some(3), "the third is open for editing");
    h.type_text(" edited");
    h.keys("enter");
    assert_eq!(queue(&mut h)[1], (3, "third edited".to_owned()), "Enter saved the edited text in place");
    assert_eq!(words(h.fake.held("s-orca")), vec!["second", "third edited", "fourth", "fifth"], "and the session's copy says the same");
    h.click("queue-edit-3");
    h.type_text(" and undone");
    h.keys("escape");
    assert_eq!(queue(&mut h)[1], (3, "third edited".to_owned()), "Esc cancelled the edit");
    assert_eq!(h.read(|s| s.state.chat("harbor").queue_edit), None, "the editor closed");
    assert_eq!(h.read(|s| s.state.chat("harbor").turn.phase), sandbar_ui::turn::Phase::Stopping, "Esc cancelled the edit and touched nothing else: the turn is as it was");
    h.click("queue-del-4");
    assert_eq!(words(queue(&mut h)), vec!["second", "third edited", "fifth"], "the ✕ removed the fourth");
    assert_eq!(words(h.fake.held("s-orca")), vec!["second", "third edited", "fifth"], "there too");
    h.click("queue-row-5");
    h.keys("alt-up");
    assert_eq!(words(queue(&mut h)), vec!["second", "fifth", "third edited"], "Alt+↑ moved the fifth up");
    assert_eq!(words(h.fake.held("s-orca")), vec!["second", "fifth", "third edited"], "and the session's order is the window's");
    h.click("queue-del-5");
    h.click("queue-del-3");
    assert_eq!(words(queue(&mut h)), vec!["second"], "the ✕ took the other two back");

    h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Done(json!({"status": "stopped", "turns": 1}))));
    assert!(h.has_text(&strings::tf("chat.queue.left", &[("n", "1")])), "the end of the turn asks what to do with the row left:\n{}", h.text_snapshot());
    assert!(!transcript(&mut h, "second"), "a message no turn took never stood in the transcript:\n{}", h.text_snapshot());
    h.fake.set_steering("s-orca", false);
    let sent = h.fake.sent_texts().len();
    h.click("queue-send-rest");
    assert_eq!(h.fake.sent_texts().len(), sent + 1, "the head went out as a new turn");
    assert!(transcript(&mut h, "second"), "…and stands in the transcript as the person's message");
    let steered = h.read(|s| s.state.chat("harbor").items.iter().any(|i| matches!(i, sandbar_ui::state::ChatItem::User { text, steered, .. } if text == "second" && *steered)));
    assert!(!steered, "not marked steered: it opened a turn of its own");
    assert!(!h.has_text("sent one at a time") && !h.has_text(&strings::tf("chat.queue.left", &[("n", "1")])), "nothing waits and nothing is asked: the tray is gone:\n{}", h.text_snapshot());
}

#[gpui::test]
fn a_message_the_running_turn_takes_leaves_the_tray_at_once_in_the_window_that_reads_the_turn_and_stays_out_through_a_reload(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "queue-own-turn", W, H);
    h.fake.set_steering("s-orca", true);
    open_session(&mut h, "s-orca");
    h.dispatch(Msg::TurnStarted("harbor".into()));
    assert!(h.read(|s| s.state.chat("harbor").turn.attached), "this window opened the turn and reads its stream: the loop's `steered` frame is still to come");
    h.click("chat-box");
    h.type_text("go left");
    enter_at_once(&mut h);
    assert!(h.has_text(&strings::tf("chat.queue.head", &[("n", "1")])), "the message waits in the tray before the server is asked:\n{}", h.text_snapshot());

    h.pump();
    assert_eq!(h.fake.sent_texts(), vec!["go left".to_owned()], "the running turn took it");
    assert_eq!(h.fake.held("s-orca"), vec![], "the session's queue is empty: it holds nothing older");
    assert!(h.read(|s| s.state.chat("harbor").queue.is_empty() && s.state.chat("harbor").queue_outbox.is_empty() && s.state.chat("harbor").queue_in_flight.is_none()), "so the tray holds nothing either: the row does not wait for a frame, once the server has taken it");
    assert!(!h.has_text("sent one at a time") && !h.has_text(strings::t("chat.queue.posted")), "nothing is counted as waiting and nothing is on its way:\n{}", h.text_snapshot());
    let rows = person_rows(&mut h, "go left");
    assert!(matches!(rows.as_slice(), [sandbar_ui::state::ChatItem::User { id: None, steered: true, delivery: None, .. }]), "it stands in the transcript as the person's steered message, once: {rows:?}");
    assert!(h.has_text(strings::t("chat.steered")), "the view says it was steered:\n{}", h.text_snapshot());

    h.click("chat-box");
    h.type_text("and this one behind it");
    h.keys("enter");
    assert_eq!(h.fake.sent_texts(), vec!["go left".to_owned(), "and this one behind it".to_owned()], "a message queued behind it goes out too, top first: no row on its way holds the rest for ever");
    h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Steered("go left".into())));
    assert_eq!(h.read(|s| s.state.chat("harbor").items.iter().filter(|i| matches!(i, sandbar_ui::state::ChatItem::User { text, .. } if text == "go left")).count()), 1, "the stream's `steered` for the first, arriving now, adds no second row: {:?}", h.read(|s| s.state.chat("harbor").items.clone()));
    assert!(h.read(|s| s.state.chat("harbor").queue.is_empty() && s.state.chat("harbor").queue_in_flight.is_none()), "and takes nothing else: the tray is the session's empty queue");

    h.fake.set_session_busy("s-orca", true);
    h.fake.set_messages("s-orca", vec![
        json!({"id": 1, "at": "t1", "role": "user", "text": "the earlier question"}),
        json!({"id": 2, "at": "t2", "role": "assistant", "text": "the earlier answer", "status": "done"}),
        json!({"id": 3, "at": "t3", "role": "user", "text": "wake round"}),
        json!({"id": 4, "at": "t4", "role": "user", "text": "go left", "status": "steered"}),
        json!({"id": 5, "at": "t5", "role": "assistant", "text": "going", "status": "done"}),
    ]);
    h.perform_effect(Effect::LoadSession("s-orca".into()));
    let c = h.read(|s| s.state.chat("harbor").clone());
    assert!(c.queue.is_empty() && c.queue_in_flight.is_none(), "a read of the session leaves the tray as it is: nothing comes back on its way: {:?}", c.queue);
    assert!(c.items.iter().any(|i| matches!(i, sandbar_ui::state::ChatItem::User { id: Some(4), steered: true, .. })), "the server's copy stands where the transcript has it, in place of the window's: {:?}", c.items);
    assert_eq!(c.items.iter().filter(|i| matches!(i, sandbar_ui::state::ChatItem::User { text, .. } if text == "go left")).count(), 1, "once");
    assert!(!h.has_text(strings::t("chat.queue.posted")) && !h.has_text("sent one at a time"), "nothing waits:\n{}", h.text_snapshot());
}

#[gpui::test]
fn a_message_the_running_turn_takes_leaves_the_tray_at_once_in_a_window_that_only_watches_the_turn(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "queue-watched-turn", W, H);
    h.fake.set_steering("s-orca", true);
    h.fake.set_session_busy("s-orca", true);
    open_session(&mut h, "s-orca");
    assert!(h.read(|s| s.state.chat("harbor").turn.is_running() && !s.state.chat("harbor").turn.attached), "the window found the turn running, and owns no stream of it: nothing will ever say `steered`");
    h.click("chat-box");
    h.type_text("why was the old one faster?");
    enter_at_once(&mut h);
    assert!(h.has_text(&strings::tf("chat.queue.head", &[("n", "1")])), "the message waits in the tray before the server is asked:\n{}", h.text_snapshot());

    h.pump();
    assert_eq!(h.fake.sent_texts(), vec!["why was the old one faster?".to_owned()], "the running turn took it");
    assert_eq!(h.fake.held("s-orca"), vec![], "the session's queue is empty: it holds nothing older");
    assert!(!h.has_text("sent one at a time"), "so the tray holds nothing either: the row does not stay on its way once the server has taken it:\n{}", h.text_snapshot());
    assert!(h.read(|s| s.state.chat("harbor").queue.is_empty() && s.state.chat("harbor").queue_outbox.is_empty() && s.state.chat("harbor").queue_in_flight.is_none()), "nothing is counted as waiting");
    let rows = person_rows(&mut h, "why was the old one faster?");
    assert!(matches!(rows.as_slice(), [sandbar_ui::state::ChatItem::User { id: None, steered: true, delivery: None, .. }]), "it stands in the transcript as the person's steered message, once: {rows:?}");
    assert!(h.has_text(strings::t("chat.steered")), "the view says it was steered:\n{}", h.text_snapshot());

    h.click("chat-box");
    h.type_text("and this one behind it");
    h.keys("enter");
    assert_eq!(h.fake.sent_texts(), vec!["why was the old one faster?".to_owned(), "and this one behind it".to_owned()], "a message queued behind it goes out too, top first: no row on its way holds the rest for ever");
    assert_eq!(h.fake.held("s-orca"), vec![], "the session's queue is what the tray shows: empty");
    assert!(!h.has_text("sent one at a time") && !h.has_text(strings::t("chat.queue.posted")), "nothing waits:\n{}", h.text_snapshot());
    h.perform_effect(Effect::LoadSession("s-orca".into()));
    assert!(h.read(|s| s.state.chat("harbor").queue.is_empty() && s.state.chat("harbor").queue_in_flight.is_none()), "and a read whose transcript does not hold them yet leaves the tray as it is: nothing comes back on its way");
    assert!(!h.has_text("sent one at a time") && !h.has_text(strings::t("chat.queue.posted")), "nothing waits:\n{}", h.text_snapshot());
}

#[gpui::test]
fn a_message_sent_when_the_window_does_not_know_a_turn_runs_is_steered_not_failed(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "ordinary-steer", W, H);
    open_session(&mut h, "s-kelp");
    h.fake.set_steering("s-kelp", true);
    h.click("chat-box");
    h.type_text("go left");
    h.keys("enter");
    let items = h.read(|s| s.state.chat("harbor").items.clone());
    assert_eq!(items.len(), 1, "one row: the message joined the running turn, no optimistic turn is left: {items:?}");
    assert!(matches!(&items[0], sandbar_ui::state::ChatItem::User { text, steered: true, .. } if text == "go left"), "the person's message stands marked steered: {items:?}");
    assert!(h.read(|s| s.state.chat("harbor").turn_error.is_none()), "a steer is not a failure");
    assert_eq!(h.fake.sent_texts(), vec!["go left".to_owned()]);
    assert!(h.has_text(strings::t("chat.steered")), "the view says it was steered:\n{}", h.text_snapshot());
    assert!(h.bounds_or_none("turn-error-0").is_none() && h.bounds_or_none("turn-error-status").is_none(), "no red row:\n{}", h.text_snapshot());
    assert!(!h.has_text("http-202"), "no invented failure code:\n{}", h.text_snapshot());
}

#[gpui::test]
fn a_refused_steer_says_why_and_keeps_its_row_in_the_tray(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "steering-refused", W, H);
    h.fake.refuse_steering("s-orca", "session-ended", "session s-orca has ended");
    open_session(&mut h, "s-orca");
    h.dispatch(Msg::TurnStarted("harbor".into()));
    h.click("chat-box");
    h.type_text("a message the server refuses");
    h.keys("enter");
    assert_eq!(h.read(|s| s.state.chat("harbor").queue.len()), 1, "the refused message stays in the tray");
    assert!(h.has_text("session s-orca has ended"), "its reason is said:\n{}", h.text_snapshot());
    assert!(h.has_text("sent one at a time"), "the tray stays:\n{}", h.text_snapshot());
}

#[gpui::test]
fn a_window_reloaded_mid_turn_finds_the_message_the_turn_did_not_take_and_it_goes_out_in_its_turn(cx: &mut TestAppContext) {
    let fake = {
        let mut h = Harness::open(cx, "queue-reload-first", W, H);
        h.fake.set_steering("s-orca", true);
        open_session(&mut h, "s-orca");
        h.dispatch(Msg::TurnStarted("harbor".into()));
        let typed = |h: &mut Harness, text: &str| {
            h.click("chat-box");
            h.type_text(text);
            h.keys("enter");
        };
        typed(&mut h, "the first");
        assert_eq!(h.fake.sent_texts(), vec!["the first".to_owned()], "the first went to the running turn, which took it");
        h.dispatch(Msg::StopTurn("harbor".into()));
        typed(&mut h, "the second");
        assert_eq!(h.fake.sent_texts(), vec!["the first".to_owned()], "a turn that is stopping takes nothing: the second is held, waiting");
        assert!(h.has_text("1 queued · sent one at a time, top first"), "the tray says what waits:\n{}", h.text_snapshot());
        assert_eq!(h.fake.held("s-orca"), vec![(2, "the second".to_owned())], "the session holds the second: it was never this window's alone");
        h.fake.clone()
    };
    fake.set_session_busy("s-orca", true);
    fake.set_messages(
        "s-orca",
        vec![
            json!({"id": 1, "at": "t1", "role": "user", "text": "Summarise the divider change: a paragraph, the code, and a table of every file."}),
            json!({"id": 2, "at": "t2", "role": "assistant", "text": "the summary", "status": "done"}),
            json!({"id": 3, "at": "t3", "role": "user", "text": "the first", "status": "steered"}),
            json!({"id": 4, "at": "t4", "role": "assistant", "text": "working on it", "status": "done"}),
        ],
    );
    let mut h = Harness::reopen(cx, "queue-reload-second", W, H, fake, |a| {
        a.project = Some("harbor".into());
        a.session = Some("s-orca".into());
    });
    assert_eq!(h.fake.sent_texts(), vec!["the first".to_owned(), "the second".to_owned()], "the turn still runs on the server: the reloaded window finds the message the session held, not one of its own, and posts it into the turn");
    assert_eq!(h.fake.held("s-orca"), vec![], "and the session's queue is empty: the turn has it now");
    assert!(h.read(|s| s.state.chat("harbor").queue.is_empty() && s.state.chat("harbor").queue_outbox.is_empty() && s.state.chat("harbor").queue_in_flight.is_none()), "so the tray is too: a window with no stream of the turn takes the server's answer for the row, and nothing stays on its way: {:?}", h.read(|s| s.state.chat("harbor").queue.clone()));
    assert!(h.read(|s| s.state.chat("harbor").items.iter().any(|i| matches!(i, sandbar_ui::state::ChatItem::User { text, steered: true, .. } if text == "the second"))), "and the transcript holds it as the person's steered message: {:?}", h.read(|s| s.state.chat("harbor").items.clone()));
    assert!(h.has_text("the second"), "the reloaded window shows it, as the person's steered message:\n{}", h.text_snapshot());
    assert!(!h.has_text("sent one at a time") && !h.has_text("the turn ended"), "nothing waits and nothing is asked while the turn runs:\n{}", h.text_snapshot());
    let first_time = h.read(|s| s.state.chat("harbor").items.iter().filter(|i| matches!(i, sandbar_ui::state::ChatItem::User { text, .. } if text == "the second")).count());
    assert_eq!(first_time, 1, "the transcript gains the message exactly once");

    h.fake.set_session_busy("s-orca", false);
    h.fake.set_messages(
        "s-orca",
        vec![
            json!({"id": 1, "at": "t1", "role": "user", "text": "Summarise the divider change: a paragraph, the code, and a table of every file."}),
            json!({"id": 2, "at": "t2", "role": "assistant", "text": "the summary", "status": "done"}),
            json!({"id": 3, "at": "t3", "role": "user", "text": "the first", "status": "steered"}),
            json!({"id": 4, "at": "t4", "role": "assistant", "text": "working on it", "status": "done"}),
            json!({"id": 5, "at": "t5", "role": "user", "text": "the second", "status": "steered"}),
            json!({"id": 6, "at": "t6", "role": "assistant", "text": "both done", "status": "done"}),
        ],
    );
    h.perform_effect(Effect::LoadSession("s-orca".into()));
    let again = h.read(|s| s.state.chat("harbor").items.iter().filter(|i| matches!(i, sandbar_ui::state::ChatItem::User { text, .. } if text == "the second")).count());
    assert_eq!(again, 1, "and the transcript read back from the session holds it once: {:?}", h.read(|s| s.state.chat("harbor").items.clone()));
    assert!(!h.has_text("the turn ended") && !h.has_text("sent one at a time"), "nothing waits and nothing is asked:\n{}", h.text_snapshot());
}

#[gpui::test]
fn a_window_reloaded_after_the_turn_ended_is_asked_what_to_do_with_the_waiting_message(cx: &mut TestAppContext) {
    let fake = {
        let mut h = Harness::open(cx, "queue-prompt-first", W, H);
        h.fake.set_steering("s-orca", true);
        open_session(&mut h, "s-orca");
        h.dispatch(Msg::TurnStarted("harbor".into()));
        h.click("chat-box");
        h.type_text("the first");
        h.keys("enter");
        assert_eq!(h.fake.sent_texts(), vec!["the first".to_owned()], "the first went to the running turn, which took it");
        h.dispatch(Msg::StopTurn("harbor".into()));
        h.click("chat-box");
        h.type_text("the second");
        h.keys("enter");
        assert_eq!(h.fake.sent_texts(), vec!["the first".to_owned()], "a turn that is stopping takes nothing: the second is held, waiting");
        assert_eq!(h.fake.held("s-orca"), vec![(2, "the second".to_owned())]);
        h.fake.set_session_busy("s-orca", false);
        h.fake.set_messages(
            "s-orca",
            vec![
                json!({"id": 1, "at": "t1", "role": "user", "text": "Summarise the divider change: a paragraph, the code, and a table of every file."}),
                json!({"id": 2, "at": "t2", "role": "assistant", "text": "the summary", "status": "done"}),
                json!({"id": 3, "at": "t3", "role": "user", "text": "the first", "status": "steered"}),
                json!({"id": 4, "at": "t4", "role": "assistant", "text": "done with the first", "status": "done"}),
            ],
        );
        h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Done(json!({"status": "stopped", "turns": 1}))));
        assert!(h.has_text(&strings::tf("chat.queue.left", &[("n", "1")])), "the end of the turn asks what to do with the row left:\n{}", h.text_snapshot());
        h.fake.clone()
    };
    assert_eq!(fake.held("s-orca"), vec![(2, "the second".to_owned())], "the session still holds the second: the window that typed it is gone");
    fake.set_steering("s-orca", false);
    let mut h = Harness::reopen(cx, "queue-prompt-second", W, H, fake, |a| {
        a.project = Some("harbor".into());
        a.session = Some("s-orca".into());
    });
    assert!(h.has_text(&strings::tf("chat.queue.left", &[("n", "1")])), "a window opened after the turn ended raises the same prompt, from the session's state:\n{}", h.text_snapshot());
    assert!(h.has_text("the second"), "…over the waiting message:\n{}", h.text_snapshot());
    assert_eq!(h.fake.sent_texts(), vec!["the first".to_owned()], "and nothing went out by itself");

    h.click("queue-send-rest");
    assert_eq!(h.fake.sent_texts(), vec!["the first".to_owned(), "the second".to_owned()], "the person's choice sends it as a new turn");
    assert_eq!(h.fake.held("s-orca"), vec![], "the session holds nothing once the turn has it");
    assert!(h.read(|s| s.state.chat("harbor").items.iter().any(|i| matches!(i, sandbar_ui::state::ChatItem::User { text, steered: false, .. } if text == "the second"))), "it stands in the transcript as the person's message: {:?}", h.read(|s| s.state.chat("harbor").items.clone()));
    assert!(!h.has_text("the turn ended") && !h.has_text("sent one at a time"), "nothing waits: the prompt is gone:\n{}", h.text_snapshot());
}
