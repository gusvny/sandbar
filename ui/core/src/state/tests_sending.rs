fn read(id: &str, busy: bool, messages: Vec<Value>) -> Session {
    serde_json::from_value(json!({ "id": id, "project": "p", "busy": busy, "messages": messages })).unwrap()
}

fn person_rows(s: &AppState, text: &str) -> Vec<ChatItem> {
    s.chat("p").items.iter().filter(|i| matches!(i, ChatItem::User { text: t, .. } if t == text)).cloned().collect()
}

fn refused(code: &str, message: &str) -> crate::api::ApiError {
    crate::api::ApiError::Refused { status: 409, code: code.into(), message: message.into() }
}

#[test]
fn a_sent_message_is_the_window_s_own_copy_on_its_way_until_the_server_takes_it() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    s.chat_mut("p").draft = "go left".into();
    assert_eq!(reduce(&mut s, Msg::SendDraft("p".into())), vec![Effect::StreamMessage("s1".into(), "p".into(), "go left".into(), vec![])]);
    assert!(matches!(person_rows(&s, "go left").as_slice(), [ChatItem::User { id: None, steered: false, delivery: Some(Delivery::Sending), .. }]), "the message is in the transcript at once, from the window's own state: {:?}", s.chat("p").items);
    reduce(&mut s, Msg::TurnStarted("p".into()));
    assert!(matches!(&s.chat("p").items[0], ChatItem::User { delivery: Some(Delivery::Sending), .. }), "the window beginning its own turn is not the server having the message: only the stream opening says so");
    assert!(is_stream_delta(&Msg::ChatEvent("p".into(), StreamEvent::Opened)), "it is gathered with the turn's own frames: it draws no frame of its own");
    assert!(reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Opened)).is_empty());
    let c = s.chat("p");
    assert!(matches!(&c.items[0], ChatItem::User { id: None, text, steered: false, delivery: None, .. } if text == "go left"), "the server took it: the mark goes and the message stays: {:?}", c.items);
    assert!(matches!(c.items.last(), Some(ChatItem::Assistant { live: true, .. })));
    assert_eq!(reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Text("working".into()))), Vec::<Effect>::new());

    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    s.chat_mut("p").draft = "go left".into();
    reduce(&mut s, Msg::SendDraft("p".into()));
    reduce(&mut s, Msg::TurnStarted("p".into()));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Thinking("hmm".into())));
    assert!(matches!(&s.chat("p").items[0], ChatItem::User { delivery: None, .. }), "a frame of the turn says the server has it too, whatever order the news arrives in");

    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    s.chat_mut("p").draft = "go left".into();
    reduce(&mut s, Msg::SendDraft("p".into()));
    reduce(&mut s, Msg::TurnStarted("p".into()));
    reduce(&mut s, Msg::SendSteered("p".into(), "go left".into(), vec![]));
    let c = s.chat("p");
    assert!(matches!(c.items.as_slice(), [ChatItem::User { id: None, text, steered: true, delivery: None, .. }] if text == "go left"), "a steer the server answers is taken at once: {:?}", c.items);
}

#[test]
fn a_reload_keeps_the_message_the_transcript_does_not_hold_and_replaces_the_one_it_does() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", false, vec![]))));
    s.chat_mut("p").draft = "go left".into();
    reduce(&mut s, Msg::SendDraft("p".into()));
    reduce(&mut s, Msg::TurnStarted("p".into()));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Text("working".into())));
    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", true, vec![]))));
    let c = s.chat("p");
    assert_eq!(c.items.len(), 2, "a read that holds nothing new leaves both the window's message and its streamed reply standing: {:?}", c.items);
    assert!(matches!(&c.items[0], ChatItem::User { id: None, text, delivery: None, .. } if text == "go left"));
    assert!(matches!(&c.items[1], ChatItem::Assistant { id: None, parts, live: true, .. } if assistant_text(parts) == "working"));

    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", false, vec![
        json!({"id": 4, "at": "2026-12-14T08:00:00Z", "role": "user", "text": "go left", "attachments": ["p1"]}),
        json!({"id": 5, "at": "2026-12-14T08:00:05Z", "role": "assistant", "text": "done", "status": "done"}),
    ]))));
    let c = s.chat("p");
    assert_eq!(c.items.len(), 2, "the server's copy stands in the window's place, once: {:?}", c.items);
    assert!(matches!(&c.items[0], ChatItem::User { id: Some(4), at, attachments, steered: false, delivery: None, .. } if at == "2026-12-14T08:00:00Z" && attachments == &vec!["p1".to_owned()]), "with the server's record: its sequence, its time, its attachments: {:?}", c.items[0]);
    assert_eq!(c.history.iter().map(|m| m.id).collect::<Vec<_>>(), vec![4, 5]);

    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", false, vec![
        json!({"id": 1, "at": "t1", "role": "user", "text": "yes", "status": "delivered"}),
        json!({"id": 2, "at": "t2", "role": "assistant", "text": "done", "status": "done"}),
    ]))));
    s.chat_mut("p").draft = "yes".into();
    reduce(&mut s, Msg::SendDraft("p".into()));
    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", false, vec![
        json!({"id": 1, "at": "t1", "role": "user", "text": "yes", "status": "delivered"}),
        json!({"id": 2, "at": "t2", "role": "assistant", "text": "done", "status": "done"}),
    ]))));
    let c = s.chat("p");
    assert_eq!(c.items.len(), 3, "an earlier message with the same words is not this one's copy: the new one stands: {:?}", c.items);
    assert!(matches!(c.items.last(), Some(ChatItem::User { id: None, text, delivery: Some(Delivery::Sending), .. }) if text == "yes"));
}

#[test]
fn a_message_the_server_refuses_stays_as_not_sent_with_its_reason_and_can_go_again() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", false, vec![]))));
    chip(&mut s);
    s.chat_mut("p").draft = "look at this".into();
    assert_eq!(reduce(&mut s, Msg::SendDraft("p".into())), vec![Effect::StreamMessage("s1".into(), "p".into(), "look at this".into(), vec!["p1".into()])]);
    assert!(s.chat("p").attachments.items.is_empty(), "the image went with the message");
    reduce(&mut s, Msg::TurnStarted("p".into()));
    assert!(reduce(&mut s, Msg::StreamFailed("p".into(), refused("session-ended", "session s1 has ended"))).is_empty());
    let c = s.chat("p");
    assert!(matches!(&c.items[0], ChatItem::User { id: None, text, delivery: Some(Delivery::NotSent(reason)), .. } if text == "look at this" && reason == "session s1 has ended"), "the message stays, saying why it did not go: {:?}", c.items);
    assert!(matches!(c.items.last(), Some(ChatItem::Assistant { status, live: false, .. }) if status.as_deref() == Some("error")), "under it the turn's own red row, as before");
    assert_eq!(c.turn_error.as_deref(), Some("409 session-ended: session s1 has ended"));

    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", false, vec![]))));
    assert_eq!(person_rows(&s, "look at this").len(), 1, "a read that does not hold it never drops it: {:?}", s.chat("p").items);
    assert!(matches!(person_rows(&s, "look at this").as_slice(), [ChatItem::User { delivery: Some(Delivery::NotSent(_)), .. }]));

    assert_eq!(reduce(&mut s, Msg::SendAgain("p".into(), 0, "look at this".into())), vec![Effect::StreamMessage("s1".into(), "p".into(), "look at this".into(), vec!["p1".into()])], "sent again as the same message, with its image");
    let c = s.chat("p");
    assert_eq!(person_rows(&s, "look at this").len(), 1, "once: the old row goes and the new one stands at the foot: {:?}", c.items);
    assert!(matches!(c.items.last(), Some(ChatItem::User { delivery: Some(Delivery::Sending), .. })));
    assert!(c.draft.is_empty(), "nothing is left in the composer");

    reduce(&mut s, Msg::TurnStarted("p".into()));
    assert!(reduce(&mut s, Msg::StreamFailed("p".into(), crate::api::ApiError::Unreachable("the server stopped answering".into()))).is_empty());
    let c = s.chat("p");
    let at = c.items.iter().rposition(|i| matches!(i, ChatItem::User { .. })).unwrap();
    assert!(matches!(&c.items[at], ChatItem::User { delivery: Some(Delivery::NotSent(reason)), .. } if reason == "the server stopped answering"), "lost on the way is said too, in the error's own words: {:?}", c.items[at]);
    assert!(reduce(&mut s, Msg::UnsentDrop("p".into(), at, "look at this".into())).is_empty());
    assert!(person_rows(&s, "look at this").is_empty(), "the person lets it go: it leaves, by their choice");

    for text in ["third", "fourth"] {
        s.chat_mut("p").draft = text.into();
        reduce(&mut s, Msg::SendDraft("p".into()));
        reduce(&mut s, Msg::TurnStarted("p".into()));
        reduce(&mut s, Msg::StreamFailed("p".into(), refused("session-ended", "session s1 has ended")));
    }
    assert!(reduce(&mut s, Msg::UnsentDrop("p".into(), 40, "third".into())).is_empty());
    assert!(person_rows(&s, "third").is_empty(), "a row the frame placed elsewhere is still found by its words: {:?}", s.chat("p").items);
    assert_eq!(person_rows(&s, "fourth").len(), 1, "the other one is still there: nothing was dropped by mistake");
}

#[test]
fn a_posted_row_the_server_takes_as_a_turn_of_its_own_stands_in_the_transcript_once() {
    let (mut s, mut held) = steering();
    s.chat_mut("p").draft = "first".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)]);
    assert!(held.get_mut("s1").unwrap().take(1), "the session gives the row to a turn: it is not held any more");
    assert!(reduce(&mut s, Msg::QueueTaken("s1".into(), 1)).is_empty(), "nothing waits behind it");
    let c = s.chat("p");
    assert!(c.queue.is_empty() && c.queue_in_flight.is_none(), "the tray no longer shows it: {:?}", c.queue);
    assert!(matches!(c.items.last(), Some(ChatItem::User { id: None, text, steered: false, delivery: None, .. }) if text == "first"), "the transcript shows it from the moment the session took it: {:?}", c.items);
    assert!(person_rows(&s, "first").len() == 1 && !c.queue_prompt);
    reduce(&mut s, Msg::TurnStarted("p".into()));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Text("pong".into())));
    assert_eq!(reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Done(json!({"status": "done"})))), Vec::<Effect>::new());
    assert_eq!(reduce(&mut s, Msg::QueueSent("s1".into(), 1, Ok(QueuedReply::Sent))), vec![Effect::LoadSession("s1".into())]);
    reduce(&mut s, Msg::SessionLoaded(Ok(shown("s1", false, vec![
        json!({"id": 1, "at": "t1", "role": "user", "text": "first"}),
        json!({"id": 2, "at": "t2", "role": "assistant", "text": "pong", "status": "done"}),
    ], &held["s1"].view()))));
    let c = s.chat("p");
    assert_eq!(c.items.len(), 2, "the server's copy replaces the window's: once, with its record: {:?}", c.items);
    assert!(matches!(&c.items[0], ChatItem::User { id: Some(1), at, delivery: None, .. } if at == "t1"));
}

#[test]
fn a_row_sent_as_a_new_turn_is_taken_when_the_session_takes_it_and_refused_leaves_it_to_the_tray() {
    let mut held = Held::new();
    let view = held.entry("s1".to_owned()).or_default().hold("too late");
    let mut s = AppState::default();
    s.open_chat("p", "s1");
    reduce(&mut s, Msg::SessionLoaded(Ok(shown("s1", false, vec![], &view))));
    assert_eq!(reduce(&mut s, Msg::QueueSendRemaining("p".into())), vec![Effect::QueueStart("s1".into(), "p".into(), 1)]);
    assert!(matches!(s.chat("p").items.last(), Some(ChatItem::User { delivery: Some(Delivery::Sending), .. })), "it shows at once as the person's message, on its way: {:?}", s.chat("p").items);
    assert!(held.get_mut("s1").unwrap().take(1));
    reduce(&mut s, Msg::TurnStarted("s1".into()));
    assert!(reduce(&mut s, Msg::QueueTaken("s1".into(), 1)).is_empty());
    let c = s.chat("p");
    assert_eq!(person_rows(&s, "too late").len(), 1, "the session taking it marks the row that already stands: nothing is added twice: {:?}", c.items);
    assert!(matches!(person_rows(&s, "too late").as_slice(), [ChatItem::User { delivery: None, .. }]), "marked taken where it stands, under the turn that took it: {c:?}");

    let mut held = Held::new();
    let view = held.entry("s1".to_owned()).or_default().hold("try again");
    let mut s = AppState::default();
    s.open_chat("p", "s1");
    reduce(&mut s, Msg::SessionLoaded(Ok(shown("s1", false, vec![], &view))));
    assert_eq!(reduce(&mut s, Msg::QueueSendRemaining("p".into())), vec![Effect::QueueStart("s1".into(), "p".into(), 1)]);
    reduce(&mut s, Msg::TurnStarted("s1".into()));
    assert_eq!(reduce(&mut s, Msg::StreamFailed("s1".into(), refused("session-busy", "a turn of session s1 is already running"))), vec![Effect::LoadSession("s1".into())]);
    let c = s.chat("p");
    assert_eq!(tray(&s), vec!["try again"], "the session still holds the row");
    assert!(person_rows(&s, "try again").is_empty(), "so the tray is the one place it shows, not the transcript too: {:?}", c.items);
}

#[test]
fn a_refusal_that_has_no_image_to_give_back_leaves_the_row_saying_it_was_not_sent() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", false, vec![]))));
    s.chat_mut("p").draft = "look".into();
    reduce(&mut s, Msg::SendDraft("p".into()));
    reduce(&mut s, Msg::TurnStarted("s1".into()));
    assert!(reduce(&mut s, Msg::SendNeedsVision("s1".into(), "attachments-need-vision".into(), "the model does not see images".into())).is_empty());
    let c = s.chat("p");
    assert!(
        matches!(c.items.as_slice(), [ChatItem::User { id: None, text, delivery: Some(Delivery::NotSent(reason)), .. }] if text == "look" && reason == "the model does not see images"),
        "nothing comes back to the composer, so the row stays and says why it did not go: {:?}",
        c.items
    );
    assert!(!c.streaming && c.draft.is_empty());
}

fn image_words(text: &str) -> String {
    format!("{text}\n[Image resized from 2788x832 to 2000x597.]")
}

fn person_rows_with_an_image(s: &AppState) -> Vec<ChatItem> {
    s.chat("p").items.iter().filter(|i| matches!(i, ChatItem::User { attachments, .. } if !attachments.is_empty())).cloned().collect()
}

#[test]
fn the_window_s_copy_of_a_message_with_an_image_gives_way_to_the_server_s_copy_however_the_agent_words_the_image() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", false, vec![
        json!({"id": 1, "at": "2026-12-14T05:59:19Z", "role": "assistant", "text": "nothing to do", "status": "done"}),
    ]))));
    chip(&mut s);
    s.chat_mut("p").draft = "the title shows two words".into();
    assert_eq!(reduce(&mut s, Msg::SendDraft("p".into())), vec![Effect::StreamMessage("s1".into(), "p".into(), "the title shows two words".into(), vec!["p1".into()])]);
    reduce(&mut s, Msg::TurnStarted("p".into()));
    assert!(reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Opened)).is_empty());
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Done(json!({"status": "done"}))));
    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", false, vec![
        json!({"id": 1, "at": "2026-12-14T05:59:19Z", "role": "assistant", "text": "nothing to do", "status": "done"}),
        json!({"id": 2, "at": "2026-12-14T05:59:47Z", "role": "user", "text": image_words("the title shows two words"), "attachments": ["p1"]}),
        json!({"id": 3, "at": "2026-12-14T06:00:33Z", "role": "assistant", "text": "the title is cut", "status": "done"}),
        json!({"id": 4, "at": "2026-12-14T06:09:19Z", "role": "user", "text": "Tick: read the state of my tasks", "source": {"kind": "time", "subscription": "tick", "condition": "every 10 minutes"}}),
        json!({"id": 5, "at": "2026-12-14T06:09:20Z", "role": "assistant", "text": "two tasks run", "status": "done"}),
        json!({"id": 6, "at": "2026-12-14T06:19:20Z", "role": "user", "text": "Tick: read the state of my tasks", "source": {"kind": "time", "subscription": "tick", "condition": "every 10 minutes"}}),
        json!({"id": 7, "at": "2026-12-14T06:19:21Z", "role": "assistant", "text": "still running", "status": "done"}),
    ]))));
    let c = s.chat("p");
    assert_eq!(c.items.len(), 7, "the agent's words about the image do not keep the window's copy standing beside the server's, under the newest turn: {:?}", c.items);
    assert!(
        matches!(&c.items[1], ChatItem::User { id: Some(2), at, attachments, delivery: None, .. } if at == "2026-12-14T05:59:47Z" && attachments == &vec!["p1".to_owned()]),
        "the server's copy stands where the transcript has it: under the turn before, over the turn it started: {:?}",
        c.items
    );
    assert!(matches!(c.items.last(), Some(ChatItem::Assistant { id: Some(7), .. })), "the newest turn ends the transcript: {:?}", c.items);
    assert_eq!(person_rows_with_an_image(&s).len(), 1, "drawn once");
}

#[test]
fn a_message_with_an_image_queued_behind_a_running_turn_gives_way_to_its_record_once_it_stands_in_the_transcript() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    let mut held = Held::new();
    let running: Session = serde_json::from_value(json!({"id": "s1", "project": "p", "busy": true})).unwrap();
    reduce(&mut s, Msg::SessionLoaded(Ok(running)));
    chip(&mut s);
    s.chat_mut("p").draft = "the title shows two words".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)], "the session holds it, image and words, and the running turn is asked for it");
    assert_eq!(held["s1"].rows[0].attachments, vec!["p1".to_owned()]);
    assert!(held.get_mut("s1").unwrap().take(1), "the session gives the row to a turn of its own");
    assert!(reduce(&mut s, Msg::QueueTaken("s1".into(), 1)).is_empty());
    let c = s.chat("p");
    assert!(
        matches!(c.items.last(), Some(ChatItem::User { id: None, text, attachments, delivery: None, .. }) if text == "the title shows two words" && attachments == &vec!["p1".to_owned()]),
        "it stands in the transcript from the moment the session took it: {:?}",
        c.items
    );
    reduce(&mut s, Msg::TurnStarted("s1".into()));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Text("pong".into())));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Done(json!({"status": "done"}))));
    let loaded = shown("s1", false, vec![
        json!({"id": 1, "at": "t1", "role": "user", "text": image_words("the title shows two words"), "attachments": ["p1"]}),
        json!({"id": 2, "at": "t2", "role": "assistant", "text": "the title is cut", "status": "done"}),
        json!({"id": 3, "at": "t3", "role": "assistant", "text": "a later turn", "status": "done"}),
    ], &held["s1"].view());
    reduce(&mut s, Msg::SessionLoaded(Ok(loaded)));
    let c = s.chat("p");
    assert_eq!(c.items.len(), 3, "the server's copy replaces the window's, once, in its place: {:?}", c.items);
    assert!(matches!(&c.items[0], ChatItem::User { id: Some(1), attachments, .. } if attachments == &vec!["p1".to_owned()]), "{:?}", c.items);
    assert!(matches!(c.items.last(), Some(ChatItem::Assistant { id: Some(3), .. })), "{:?}", c.items);
    assert_eq!(person_rows_with_an_image(&s).len(), 1);
}

#[test]
fn a_reload_that_finds_the_posted_row_with_its_image_in_the_transcript_takes_it_out_of_the_tray() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    let mut held = Held::new();
    let running: Session = serde_json::from_value(json!({"id": "s1", "project": "p", "busy": true})).unwrap();
    reduce(&mut s, Msg::SessionLoaded(Ok(running)));
    chip(&mut s);
    s.chat_mut("p").draft = "the title shows two words".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)], "the session held it and the running turn is asked for it");
    assert_eq!(s.chat("p").queue_in_flight, Some(1));
    assert!(held.get_mut("s1").unwrap().take(1), "the session gave the row to a turn; the window has not heard it");
    let loaded = shown("s1", false, vec![
        json!({"id": 1, "at": "t1", "role": "user", "text": image_words("the title shows two words"), "attachments": ["p1"]}),
        json!({"id": 2, "at": "t2", "role": "assistant", "text": "the title is cut", "status": "done"}),
    ], &held["s1"].view());
    reduce(&mut s, Msg::SessionLoaded(Ok(loaded)));
    let c = s.chat("p");
    assert!(c.queue.is_empty() && c.queue_in_flight.is_none(), "the transcript holds the row the window posted, image and all, and the session's queue no longer does: {:?}", c.queue);
    assert!(!c.queue_prompt, "nothing is left to ask about");
    assert_eq!(c.items.len(), 2, "and the transcript shows it once, in its place: {:?}", c.items);
}

fn window_past_the_message(id: &str) -> Session {
    serde_json::from_value(json!({"id": id, "project": "p", "busy": false, "older_count": 3, "messages": [
        {"id": 4, "at": "t4", "role": "assistant", "text": "later", "status": "done"},
        {"id": 5, "at": "t5", "role": "user", "text": "later question"},
        {"id": 6, "at": "t6", "role": "assistant", "text": "later", "status": "done"},
    ]})).unwrap()
}

fn gap_holding_the_message(id: &str) -> Session {
    serde_json::from_value(json!({"id": id, "project": "p", "busy": false, "older_count": 2, "messages": [
        {"id": 3, "at": "t3", "role": "user", "text": "look at this chart"},
    ]})).unwrap()
}

#[test]
fn a_taken_copy_older_than_the_window_gives_way_to_its_gap_and_one_the_server_has_not_taken_stays() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", false, vec![
        json!({"id": 1, "at": "t1", "role": "user", "text": "before"}),
        json!({"id": 2, "at": "t2", "role": "assistant", "text": "done", "status": "done"}),
    ]))));
    s.chat_mut("p").draft = "look at this chart".into();
    reduce(&mut s, Msg::SendDraft("p".into()));
    reduce(&mut s, Msg::TurnStarted("p".into()));
    assert!(reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Opened)).is_empty());
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Done(json!({"status": "done"}))));
    reduce(&mut s, Msg::SessionLoaded(Ok(window_past_the_message("s1"))));
    let c = s.chat("p");
    assert!(matches!(&c.items[2], ChatItem::Gap { missing: 1, before: 4 }), "the rows the page left out are a gap, where the message belongs: {:?}", c.items);
    assert!(person_rows(&s, "look at this chart").is_empty(), "a copy the server took, older than the window, stands nowhere: not under the newest turn: {:?}", c.items);
    assert!(matches!(c.items.last(), Some(ChatItem::Assistant { id: Some(6), .. })), "{:?}", c.items);
    reduce(&mut s, Msg::GapPageLoaded("s1".into(), 4, Ok(gap_holding_the_message("s1"))));
    let c = s.chat("p");
    assert!(matches!(&c.items[2], ChatItem::User { id: Some(3), text, .. } if text == "look at this chart") && c.holes.is_empty(), "the gap loaded, the server's record stands in its place: {:?}", c.items);

    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", false, vec![
        json!({"id": 1, "at": "t1", "role": "user", "text": "before"}),
        json!({"id": 2, "at": "t2", "role": "assistant", "text": "done", "status": "done"}),
    ]))));
    s.chat_mut("p").draft = "look at this chart".into();
    reduce(&mut s, Msg::SendDraft("p".into()));
    reduce(&mut s, Msg::SessionLoaded(Ok(window_past_the_message("s1"))));
    let c = s.chat("p");
    assert!(matches!(c.items.last(), Some(ChatItem::User { id: None, text, delivery: Some(Delivery::Sending), .. }) if text == "look at this chart"), "a copy the server has not taken is never dropped, wherever the window starts: {:?}", c.items);
    assert_eq!(c.items.iter().filter(|i| matches!(i, ChatItem::User { text, .. } if text == "look at this chart")).count(), 1);
    reduce(&mut s, Msg::GapPageLoaded("s1".into(), 4, Ok(gap_holding_the_message("s1"))));
    assert!(matches!(person_rows(&s, "look at this chart").as_slice(), [ChatItem::User { id: Some(3), .. }]), "the record's arrival replaces the copy at once, though the window has moved on since it was sent: {:?}", s.chat("p").items);
    reduce(&mut s, Msg::SessionLoaded(Ok(window_past_the_message("s1"))));
    let c = s.chat("p");
    assert!(matches!(person_rows(&s, "look at this chart").as_slice(), [ChatItem::User { id: Some(3), .. }]) && matches!(c.items.last(), Some(ChatItem::Assistant { id: Some(6), .. })), "and the next read leaves it there, once: {:?}", c.items);
}

#[test]
fn an_older_page_with_the_same_words_does_not_take_a_fresh_copy() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    let tail: Session = serde_json::from_value(json!({"id": "s1", "project": "p", "older_count": 2, "messages": [
        {"id": 3, "at": "t3", "role": "user", "text": "earlier"},
        {"id": 4, "at": "t4", "role": "assistant", "text": "done", "status": "done"},
    ]})).unwrap();
    reduce(&mut s, Msg::SessionLoaded(Ok(tail)));
    s.chat_mut("p").draft = "yes".into();
    reduce(&mut s, Msg::SendDraft("p".into()));
    let older: Session = serde_json::from_value(json!({"id": "s1", "project": "p", "older_count": 0, "messages": [
        {"id": 1, "at": "t1", "role": "user", "text": "yes"},
        {"id": 2, "at": "t2", "role": "assistant", "text": "done", "status": "done"},
    ]})).unwrap();
    reduce(&mut s, Msg::SessionPageLoaded("s1".into(), Ok(older)));
    let c = s.chat("p");
    assert_eq!(c.items.len(), 5, "the page's two rows, the tail's two, and the copy: {:?}", c.items);
    assert!(matches!(c.items.last(), Some(ChatItem::User { id: None, text, delivery: Some(Delivery::Sending), .. }) if text == "yes"), "a row the page brought from before the copy was sent is not its record, whatever its words: {:?}", c.items);
}

#[test]
fn a_stream_that_drops_after_a_steer_keeps_following_the_running_turn() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    s.chat_mut("p").loaded = true;
    reduce(&mut s, Msg::TurnStarted("p".into()));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Opened));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Text("working".into())));
    s.chat_mut("p").draft = "again".into();
    let mut held = Held::new();
    assert!(queued(&mut s, &mut held, Msg::SendDraft("p".into())).is_empty());
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Steered("again".into())));
    let fx = reduce(&mut s, Msg::StreamFailed("p".into(), crate::api::ApiError::Unreachable("the stream ended under it".into())));
    assert!(fx.contains(&Effect::LoadSession("s1".into())));
    let c = s.chat("p");
    assert!(!c.items.iter().any(|item| matches!(item, ChatItem::Assistant { status, .. } if status.as_deref() == Some("error"))), "a dropped client stream does not mark the turn failed");
    assert!(c.turn_error.is_none());
    assert!(c.stream_dropped && c.streaming && !c.turn.attached);
    assert!(c.items.iter().any(|item| matches!(item, ChatItem::User { text, .. } if text == "again")), "the steered message stands in the transcript");

    let busy: Session = serde_json::from_value(json!({"id": "s1", "project": "p", "role": "developer", "busy": true, "messages": [{"id": 1, "at": "2026-01-02T08:00:00Z", "role": "assistant", "text": "still going", "status": "streaming"}]})).unwrap();
    reduce(&mut s, Msg::SessionLoaded(Ok(busy)));
    assert!(s.chat("p").stream_dropped && s.chat("p").streaming && s.chat("p").turn_error.is_none());
    let fx = reduce(&mut s, Msg::Tick);
    assert!(fx.contains(&Effect::LoadSession("s1".into())), "a running turn not attached to a stream is followed on ticks");

    let done: Session = serde_json::from_value(json!({"id": "s1", "project": "p", "role": "developer", "busy": false, "messages": [{"id": 1, "at": "2026-01-02T08:00:00Z", "role": "assistant", "text": "finished", "status": "done"}]})).unwrap();
    reduce(&mut s, Msg::SessionLoaded(Ok(done)));
    let c = s.chat("p");
    assert!(!c.stream_dropped && !c.streaming && c.turn_error.is_none());
    let fx = reduce(&mut s, Msg::Tick);
    assert!(!fx.contains(&Effect::LoadSession("s1".into())));
}

#[test]
fn a_turn_stream_global_timeout_after_open_is_followed_and_not_an_error() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    reduce(&mut s, Msg::PickSession("p".into(), "s1".into()));
    reduce(&mut s, Msg::TurnStarted("p".into()));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Opened));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Thinking("long turn".into())));
    let fx = reduce(&mut s, Msg::StreamFailed("p".into(), crate::api::ApiError::Unreachable("timeout: global".into())));
    assert_eq!(fx.iter().filter(|e| matches!(e, Effect::LoadSession(id) if id == "s1")).count(), 1);
    let c = s.chat("p");
    assert!(c.turn_error.is_none(), "a client read timeout never shows Something went wrong");
    assert!(!c.items.iter().any(|item| matches!(item, ChatItem::Assistant { status, .. } if status.as_deref() == Some("error"))));
    assert!(c.stream_dropped && c.streaming && !c.turn.attached);

    let fresh: Session = serde_json::from_value(json!({"id": "s1", "project": "p", "role": "developer", "busy": true, "messages": []})).unwrap();
    let mut reopened = AppState::default();
    reopened.projects = vec![project("p")];
    reopened.selected = Some("p".into());
    reduce(&mut reopened, Msg::PickSession("p".into(), "s1".into()));
    reduce(&mut reopened, Msg::SessionLoaded(Ok(fresh)));
    assert!(!reopened.chat("p").stream_dropped);
    assert!(reopened.chat("p").streaming && reopened.chat("p").turn.is_running());
    let fx = reduce(&mut reopened, Msg::Tick);
    assert!(fx.contains(&Effect::LoadSession("s1".into())), "a freshly opened view of a running turn reattaches by following the session");
}

#[test]
fn a_stale_snapshot_after_the_turn_ends_does_not_erase_the_streamed_reply() {
    let reply = "这个形态很顺，基本就是把我们已有的东西产品化。";
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", true, vec![
        json!({"id": 334, "at": "t1", "role": "user", "text": "怎么做"}),
        json!({"id": 335, "at": "t2", "role": "assistant", "text": "之前的回答", "status": "done"}),
    ]))));
    reduce(&mut s, Msg::TurnStarted("p".into()));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Text(reply.into())));

    let lagging = reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", false, vec![
        json!({"id": 334, "at": "t1", "role": "user", "text": "怎么做"}),
        json!({"id": 335, "at": "t2", "role": "assistant", "text": "之前的回答", "status": "done"}),
    ]))));
    assert!(lagging.contains(&Effect::LoadSession("s1".into())), "a finished turn whose snapshot lacks the reply asks for a bounded re-read");
    let c = s.chat("p");
    assert!(c.items.iter().any(|item| matches!(item, ChatItem::Assistant { id: None, parts, .. } if assistant_text(parts) == reply)), "the streamed reply stays on screen: {:?}", c.items);
    assert_eq!(c.items.iter().filter(|item| matches!(item, ChatItem::Assistant { parts, .. } if assistant_text(parts) == reply)).count(), 1);

    let converged = reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", false, vec![
        json!({"id": 334, "at": "t1", "role": "user", "text": "怎么做"}),
        json!({"id": 335, "at": "t2", "role": "assistant", "text": "之前的回答", "status": "done"}),
        json!({"id": 336, "at": "t3", "role": "assistant", "text": reply, "status": "done"}),
    ]))));
    assert!(!converged.contains(&Effect::LoadSession("s1".into())));
    let c = s.chat("p");
    let replies: Vec<&ChatItem> = c.items.iter().filter(|item| matches!(item, ChatItem::Assistant { parts, .. } if assistant_text(parts) == reply)).collect();
    assert_eq!(replies.len(), 1, "the fresh snapshot reconciles to one bubble: {:?}", c.items);
    assert!(matches!(replies[0], ChatItem::Assistant { id: Some(336), live: false, .. }));
    assert!(!reduce(&mut s, Msg::Tick).contains(&Effect::LoadSession("s1".into())), "once the server row is on screen Tick stops reloading");
}

#[test]
fn an_older_snapshot_does_not_regress_the_server_tail_or_a_committed_row() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", false, vec![
        json!({"id": 335, "at": "t1", "role": "user", "text": "question"}),
        json!({"id": 336, "at": "t2", "role": "assistant", "text": "full committed answer", "status": "done"}),
    ]))));
    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", false, vec![
        json!({"id": 335, "at": "t1", "role": "user", "text": "question"}),
    ]))));
    let c = s.chat("p");
    assert_eq!(c.history.iter().map(|m| m.id).collect::<Vec<_>>(), vec![335, 336], "an older tail does not cut message 336");
    assert!(c.items.iter().any(|item| matches!(item, ChatItem::Assistant { id: Some(336), parts, .. } if assistant_text(parts) == "full committed answer")));

    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", true, vec![
        json!({"id": 335, "at": "t1", "role": "user", "text": "question"}),
        json!({"id": 336, "at": "t2", "role": "assistant", "text": "", "status": "streaming"}),
    ]))));
    let c = s.chat("p");
    assert!(c.items.iter().any(|item| matches!(item, ChatItem::Assistant { id: Some(336), parts, .. } if assistant_text(parts) == "full committed answer")), "a streaming placeholder never overwrites a committed row: {:?}", c.items);
}

#[test]
fn a_mid_turn_snapshot_with_a_partial_streaming_row_does_not_shorten_the_live_reply() {
    let reply = "这个形态很顺，基本就是把我们已有的东西产品化，而且还能继续往前走";
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", true, vec![
        json!({"id": 334, "at": "t1", "role": "user", "text": "怎么做"}),
        json!({"id": 335, "at": "t2", "role": "assistant", "text": "之前的回答", "status": "done"}),
    ]))));
    reduce(&mut s, Msg::TurnStarted("p".into()));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Text(reply.into())));

    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", true, vec![
        json!({"id": 334, "at": "t1", "role": "user", "text": "怎么做"}),
        json!({"id": 335, "at": "t2", "role": "assistant", "text": "之前的回答", "status": "done"}),
        json!({"id": 336, "at": "t3", "role": "assistant", "text": "这个形态", "status": "streaming"}),
    ]))));
    let c = s.chat("p");
    assert!(c.items.iter().any(|item| matches!(item, ChatItem::Assistant { parts, .. } if assistant_text(parts) == reply)), "the longer live text is kept over a partial row: {:?}", c.items);
    assert!(!c.items.iter().any(|item| matches!(item, ChatItem::Assistant { parts, .. } if assistant_text(parts) == "这个形态")), "the partial server row is not shown as a second bubble");

    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", false, vec![
        json!({"id": 334, "at": "t1", "role": "user", "text": "怎么做"}),
        json!({"id": 335, "at": "t2", "role": "assistant", "text": "之前的回答", "status": "done"}),
        json!({"id": 336, "at": "t3", "role": "assistant", "text": reply, "status": "done"}),
    ]))));
    let c = s.chat("p");
    assert_eq!(c.items.iter().filter(|item| matches!(item, ChatItem::Assistant { id: Some(336), live: false, parts, .. } if assistant_text(parts) == reply)).count(), 1, "the done row replaces the live bubble cleanly: {:?}", c.items);
    assert_eq!(c.items.iter().filter(|item| matches!(item, ChatItem::Assistant { id: None, .. })).count(), 0);
}

#[test]
fn a_lagging_finished_turn_refetches_only_a_bounded_number_of_times() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", true, vec![
        json!({"id": 1, "at": "t1", "role": "user", "text": "q"}),
        json!({"id": 335, "at": "t2", "role": "assistant", "text": "before", "status": "done"}),
    ]))));
    reduce(&mut s, Msg::TurnStarted("p".into()));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Text("streamed answer".into())));
    let lagging = || read("s1", false, vec![
        json!({"id": 1, "at": "t1", "role": "user", "text": "q"}),
        json!({"id": 335, "at": "t2", "role": "assistant", "text": "before", "status": "done"}),
    ]);
    let mut refetches = 0;
    for _ in 0..4 {
        let fx = reduce(&mut s, Msg::SessionLoaded(Ok(lagging())));
        refetches += fx.iter().filter(|e| **e == Effect::LoadSession("s1".into())).count();
    }
    assert_eq!(refetches, 1, "back-to-back stale snapshots do not spend every retry at once");
    for _ in 0..8 {
        let tick = reduce(&mut s, Msg::Tick);
        refetches += tick.iter().filter(|e| **e == Effect::LoadSession("s1".into())).count();
        let fx = reduce(&mut s, Msg::SessionLoaded(Ok(lagging())));
        refetches += fx.iter().filter(|e| **e == Effect::LoadSession("s1".into())).count();
    }
    assert_eq!(refetches, super::chat::TAIL_REFRESH_LIMIT as usize, "a turn whose commit never lands stops asking after a few tries");
    assert!(!reduce(&mut s, Msg::Tick).contains(&Effect::LoadSession("s1".into())), "spent retries stop ticking reloads");
    assert!(s.chat("p").items.iter().any(|item| matches!(item, ChatItem::Assistant { parts, .. } if assistant_text(parts) == "streamed answer")), "the streamed text is still not erased");
}

#[test]
fn a_connection_drop_after_a_terminal_error_keeps_the_servers_error() {
    for terminal in [
        StreamEvent::Error("harness: writer lease is already held".into()),
        StreamEvent::Done(json!({"status": "error", "error": "model failed"})),
    ] {
        let mut s = AppState::default();
        s.chat_mut("p").session_id = Some("s1".into());
        reduce(&mut s, Msg::TurnStarted("p".into()));
        reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Opened));
        reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Text("half".into())));
        reduce(&mut s, Msg::ChatEvent("p".into(), terminal));
        let expected = s.chat("p").turn_error.clone();
        assert!(expected.is_some());
        reduce(&mut s, Msg::StreamFailed("p".into(), crate::api::ApiError::Unreachable("connection reset by peer".into())));
        let c = s.chat("p");
        assert_eq!(c.turn_error, expected);
        assert!(!c.stream_dropped && !c.streaming && !c.turn.is_running());
        assert!(c.items.iter().any(|item| matches!(item, ChatItem::Assistant { status, .. } if status.as_deref() == Some("error"))));
    }
}

#[test]
fn a_live_reply_after_a_streaming_row_in_history_reconciles_without_a_twin() {
    let reply = "这个形态很顺，基本就是把我们已有的东西产品化。";
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", true, vec![
        json!({"id": 334, "at": "t1", "role": "user", "text": "怎么做"}),
        json!({"id": 335, "at": "t2", "role": "assistant", "text": "之前的回答", "status": "done"}),
        json!({"id": 336, "at": "t3", "role": "assistant", "text": "这个形态", "status": "streaming"}),
    ]))));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Text(reply.into())));
    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", true, vec![
        json!({"id": 334, "at": "t1", "role": "user", "text": "怎么做"}),
        json!({"id": 335, "at": "t2", "role": "assistant", "text": "之前的回答", "status": "done"}),
        json!({"id": 336, "at": "t3", "role": "assistant", "text": "这个形态", "status": "streaming"}),
    ]))));
    let fx = reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", false, vec![
        json!({"id": 334, "at": "t1", "role": "user", "text": "怎么做"}),
        json!({"id": 335, "at": "t2", "role": "assistant", "text": "之前的回答", "status": "done"}),
        json!({"id": 336, "at": "t3", "role": "assistant", "text": reply, "status": "done"}),
    ]))));
    assert!(!fx.contains(&Effect::LoadSession("s1".into())), "a reconciled reply does not keep self-healing");
    let c = s.chat("p");
    assert_eq!(c.items.iter().filter(|item| matches!(item, ChatItem::Assistant { parts, .. } if assistant_text(parts) == reply)).count(), 1, "no twin after a streaming row id became the watermark: {:?}", c.items);
    assert!(c.items.iter().any(|item| matches!(item, ChatItem::Assistant { id: Some(336), live: false, parts, .. } if assistant_text(parts) == reply)));
    assert!(!c.items.iter().any(|item| matches!(item, ChatItem::Assistant { id: None, .. })), "no live bubble left: {:?}", c.items);
}

#[test]
fn replayed_stream_text_after_a_done_row_does_not_leave_a_permanent_twin() {
    let reply = "这个形态很顺，基本就是把我们已有的东西产品化。";
    let done = || read("s1", false, vec![
        json!({"id": 334, "at": "t1", "role": "user", "text": "怎么做"}),
        json!({"id": 335, "at": "t2", "role": "assistant", "text": "之前的回答", "status": "done"}),
        json!({"id": 336, "at": "t3", "role": "assistant", "text": reply, "status": "done"}),
    ]);
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    reduce(&mut s, Msg::SessionLoaded(Ok(done())));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Text(reply.into())));
    for _ in 0..7 {
        let fx = reduce(&mut s, Msg::SessionLoaded(Ok(done())));
        assert!(!fx.contains(&Effect::LoadSession("s1".into())));
        let c = s.chat("p");
        assert!(!c.items.iter().any(|item| matches!(item, ChatItem::Assistant { id: None, .. })), "replayed delta twin is removed: {:?}", c.items);
        assert_eq!(c.items.iter().filter(|item| matches!(item, ChatItem::Assistant { parts, .. } if assistant_text(parts) == reply)).count(), 1);
    }
}

#[test]
fn a_blank_live_bubble_does_not_pair_a_later_live_reply_with_an_earlier_server_row() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", true, vec![
        json!({"id": 334, "at": "t1", "role": "user", "text": "q1"}),
        json!({"id": 335, "at": "t2", "role": "assistant", "text": "answer 0", "status": "done"}),
    ]))));
    reduce(&mut s, Msg::TurnStarted("p".into()));
    reduce(&mut s, Msg::TurnStarted("p".into()));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Text("turn two streamed reply".into())));

    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", true, vec![
        json!({"id": 334, "at": "t1", "role": "user", "text": "q1"}),
        json!({"id": 335, "at": "t2", "role": "assistant", "text": "answer 0", "status": "done"}),
        json!({"id": 336, "at": "t3", "role": "assistant", "text": "turn one committed reply", "status": "done"}),
    ]))));
    let c = s.chat("p");
    assert!(c.items.iter().any(|item| matches!(item, ChatItem::Assistant { id: Some(336), parts, .. } if assistant_text(parts) == "turn one committed reply")), "committed row 336 stays: {:?}", c.items);
    assert!(c.items.iter().any(|item| matches!(item, ChatItem::Assistant { id: None, parts, .. } if assistant_text(parts) == "turn two streamed reply")), "later live text is not traded for row 336: {:?}", c.items);
}

#[test]
fn a_thinking_or_tool_only_live_bubble_survives_a_lagging_snapshot_and_asks_for_a_reread() {
    for tool_only in [false, true] {
        let mut s = AppState::default();
        s.chat_mut("p").session_id = Some("s1".into());
        let history = || vec![
            json!({"id": 334, "at": "t1", "role": "user", "text": "q"}),
            json!({"id": 335, "at": "t2", "role": "assistant", "text": "earlier answer", "status": "done"}),
        ];
        reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", true, history()))));
        reduce(&mut s, Msg::TurnStarted("p".into()));
        if tool_only {
            reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Tool { phase: "start".into(), name: "bash".into(), summary: "ls".into(), description: None, arguments: None }));
        } else {
            reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Thinking("think first".into())));
        }
        let fx = reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", false, history()))));
        let c = s.chat("p");
        assert!(c.items.iter().any(|item| matches!(item, ChatItem::Assistant { id: None, parts, .. } if !assistant_is_blank(parts))), "live non-text bubble must stay: {:?}", c.items);
        assert!(fx.contains(&Effect::LoadSession("s1".into())), "a re-read is asked for");
    }
}

#[test]
fn a_short_live_prefix_of_the_previous_answer_is_not_swallowed_by_that_row() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    let history = || vec![
        json!({"id": 334, "at": "t1", "role": "user", "text": "q"}),
        json!({"id": 335, "at": "t2", "role": "assistant", "text": "ok, i will do it now", "status": "done"}),
    ];
    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", true, history()))));
    reduce(&mut s, Msg::TurnStarted("p".into()));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Text("ok".into())));
    let fx = reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", false, history()))));
    let c = s.chat("p");
    assert!(c.items.iter().any(|item| matches!(item, ChatItem::Assistant { id: None, parts, .. } if assistant_text(parts) == "ok")), "the new turn's own live text must stay: {:?}", c.items);
    assert!(fx.contains(&Effect::LoadSession("s1".into())));
}

#[test]
fn a_mid_turn_snapshot_with_a_partial_streaming_row_keeps_streamed_tool_rows() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", true, vec![
        json!({"id": 334, "at": "t1", "role": "user", "text": "q"}),
        json!({"id": 335, "at": "t2", "role": "assistant", "text": "earlier answer", "status": "done"}),
    ]))));
    reduce(&mut s, Msg::TurnStarted("p".into()));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Tool { phase: "start".into(), name: "bash".into(), summary: "ls".into(), description: None, arguments: None }));
    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", true, vec![
        json!({"id": 334, "at": "t1", "role": "user", "text": "q"}),
        json!({"id": 335, "at": "t2", "role": "assistant", "text": "earlier answer", "status": "done"}),
        json!({"id": 336, "at": "t3", "role": "assistant", "text": "partial", "status": "streaming"}),
    ]))));
    let c = s.chat("p");
    assert!(c.items.iter().any(|item| matches!(item, ChatItem::Assistant { id: None, parts, .. } if assistant_tool_count(parts) == 1)), "the streamed tool row stays on screen mid-turn: {:?}", c.items);
    assert!(!c.items.iter().any(|item| matches!(item, ChatItem::Assistant { id: Some(336), .. })), "the partial server row is not shown alongside: {:?}", c.items);
}

#[test]
fn a_trailing_stream_fragment_after_a_committed_done_row_is_reconciled() {
    let reply = "这个形态很顺，基本就是把我们已有的东西产品化。";
    let partial = "这个形态很顺，基本就是把我们已有的东西";
    let before = || read("s1", true, vec![
        json!({"id": 334, "at": "t1", "role": "user", "text": "怎么做"}),
        json!({"id": 335, "at": "t2", "role": "assistant", "text": "之前的回答", "status": "done"}),
    ]);
    let done = || read("s1", false, vec![
        json!({"id": 334, "at": "t1", "role": "user", "text": "怎么做"}),
        json!({"id": 335, "at": "t2", "role": "assistant", "text": "之前的回答", "status": "done"}),
        json!({"id": 336, "at": "t3", "role": "assistant", "text": reply, "status": "done"}),
    ]);
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    reduce(&mut s, Msg::SessionLoaded(Ok(before())));
    reduce(&mut s, Msg::TurnStarted("p".into()));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Text(partial.into())));
    reduce(&mut s, Msg::SessionLoaded(Ok(done())));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Text("产品化。".into())));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Done(json!({"status": "done"}))));
    for _ in 0..7 {
        let fx = reduce(&mut s, Msg::SessionLoaded(Ok(done())));
        assert!(!fx.contains(&Effect::LoadSession("s1".into())));
    }
    let c = s.chat("p");
    assert!(!c.items.iter().any(|item| matches!(item, ChatItem::Assistant { id: None, .. })), "no trailing fragment twin: {:?}", c.items);
    assert_eq!(c.items.iter().filter(|item| matches!(item, ChatItem::Assistant { id: Some(336), parts, .. } if assistant_text(parts) == reply)).count(), 1);
}

#[test]
fn late_thinking_and_text_frames_after_a_committed_done_row_are_reconciled() {
    let reply = "这个形态很顺，基本就是把我们已有的东西产品化。";
    let history = || vec![
        json!({"id": 334, "at": "t1", "role": "user", "text": "怎么做"}),
        json!({"id": 335, "at": "t2", "role": "assistant", "text": "之前的回答", "status": "done"}),
    ];
    let done = || read("s1", false, vec![
        json!({"id": 334, "at": "t1", "role": "user", "text": "怎么做"}),
        json!({"id": 335, "at": "t2", "role": "assistant", "text": "之前的回答", "status": "done"}),
        json!({"id": 336, "at": "t3", "role": "assistant", "text": reply, "thinking": "late thought", "status": "done"}),
    ]);
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", true, history()))));
    reduce(&mut s, Msg::SessionLoaded(Ok(done())));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Thinking("late thought".into())));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Text(reply.into())));
    for _ in 0..7 {
        let fx = reduce(&mut s, Msg::SessionLoaded(Ok(done())));
        assert!(!fx.contains(&Effect::LoadSession("s1".into())));
    }
    let c = s.chat("p");
    assert!(!c.items.iter().any(|item| matches!(item, ChatItem::Assistant { id: None, .. })), "no replayed thinking+text twin: {:?}", c.items);
    assert_eq!(c.items.iter().filter(|item| matches!(item, ChatItem::Assistant { id: Some(336), .. })).count(), 1);
}

#[test]
fn an_identical_or_suffix_reply_in_a_new_turn_is_not_swallowed_by_the_previous_answer() {
    for (previous_answer, new_reply) in [("Done.", "Done."), ("这个形态很顺，基本就是把我们已有的东西产品化。", "产品化。")] {
        let mut s = AppState::default();
        s.chat_mut("p").session_id = Some("s1".into());
        let history = || vec![
            json!({"id": 334, "at": "t1", "role": "user", "text": "run it"}),
            json!({"id": 335, "at": "t2", "role": "assistant", "text": previous_answer, "status": "done"}),
        ];
        reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", true, history()))));
        reduce(&mut s, Msg::TurnStarted("p".into()));
        reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Text(new_reply.into())));
        let fx = reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", false, history()))));
        assert!(s.chat("p").items.iter().any(|i| matches!(i, ChatItem::Assistant { id: None, parts, .. } if assistant_text(parts) == new_reply)), "new turn reply {new_reply:?} stays after a stale snapshot: {:?}", s.chat("p").items);
        assert!(fx.contains(&Effect::LoadSession("s1".into())), "self-heal asks for the committed row");
    }
}

#[test]
fn a_replayed_fragment_after_a_kept_live_user_item_is_reconciled_with_the_committed_row() {
    let reply = "committed answer";
    let done = || read("s1", false, vec![
        json!({"id": 334, "at": "t1", "role": "user", "text": "q"}),
        json!({"id": 335, "at": "t2", "role": "assistant", "text": reply, "status": "done"}),
    ]);
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    reduce(&mut s, Msg::SessionLoaded(Ok(done())));
    s.chat_mut("p").items.push(ChatItem::User { id: None, at: "t3".into(), text: "next queued".into(), attachments: Vec::new(), steered: false, delivery: None, sent_after: 0 });
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Text(reply.into())));
    for _ in 0..7 {
        let fx = reduce(&mut s, Msg::SessionLoaded(Ok(done())));
        assert!(!fx.contains(&Effect::LoadSession("s1".into())));
    }
    let c = s.chat("p");
    assert!(!c.items.iter().any(|item| matches!(item, ChatItem::Assistant { id: None, .. })), "replay fragment after a kept live user item is removed: {:?}", c.items);
    assert_eq!(c.items.iter().filter(|item| matches!(item, ChatItem::Assistant { id: Some(335), .. })).count(), 1);
}

#[test]
fn a_meter_only_live_bubble_asks_for_a_bounded_reread() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    let history = || vec![
        json!({"id": 334, "at": "t1", "role": "user", "text": "q"}),
        json!({"id": 335, "at": "t2", "role": "assistant", "text": "earlier answer", "status": "done"}),
    ];
    reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", false, history()))));
    s.chat_mut("p").items.push(ChatItem::Assistant { id: None, at: "t3".into(), parts: Vec::new(), status: None, usage: None, turns: None, live: true, meter: Some("12k tokens".into()) });
    s.chat_mut("p").tail_refresh_left = super::chat::TAIL_REFRESH_LIMIT;
    let fx = reduce(&mut s, Msg::SessionLoaded(Ok(read("s1", false, history()))));
    assert!(fx.contains(&Effect::LoadSession("s1".into())), "meter-only kept bubble asks for a re-read: {:?}", fx);
}
