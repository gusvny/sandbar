const WORDS: &str = "the title shows two words";
const EARLIER: &str = "the rail is crooked";
const NOTE: &str = "[Image resized from 2788x832 to 2000x597.]";
const TICK: &str = "Tick: read the state of my tasks";

fn noted(words: &str) -> String {
    format!("{words}\n{NOTE}")
}

fn tick_row(id: i64, at: &str) -> serde_json::Value {
    json!({"id": id, "at": at, "role": "user", "text": TICK, "source": {"kind": "time", "subscription": "tick", "condition": "every 10 minutes"}})
}

fn history() -> Vec<serde_json::Value> {
    let mut rows: Vec<serde_json::Value> = (1..=240).map(|i| if i % 2 == 1 { user_message(i, &format!("question {i}")) } else { assistant_message(i, &format!("answer {i}")) }).collect();
    rows[238] = json!({"id": 239, "at": "2026-12-14T05:48:57Z", "role": "user", "text": noted(EARLIER), "attachments": ["shot-earlier"]});
    rows
}

fn turns_after(shot: &str) -> Vec<serde_json::Value> {
    vec![
        json!({"id": 241, "at": "2026-12-14T05:59:47Z", "role": "user", "text": noted(WORDS), "attachments": [shot]}),
        json!({"id": 242, "at": "2026-12-14T06:00:33Z", "role": "assistant", "text": "the title is cut", "status": "done"}),
        tick_row(243, "2026-12-14T06:09:19Z"),
        json!({"id": 244, "at": "2026-12-14T06:09:20Z", "role": "assistant", "text": "two tasks run", "status": "done"}),
        tick_row(245, "2026-12-14T07:49:19Z"),
        json!({"id": 246, "at": "2026-12-14T07:49:20Z", "role": "assistant", "text": "nothing to do", "status": "done"}),
    ]
}

fn row_of(items: &[ChatItem], id: i64) -> usize {
    items.iter().position(|item| matches!(item, ChatItem::User { id: Some(k), .. } | ChatItem::Reminder { id: Some(k), .. } | ChatItem::Assistant { id: Some(k), .. } if *k == id)).unwrap_or_else(|| panic!("row {id} is held: {items:?}"))
}

fn images_in(items: &[ChatItem]) -> Vec<(usize, &ChatItem)> {
    items.iter().enumerate().filter(|(_, item)| matches!(item, ChatItem::User { attachments, .. } if !attachments.is_empty())).collect()
}

fn paste_screenshot(h: &mut Harness) -> String {
    let png = include_bytes!("../../core/tests/fixtures/orca.png").to_vec();
    h.dispatch(Msg::PasteImage("harbor".into(), "pasted-1.png".into(), "image/png", png));
    h.read(|s| match s.state.chat("harbor").attachments.items.as_slice() {
        [sandbar_ui::attach::Attachment::Ready { id, .. }] => id.clone(),
        other => panic!("the screenshot is uploaded and ready to go with the words: {other:?}"),
    })
}

fn later_turns_read(h: &mut Harness, shot: &str) -> Vec<ChatItem> {
    let mut rows = history();
    rows.extend(turns_after(shot));
    h.fake.set_messages("s-kelp", rows);
    h.perform_effect(Effect::LoadSession("s-kelp".into()));
    let items = h.read(|s| s.state.chat("harbor").items.clone());
    assert_eq!(items.len(), 206, "the newest turn ends the transcript: nothing of the window's own stands under it: {items:?}");
    assert!(matches!(items.last(), Some(ChatItem::Assistant { id: Some(246), .. })), "{items:?}");
    assert!(!items.iter().any(|item| matches!(item, ChatItem::User { id: None, .. })), "the window's copy gave way to the server's: {items:?}");
    let held = images_in(&items);
    assert!(matches!(held.as_slice(), [(_, ChatItem::User { id: Some(239), .. }), (_, ChatItem::User { id: Some(241), at, attachments, .. })] if at == "2026-12-14T05:59:47Z" && attachments == &vec![shot.to_owned()]), "each message with an image is held once, by the server's record: {items:?}");
    assert!(row_of(&items, 240) < row_of(&items, 241) && row_of(&items, 241) < row_of(&items, 242), "the message stands between the turn before it and the turn it started: {items:?}");
    assert!(row_of(&items, 238) < row_of(&items, 239) && row_of(&items, 239) < row_of(&items, 240), "the earlier one between its own: {items:?}");
    assert_eq!(h.read(|s| s.state.chat("harbor").older_count), 40, "the history the window holds grew at its end only");

    assert_eq!(shown_in_the_pane(h, WORDS), 1, "the words are on screen once:\n{}", h.text_snapshot());
    assert_eq!(shown_in_the_pane(h, "nothing to do"), 1, "the newest turn is on screen:\n{}", h.text_snapshot());
    let bubble = h.bounds(&format!("user-bubble-{}", row_of(&items, 241)));
    let its_turn = h.bounds(&format!("assistant-msg-{}", row_of(&items, 242)));
    let newest = h.bounds(&format!("assistant-msg-{}", items.len() - 1));
    assert!(bubble.bottom() <= its_turn.top(), "the bubble sits above the turn it started: {bubble:?} {its_turn:?}");
    assert!(bubble.bottom() < newest.top(), "and above the newest turn: it is not drawn as the newest message: {bubble:?} {newest:?}");
    let row = h.bounds(&format!("chat-row-{}", row_of(&items, 241)));
    let clock = strings::clock("2026-12-14T05:59:47Z");
    let in_row = |p: &sandbar_ui::ui::record::PaintedText| p.bounds.top() >= row.top() - px(1.) && p.bounds.bottom() <= row.bottom() + px(1.);
    let drawn = h.painted().into_iter().filter(in_row).map(|p| p.text.trim().to_owned()).collect::<Vec<_>>();
    assert!(drawn.contains(&clock), "drawn with the time of the server's record, not the moment the window sent it: {drawn:?}");
    assert!(drawn.iter().any(|text| text.contains(NOTE)), "and with what the agent said of its image: {drawn:?}");
    items
}

#[gpui::test]
fn a_persons_message_with_an_image_stands_between_its_turns_once_in_a_session_longer_than_one_window(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "image-in-its-place", W, H);
    h.fake.set_messages("s-kelp", history());
    open_session(&mut h, "s-kelp");
    assert_eq!(h.read(|s| s.state.chat("harbor").older_count), 40, "the window holds one window of a session longer than that");
    assert_eq!(shown_in_the_pane(&mut h, EARLIER), 1, "a message with an image the server holds between two turns is drawn once, where the transcript has it:\n{}", h.text_snapshot());

    let shot = paste_screenshot(&mut h);
    h.click("chat-box");
    h.type_text(WORDS);
    enter_at_once(&mut h);
    assert_eq!(shown_in_the_pane(&mut h, WORDS), 1, "the message is in the pane the moment Enter is pressed:\n{}", h.text_snapshot());
    h.pump();
    assert_eq!(h.fake.sent_texts(), vec![WORDS.to_owned()], "it went out once, with the image");
    assert_eq!(shown_in_the_pane(&mut h, "pong"), 1, "and the reply stands under it:\n{}", h.text_snapshot());
    let before = h.read(|s| s.state.chat("harbor").items.clone());
    let own = images_in(&before);
    assert!(matches!(own.as_slice(), [_, (at, ChatItem::User { id: None, attachments, .. })] if *at == before.len() - 2 && attachments == &vec![shot.clone()]), "until the server's record arrives the window holds its own copy, under everything: {before:?}");

    later_turns_read(&mut h, &shot);
}

#[gpui::test]
fn a_message_with_an_image_queued_behind_a_running_turn_stands_once_in_its_place_when_later_turns_arrive(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "image-queued-in-place", W, H);
    h.fake.set_messages("s-kelp", history());
    h.fake.set_session_busy("s-kelp", true);
    open_session(&mut h, "s-kelp");
    assert!(h.read(|s| s.state.chat("harbor").streaming), "the window found the bot's turn running, and owns no stream of it");

    let shot = paste_screenshot(&mut h);
    h.click("chat-box");
    h.type_text(WORDS);
    enter_at_once(&mut h);
    assert!(person_rows(&mut h, WORDS).is_empty(), "while the turn runs the message waits in the tray, not in the transcript: {:?}", h.read(|s| s.state.chat("harbor").items.clone()));
    h.pump();
    assert_eq!(h.fake.sent_texts(), vec![WORDS.to_owned()], "the row left the session's queue and went to the server as a turn of its own");
    assert!(matches!(person_rows(&mut h, WORDS).as_slice(), [ChatItem::User { id: None, attachments, delivery: None, .. }] if attachments == &vec![shot.clone()]), "from the moment the session took it, the transcript shows the window's copy, image and words: {:?}", person_rows(&mut h, WORDS));
    assert_eq!(person_rows(&mut h, WORDS).len(), 1, "the person's message is held once, with the streamed reply kept below it: {:?}", h.read(|s| s.state.chat("harbor").items.clone()));
    let pane = h.bounds("chat-list");
    let centered_in_pane = h.text_bounds_all(WORDS).into_iter().filter(|b| {
        let c = b.center();
        c.x >= pane.left() && c.x <= pane.right() && c.y >= pane.top() && c.y <= pane.bottom()
    }).count();
    assert_eq!(centered_in_pane, 1, "centered inside the chat pane {pane:?} at {:?}:\n{}", h.text_bounds_all(WORDS), h.text_snapshot());
    assert_eq!(h.text_bounds_all(WORDS).len(), 1, "and nowhere else in the window:\n{}", h.text_snapshot());

    h.fake.set_session_busy("s-kelp", false);
    later_turns_read(&mut h, &shot);
}
