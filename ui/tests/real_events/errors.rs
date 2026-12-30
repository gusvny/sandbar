fn colour_saying(h: &mut Harness, needle: &str) -> Option<Hsla> {
    h.painted().into_iter().find(|p| p.text.contains(needle)).and_then(|p| p.colour)
}

#[gpui::test]
fn a_failing_turn_shows_a_themed_error_row_and_the_status_line(cx: &mut TestAppContext) {
    use sandbar_ui::model::StreamEvent;
    let mut h = Harness::open(cx, "turn-error", W, H);
    open_session(&mut h, "s-kelp");
    let lease = "harness: writer lease is already held for /Users/x/Library/Application Support/sandbar/sessions/chat/sandbar/2026/12/261205-5EgR/transcript.jsonl";
    h.dispatch(Msg::TurnStarted("harbor".into()));
    h.dispatch(Msg::ChatEvent("harbor".into(), StreamEvent::Done(json!({"status": "error", "error": lease}))));
    let (bad, muted, text_colour) = h.read(|s| (s.theme.bad, s.theme.muted, s.theme.text));
    let row = h.bounds("turn-error-0");
    let turn = h.bounds("assistant-msg-0");
    let rows = h.bounds("chat-rows");
    assert!(row.is_contained_within(&turn), "the error row is under the turn that failed: row {row:?} turn {turn:?}");
    assert!(row.top() >= turn.top() && row.bottom() <= turn.bottom() + px(1.), "row {row:?} turn {turn:?}");
    assert!(row.is_contained_within(&rows), "the row is in the chat's own row list, not a strip over the window: row {row:?} rows {rows:?}");
    assert!(h.has_text(lease), "the row carries the message whole:\n{}", h.text_snapshot());
    let lease_bounds = h.text_bounds(lease).expect("the row paints the whole message");
    assert!(lease_bounds.is_contained_within(&row), "the row wraps the message; it is not clipped mid-word: text {lease_bounds:?} row {row:?}");
    assert!(h.has_text(strings::t("chat.failed")), "…under the sentence that says what happened:\n{}", h.text_snapshot());
    assert_eq!(colour_saying(&mut h, "writer lease is already held for"), Some(bad), "the message wears the theme's bad colour");
    assert_eq!(colour_saying(&mut h, strings::t("chat.failed")), Some(bad), "so does the sentence");
    assert_ne!(bad, muted);
    assert_ne!(bad, text_colour);
    let close = h.bounds("turn-error-close-0");
    assert!(close.is_contained_within(&row), "the Close control is in the row: close {close:?} row {row:?}");

    let status = h.bounds("turn-error-status");
    let composer = h.bounds("chat-composer");
    assert!(status.is_contained_within(&composer), "the status line is the composer band's: status {status:?} composer {composer:?}");
    assert!(f32::from(status.size.height) <= 22., "the status line is one line: {status:?}");
    assert!(h.bounds_or_none("app-notice").is_none(), "no window-level notice strip is added when a turn fails:\n{}", h.text_snapshot());
    for b in h.text_bounds_all("writer lease") {
        assert!(b.is_contained_within(&rows) || b.is_contained_within(&composer), "every painted word of the error stays in the chat: {b:?}\n{}", h.text_snapshot());
        assert!(f32::from(b.size.width) < W - 100., "nothing paints the error as a full-window strip: {b:?}");
    }
    let summary = strings::tf("chat.failed_line", &[("error", lease)]);
    assert!(h.has_text(&summary), "it carries one line of the error:\n{}", h.text_snapshot());
    assert_eq!(colour_saying(&mut h, &summary), Some(bad), "in the bad colour");
    let dismiss = h.bounds("turn-error-dismiss");
    assert!(dismiss.is_contained_within(&status), "with a dismiss control: dismiss {dismiss:?} status {status:?}");

    h.click("turn-error-close-0");
    assert!(h.read(|s| s.state.chat("harbor").turn_error.is_none()), "Close clears the error");
    assert!(!h.has_text("writer lease") && !h.has_text(&summary), "Close removes the row and the status line:\n{}", h.text_snapshot());

    h.dispatch(Msg::TurnStarted("harbor".into()));
    h.dispatch(Msg::ChatEvent("harbor".into(), StreamEvent::Done(json!({"status": "error", "error": "agent: http error 502: Bad Gateway"}))));
    assert!(h.has_text("Bad Gateway") && h.bounds_or_none("turn-error-status").is_some(), "the next failure is shown the same way:\n{}", h.text_snapshot());
    h.click("turn-error-dismiss");
    assert!(!h.has_text("Bad Gateway") && h.read(|s| s.state.chat("harbor").turn_error.is_none()), "the status line's dismiss removes both:\n{}", h.text_snapshot());

    h.dispatch(Msg::TurnStarted("harbor".into()));
    h.dispatch(Msg::ChatEvent("harbor".into(), StreamEvent::Done(json!({"status": "error", "error": lease}))));
    assert!(h.has_text("writer lease"), "the failure is shown again:\n{}", h.text_snapshot());
    h.dispatch(Msg::TurnStarted("harbor".into()));
    assert!(!h.has_text("writer lease") && !h.has_text(&summary), "the next turn starts with no stale error:\n{}", h.text_snapshot());
    assert!(h.read(|s| s.state.chat("harbor").turn_error.is_none()));
}

#[gpui::test]
fn a_session_written_by_another_process_shows_the_row_not_a_strip(cx: &mut TestAppContext) {
    use sandbar_ui::model::StreamEvent;
    let mut h = Harness::open(cx, "turn-error-other-process", W, H);
    open_session(&mut h, "s-kelp");
    let lease = "harness: Failed to acquire writer lease for /Users/x/Library/Application Support/sandbar/sessions/chat/example/2026/12/261208-7wEn/transcript.jsonl: writer lease is already held by serve pid 4242";
    h.dispatch(Msg::TurnStarted("harbor".into()));
    h.dispatch(Msg::ChatEvent("harbor".into(), StreamEvent::Done(json!({"status": "error", "error": lease}))));
    let row = h.bounds("turn-error-0");
    let rows = h.bounds("chat-rows");
    let composer = h.bounds("chat-composer");
    assert!(row.is_contained_within(&rows), "another process's lease failure is a row in the chat: row {row:?} rows {rows:?}\n{}", h.text_snapshot());
    assert!(h.has_text(lease), "the row carries the whole path and message:\n{}", h.text_snapshot());
    let lease_bounds = h.text_bounds(lease).expect("the row paints the whole message");
    assert!(lease_bounds.is_contained_within(&row), "the row wraps instead of clipping mid-word: text {lease_bounds:?} row {row:?}");
    assert!(h.bounds_or_none("turn-error-status").is_some(), "the one-line summary is there too");
    assert!(h.bounds_or_none("app-notice").is_none(), "no white strip over the window's foot:\n{}", h.text_snapshot());
    for b in h.text_bounds_all("writer lease") {
        assert!(b.is_contained_within(&rows) || b.is_contained_within(&composer), "every painted word of the failure is inside the chat: {b:?}\n{}", h.text_snapshot());
        assert!(f32::from(b.size.width) < W - 100., "no full-width strip carries the failure: {b:?}");
    }
    h.click("turn-error-close-0");
    assert!(!h.has_text("writer lease") && h.read(|s| s.state.chat("harbor").turn_error.is_none()), "Close removes the row and the summary:\n{}", h.text_snapshot());
    h.dispatch(Msg::TurnStarted("harbor".into()));
    assert!(!h.has_text("writer lease"), "the next turn starts clean:\n{}", h.text_snapshot());
}

#[gpui::test]
fn a_failed_turn_keeps_its_error_row_under_it_when_a_steered_message_trails_it(cx: &mut TestAppContext) {
    use sandbar_ui::model::StreamEvent;
    let mut h = Harness::open(cx, "turn-error-steer", W, H);
    h.fake.set_steering("s-kelp", true);
    open_session(&mut h, "s-kelp");
    let lease = "harness: writer lease is already held for /Users/x/Library/Application Support/sandbar/sessions/chat/sandbar/2026/12/261205-5EgR/transcript.jsonl";
    h.dispatch(Msg::TurnStarted("harbor".into()));
    h.dispatch(Msg::ChatEvent("harbor".into(), StreamEvent::Text("reading the transcript".into())));
    h.click("chat-box");
    h.type_text("one more thing");
    h.keys("enter");
    assert_eq!(h.fake.sent_texts(), vec!["one more thing".to_owned()], "the message steers into the running turn");
    assert!(h.read(|s| s.state.chat("harbor").queue.is_empty() && s.state.chat("harbor").queue_in_flight.is_none()), "which takes it at once: nothing waits in the tray");
    assert!(h.read(|s| s.state.chat("harbor").items.iter().any(|i| matches!(i, sandbar_ui::state::ChatItem::User { text, steered: true, .. } if text == "one more thing"))), "it stands in the transcript as the person's steered message:\n{}", h.text_snapshot());
    h.dispatch(Msg::ChatEvent("harbor".into(), StreamEvent::Steered("one more thing".into())));
    h.dispatch(Msg::ChatEvent("harbor".into(), StreamEvent::Done(json!({"status": "error", "error": lease}))));
    assert_eq!(h.read(|s| s.state.chat("harbor").items.len()), 2, "the failed turn and the steered message standing after it");
    let row = h.bounds("turn-error-0");
    let turn = h.bounds("assistant-msg-0");
    assert!(row.is_contained_within(&turn), "the error row is drawn under the turn that failed, though the steered message is the last item: row {row:?} turn {turn:?}\n{}", h.text_snapshot());
    assert!(row.top() >= turn.top() && row.bottom() <= turn.bottom() + px(1.), "under the turn, not elsewhere: row {row:?} turn {turn:?}");
    assert!(h.has_text(lease), "the row carries the message whole:\n{}", h.text_snapshot());
    let bad = h.read(|s| s.theme.bad);
    assert_eq!(colour_saying(&mut h, "writer lease is already held for"), Some(bad), "the message wears the theme's bad colour");
    let status = h.bounds("turn-error-status");
    let composer = h.bounds("chat-composer");
    assert!(status.is_contained_within(&composer), "the status line is the composer band's: status {status:?} composer {composer:?}");
    h.click("turn-error-close-0");
    assert!(h.read(|s| s.state.chat("harbor").turn_error.is_none()) && !h.has_text("writer lease"), "Close removes the row and the status line:\n{}", h.text_snapshot());
    h.dispatch(Msg::TurnStarted("harbor".into()));
    assert!(!h.has_text("writer lease"), "the next turn starts with no stale error:\n{}", h.text_snapshot());
}

#[gpui::test]
fn another_session_on_screen_leaves_no_error_on_the_status_line(cx: &mut TestAppContext) {
    use sandbar_ui::model::StreamEvent;
    let mut h = Harness::open(cx, "turn-error-switch", W, H);
    open_session(&mut h, "s-kelp");
    let lease = "harness: writer lease is already held for /Users/x/Library/Application Support/sandbar/sessions/chat/sandbar/2026/12/261205-5EgR/transcript.jsonl";
    h.dispatch(Msg::TurnStarted("harbor".into()));
    h.dispatch(Msg::ChatEvent("harbor".into(), StreamEvent::Done(json!({"status": "error", "error": lease}))));
    let summary = strings::tf("chat.failed_line", &[("error", lease)]);
    assert!(h.has_text(&summary), "the failure is on the status line:\n{}", h.text_snapshot());
    open_session(&mut h, "s-orca");
    assert!(h.read(|s| s.state.chat("harbor").turn_error.is_none()), "the error belonged to the session that left the screen");
    assert!(!h.has_text(&summary) && !h.has_text("writer lease"), "no line of the old error stands over another session's composer:\n{}", h.text_snapshot());
    open_session(&mut h, "s-kelp");
    assert!(!h.has_text(&summary) && !h.has_text("writer lease"), "coming back to the session shows the transcript, not the error it once carried:\n{}", h.text_snapshot());
}

#[gpui::test]
fn a_refused_session_change_is_the_chats_error_row_and_not_a_window_strip(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "session-change-refused", W, H);
    open_session(&mut h, "s-kelp");
    let lease = "cannot open transcript /Users/x/Library/Application Support/sandbar/sessions/chat/sandbar/2026/12/261205-5EgR/transcript.jsonl: Failed to acquire writer lease for /Users/x/Library/Application Support/sandbar/sessions/chat/sandbar/2026/12/261205-5EgR/transcript.jsonl: writer lease is already held";
    h.dispatch(Msg::ModelSet("s-kelp".into(), Err(sandbar_ui::api::ApiError::Refused { status: 500, code: "store".into(), message: lease.into() })));
    let n = h.read(|s| s.state.chat("harbor").items.len());
    let row = h.bounds(&format!("turn-error-{n}"));
    let rows = h.bounds("chat-rows");
    let composer = h.bounds("chat-composer");
    let bad = h.read(|s| s.theme.bad);
    assert!(row.is_contained_within(&rows), "a refused model change is a row in the chat's own list: row {row:?} rows {rows:?}\n{}", h.text_snapshot());
    assert!(h.has_text(lease), "the row carries the message whole:\n{}", h.text_snapshot());
    let painted = h.text_bounds(lease).expect("the row paints the whole message");
    assert!(painted.is_contained_within(&row), "the row wraps the message; it is not clipped mid-word: text {painted:?} row {row:?}");
    assert_eq!(colour_saying(&mut h, "writer lease is already held"), Some(bad), "the message wears the theme's bad colour");
    let close = h.bounds(&format!("turn-error-close-{n}"));
    assert!(close.is_contained_within(&row), "the Close control is in the row: close {close:?} row {row:?}");
    let status = h.bounds("turn-error-status");
    assert!(status.is_contained_within(&composer), "the one-line summary is the composer band's: status {status:?} composer {composer:?}");
    let summary = strings::tf("chat.failed_line", &[("error", lease)]);
    assert!(h.has_text(&summary), "it carries one line of the error:\n{}", h.text_snapshot());
    assert!(h.bounds_or_none("app-notice").is_none(), "no window-level strip carries the refusal:\n{}", h.text_snapshot());
    for b in h.text_bounds_all("writer lease") {
        assert!(b.is_contained_within(&rows) || b.is_contained_within(&composer), "every painted word of the failure is inside the chat: {b:?}\n{}", h.text_snapshot());
        assert!(f32::from(b.size.width) < W - 100., "nothing paints the failure as a full-window strip: {b:?}");
    }
    h.click(&format!("turn-error-close-{n}"));
    assert!(!h.has_text("writer lease") && !h.has_text(&summary) && h.read(|s| s.state.chat("harbor").turn_error.is_none()), "Close removes the row and the summary:\n{}", h.text_snapshot());
    h.dispatch(Msg::ModelSet("s-kelp".into(), Err(sandbar_ui::api::ApiError::Unreachable("the server stopped answering".into()))));
    assert!(h.has_text("the server stopped answering"), "the next refusal is shown the same way:\n{}", h.text_snapshot());
    h.dispatch(Msg::TurnStarted("harbor".into()));
    assert!(!h.has_text("the server stopped answering"), "the next turn starts clean:\n{}", h.text_snapshot());
    open_session(&mut h, "s-orca");
    h.dispatch(Msg::ModelSet("s-orca".into(), Err(sandbar_ui::api::ApiError::Unreachable("the transcript is busy".into()))));
    let turns = h.read(|s| s.state.chat("harbor").items.len());
    let rows = h.bounds("chat-rows");
    let foot = h.bounds(&format!("turn-error-{turns}"));
    let last_turn = h.bounds(&format!("assistant-msg-{}", turns - 1));
    assert!(turns > 0 && foot.is_contained_within(&rows), "with turns of its own the session's failure is still a row in the chat's list: foot {foot:?} rows {rows:?}\n{}", h.text_snapshot());
    assert!(foot.top() >= last_turn.bottom() - px(1.), "the row stands at the foot of the conversation, under the last turn: foot {foot:?} turn {last_turn:?}");
}

#[gpui::test]
fn the_window_notice_is_a_themed_bounded_card_with_its_close_control(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "window-notice", W, H);
    open_session(&mut h, "s-kelp");
    let trouble = "cannot write the task: Failed to acquire writer lease for /Users/x/Library/Application Support/sandbar/sessions/chat/sandbar/2026/12/261205-5EgR/transcript.jsonl: writer lease is already held";
    h.dispatch(Msg::ProjectRemoved("harbor".into(), Err(sandbar_ui::api::ApiError::Unreachable(trouble.into()))));
    let card = h.bounds("app-notice");
    let (text_colour, bg) = h.read(|s| (s.theme.text, s.theme.bg));
    assert!(f32::from(card.size.width) <= 720. && f32::from(card.size.width) < W - 100., "the notice is a card, not a full-width strip: {card:?}");
    assert!(card.bottom() <= px(H) && card.top() >= px(H / 2.), "it sits at the foot of the window and is on screen: {card:?}");
    assert!(h.has_text(trouble), "the notice carries the whole message:\n{}", h.text_snapshot());
    let painted = h.text_bounds(trouble).expect("the notice paints the whole message");
    assert!(painted.is_contained_within(&card), "the notice wraps the message instead of clipping it: text {painted:?} card {card:?}");
    assert_eq!(colour_saying(&mut h, "writer lease is already held"), Some(text_colour), "the words wear the theme's text colour over the theme's panel");
    assert_ne!(text_colour, bg, "not the background colour of the strip it used to be");
    let dismiss = h.bounds("notice-dismiss");
    assert!(dismiss.is_contained_within(&card), "the Dismiss control is inside the card, not past the window's edge: dismiss {dismiss:?} card {card:?}");
    h.click("notice-dismiss");
    assert!(h.read(|s| s.state.notice.is_none()) && !h.has_text(trouble) && !h.has_text(strings::t("notice.dismiss")), "Dismiss takes it away:\n{}", h.text_snapshot());
    h.dispatch(Msg::ProjectRemoved("harbor".into(), Err(sandbar_ui::api::ApiError::Unreachable("x".into()))));
    let short = h.bounds("app-notice");
    assert!(f32::from(short.size.width) < 400., "a short notice keeps a short card: {short:?}");
}

#[gpui::test]
fn a_dropped_stream_says_the_turn_still_runs_without_the_red_error_box(cx: &mut TestAppContext) {
    use sandbar_ui::model::StreamEvent;
    let mut h = Harness::open(cx, "turn-stream-dropped", W, H);
    open_session(&mut h, "s-kelp");
    h.fake.set_session_busy("s-kelp", true);
    h.dispatch(Msg::TurnStarted("harbor".into()));
    h.dispatch(Msg::ChatEvent("harbor".into(), StreamEvent::Opened));
    h.dispatch(Msg::ChatEvent("harbor".into(), StreamEvent::Text("reading the logs".into())));
    h.dispatch(Msg::StreamFailed("harbor".into(), sandbar_ui::api::ApiError::Unreachable("timeout: global".into())));

    assert!(h.read(|s| s.state.chat("harbor").turn_error.is_none() && s.state.chat("harbor").stream_dropped && s.state.chat("harbor").streaming));
    assert!(h.has_text(strings::t("chat.stream_dropped")), "the muted line says the stream dropped and the turn still runs:\n{}", h.text_snapshot());
    assert!(!h.has_text(strings::t("chat.failed")), "no Something went wrong line:\n{}", h.text_snapshot());
    assert!(h.bounds_or_none("turn-error-status").is_none());
    assert!(h.bounds_or_none("turn-error-0").is_none());
    let note = h.bounds("turn-stream-dropped");
    let composer = h.bounds("chat-composer");
    assert!(note.is_contained_within(&composer), "the line is in the composer band: note {note:?} composer {composer:?}");
    assert!(note.size.height <= px(22.), "a single line: {note:?}");
    let muted = h.read(|s| s.theme.muted);
    assert_eq!(colour_saying(&mut h, "The stream dropped"), Some(muted), "the line wears the theme's muted colour, not bad");

    h.fake.set_session_busy("s-kelp", false);
    h.tick();
    h.dispatch(Msg::Noop);
    assert!(h.read(|s| !s.state.chat("harbor").stream_dropped && !s.state.chat("harbor").streaming && s.state.chat("harbor").turn_error.is_none()));
    assert!(!h.has_text(strings::t("chat.stream_dropped")), "once the turn ends the note goes and the final transcript stands");
}
