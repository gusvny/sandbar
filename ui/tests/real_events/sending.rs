use gpui::Keystroke;
use sandbar_ui::state::ChatItem;

fn enter_at_once(h: &mut Harness) {
    h.with_window(|window, cx| window.dispatch_keystroke(Keystroke::parse("enter").unwrap(), cx));
    h.draw();
}

fn person_rows(h: &mut Harness, text: &str) -> Vec<ChatItem> {
    h.read(|s| s.state.chat("harbor").items.iter().filter(|i| matches!(i, ChatItem::User { text: t, .. } if t == text)).cloned().collect())
}

fn shown_in_the_pane(h: &mut Harness, text: &str) -> usize {
    let pane = h.bounds("chat-list");
    h.text_bounds_all(text).into_iter().filter(|b| b.is_contained_within(&pane)).count()
}

#[gpui::test]
fn a_message_sent_while_the_bot_thinks_is_in_the_transcript_at_once_as_sending_and_stays(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "sending-while-thinking", W, H);
    open_session(&mut h, "s-kelp");
    h.fake.set_steering("s-kelp", true);
    assert!(!h.read(|s| s.state.chat("harbor").streaming), "the window has not read the bot's turn: to it nothing runs");
    h.click("chat-box");
    h.type_text("are you still there?");
    enter_at_once(&mut h);
    assert_eq!(h.fake.sent_texts(), Vec::<String>::new(), "the frame is drawn before the server is asked");
    assert_eq!(shown_in_the_pane(&mut h, "are you still there?"), 1, "the message is in the pane the moment Enter is pressed:\n{}", h.text_snapshot());
    assert_eq!(shown_in_the_pane(&mut h, strings::t("chat.sending")), 1, "…saying it is on its way:\n{}", h.text_snapshot());
    assert!(!h.has_text(strings::t("chat.queue.note")), "nothing of it waits in a tray:\n{}", h.text_snapshot());
    assert_eq!(shown_in_the_pane(&mut h, strings::t("chat.steered")), 0);

    h.pump();
    assert_eq!(h.fake.sent_texts(), vec!["are you still there?".to_owned()], "the bot's turn took it, once");
    assert!(matches!(person_rows(&mut h, "are you still there?").as_slice(), [ChatItem::User { id: None, steered: true, delivery: None, .. }]), "it stays, the turn's now");
    assert_eq!(shown_in_the_pane(&mut h, strings::t("chat.sending")), 0, "the server has it: the sending word is gone:\n{}", h.text_snapshot());
    assert_eq!(shown_in_the_pane(&mut h, strings::t("chat.steered")), 1);

    h.fake.set_messages(
        "s-kelp",
        vec![
            json!({"id": 7, "at": "2026-12-14T01:02:03Z", "role": "user", "text": "are you still there?", "status": "steered"}),
            json!({"id": 8, "at": "2026-12-14T01:02:20Z", "role": "assistant", "text": "still here", "status": "done"}),
        ],
    );
    h.perform_effect(Effect::LoadSession("s-kelp".into()));
    assert!(
        matches!(person_rows(&mut h, "are you still there?").as_slice(), [ChatItem::User { id: Some(7), at, steered: true, delivery: None, .. }] if at == "2026-12-14T01:02:03Z"),
        "the server's copy replaces the window's, with the server's record: {:?}",
        person_rows(&mut h, "are you still there?")
    );
    assert_eq!(shown_in_the_pane(&mut h, "are you still there?"), 1, "shown once when the server's copy arrives:\n{}", h.text_snapshot());
    assert_eq!(shown_in_the_pane(&mut h, "still here"), 1);
}

#[gpui::test]
fn a_message_sent_with_no_turn_running_is_sending_at_once_then_sent_and_shown_once(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "sending-idle", W, H);
    open_session(&mut h, "s-kelp");
    h.click("chat-box");
    h.type_text("hello there");
    enter_at_once(&mut h);
    assert_eq!(h.fake.sent_texts(), Vec::<String>::new(), "the frame is drawn before the server is asked");
    assert_eq!(shown_in_the_pane(&mut h, "hello there"), 1, "the message is in the pane the moment Enter is pressed:\n{}", h.text_snapshot());
    assert_eq!(shown_in_the_pane(&mut h, strings::t("chat.sending")), 1, "…on its way:\n{}", h.text_snapshot());

    h.pump();
    assert_eq!(h.fake.sent_texts(), vec!["hello there".to_owned()], "it went out once");
    assert!(matches!(person_rows(&mut h, "hello there").as_slice(), [ChatItem::User { id: None, steered: false, delivery: None, .. }]), "the turn opened on it: it is sent, and stays");
    assert_eq!(shown_in_the_pane(&mut h, strings::t("chat.sending")), 0, "no sending word any more:\n{}", h.text_snapshot());
    assert_eq!(shown_in_the_pane(&mut h, "hello there"), 1);
    assert_eq!(shown_in_the_pane(&mut h, "pong"), 1, "the reply stands under it:\n{}", h.text_snapshot());

    h.fake.set_messages(
        "s-kelp",
        vec![
            json!({"id": 4, "at": "2026-12-14T01:00:00Z", "role": "user", "text": "hello there", "attachments": []}),
            json!({"id": 5, "at": "2026-12-14T01:00:05Z", "role": "assistant", "text": "pong", "status": "done"}),
        ],
    );
    h.perform_effect(Effect::LoadSession("s-kelp".into()));
    let rows = person_rows(&mut h, "hello there");
    assert!(
        matches!(rows.as_slice(), [ChatItem::User { id: Some(4), at, steered: false, delivery: None, .. }] if at == "2026-12-14T01:00:00Z"),
        "the server's copy stands in its place, with its sequence and time: {rows:?}"
    );
    assert_eq!(shown_in_the_pane(&mut h, "hello there"), 1, "shown once:\n{}", h.text_snapshot());
    assert_eq!(shown_in_the_pane(&mut h, "pong"), 1, "and the reply once");
}

#[gpui::test]
fn a_message_the_server_refuses_is_shown_as_not_sent_with_its_reason_and_can_go_again(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "sending-refused", W, H);
    h.fake.refuse_steering("s-kelp", "session-ended", "session s-kelp has ended");
    open_session(&mut h, "s-kelp");
    h.click("chat-box");
    h.type_text("can you hear me?");
    h.keys("enter");
    let said = strings::tf("chat.not_sent", &[("reason", "session s-kelp has ended")]);
    assert_eq!(shown_in_the_pane(&mut h, "can you hear me?"), 1, "the message stays in the pane:\n{}", h.text_snapshot());
    assert_eq!(shown_in_the_pane(&mut h, &said), 1, "…saying it was not sent, and why:\n{}", h.text_snapshot());
    assert_eq!(shown_in_the_pane(&mut h, strings::t("chat.sending")), 0);
    assert_eq!(h.fake.sent_texts(), vec!["can you hear me?".to_owned()], "it was asked for once");
    assert_eq!(h.text_bounds_all("can you hear me?").len(), 1, "the composer gave its words to the pane, once:\n{}", h.text_snapshot());

    h.perform_effect(Effect::LoadSession("s-kelp".into()));
    assert_eq!(shown_in_the_pane(&mut h, &said), 1, "a read of the session that does not hold it leaves the row where it is:\n{}", h.text_snapshot());

    let unsent = |h: &mut Harness| h.read(|s| s.state.chat("harbor").items.iter().rposition(|i| matches!(i, ChatItem::User { .. })).unwrap());
    let again = format!("unsent-again-{}", unsent(&mut h));
    h.click(&again);
    assert_eq!(h.fake.sent_texts(), vec!["can you hear me?", "can you hear me?"], "Send again sends the same message again");
    assert_eq!(shown_in_the_pane(&mut h, &said), 1, "refused again, it says so again:\n{}", h.text_snapshot());
    assert_eq!(h.text_bounds_all("can you hear me?").len(), 1, "and the message is still one row:\n{}", h.text_snapshot());
    let drop = format!("unsent-drop-{}", unsent(&mut h));
    h.click(&drop);
    assert_eq!(h.text_bounds_all("can you hear me?").len(), 0, "let go by the person, the row leaves:\n{}", h.text_snapshot());
    assert_eq!(shown_in_the_pane(&mut h, &said), 0);
}

#[gpui::test]
fn a_message_queued_behind_a_running_turn_waits_in_the_tray_and_stands_in_the_transcript_once_the_turn_takes_it(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "sending-queued-turn", W, H);
    h.fake.set_session_busy("s-kelp", true);
    open_session(&mut h, "s-kelp");
    assert!(h.read(|s| s.state.chat("harbor").streaming), "the window found the bot's turn running, and owns no stream of it");
    h.click("chat-box");
    h.type_text("and now this");
    enter_at_once(&mut h);
    assert_eq!(h.fake.sent_texts(), Vec::<String>::new(), "the frame is drawn before the server is asked");
    assert!(h.has_text(&strings::tf("chat.queue.head", &[("n", "1")])), "the message is visible at once where it waits, the tray:\n{}", h.text_snapshot());
    let tray = h.bounds("queue-tray");
    let waiting = h.text_bounds("and now this").unwrap_or_else(|| panic!("the tray shows the waiting message:\n{}", h.text_snapshot()));
    assert!(waiting.is_contained_within(&tray), "in the tray, not in the transcript: {waiting:?} {tray:?}");
    assert!(person_rows(&mut h, "and now this").is_empty(), "the two never show it twice: {:?}", h.read(|s| s.state.chat("harbor").items.clone()));

    h.pump();
    assert_eq!(h.fake.sent_texts(), vec!["and now this".to_owned()], "the row left the session's queue and went to the server as a turn of its own");
    assert!(!h.has_text(strings::t("chat.queue.note")), "nothing of it waits in the tray any more:\n{}", h.text_snapshot());
    assert!(
        matches!(person_rows(&mut h, "and now this").as_slice(), [ChatItem::User { id: None, steered: false, delivery: None, .. }]),
        "the transcript holds it from the moment the turn took it, once: {:?}",
        person_rows(&mut h, "and now this")
    );
    assert_eq!(shown_in_the_pane(&mut h, "and now this"), 1, "it is in the pane, and the read that follows the turn's end leaves it there:\n{}", h.text_snapshot());
    assert!(h.read(|s| s.state.chat("harbor").queue.is_empty() && s.state.chat("harbor").queue_in_flight.is_none() && !s.state.chat("harbor").queue_prompt));

    h.fake.set_session_busy("s-kelp", false);
    h.fake.set_messages(
        "s-kelp",
        vec![
            json!({"id": 9, "at": "2026-12-14T01:30:00Z", "role": "user", "text": "and now this"}),
            json!({"id": 10, "at": "2026-12-14T01:30:05Z", "role": "assistant", "text": "pong", "status": "done"}),
        ],
    );
    h.perform_effect(Effect::LoadSession("s-kelp".into()));
    let rows = person_rows(&mut h, "and now this");
    assert!(matches!(rows.as_slice(), [ChatItem::User { id: Some(9), at, delivery: None, .. }] if at == "2026-12-14T01:30:00Z"), "the server's copy replaces it, once: {rows:?}");
    assert_eq!(shown_in_the_pane(&mut h, "and now this"), 1, "shown once:\n{}", h.text_snapshot());
}

