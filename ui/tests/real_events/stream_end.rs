fn streamed_turn(h: &mut Harness, text: &str) {
    h.dispatch(Msg::TurnStarted("harbor".into()));
    h.send(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Tool { phase: "start".into(), name: "read".into(), summary: "one.rs".into(), description: None, arguments: None }));
    h.send(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Tool { phase: "end".into(), name: "read".into(), summary: "120 lines".into(), description: None, arguments: None }));
    h.send(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Text("Between the two tools, a line of prose.".into())));
    h.send(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Tool { phase: "start".into(), name: "edit".into(), summary: "two.rs".into(), description: None, arguments: None }));
    h.send(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Tool { phase: "end".into(), name: "edit".into(), summary: "+3 -1".into(), description: None, arguments: None }));
    h.send(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Text(text.to_owned())));
    h.pump();
}

fn end_turn(h: &mut Harness) {
    h.send(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Done(json!({"status": "done", "usage": {"input": 10, "output": 5, "cached": 0}}))));
    h.drain();
}

fn screen(h: &mut Harness, needle: &str) -> f32 {
    let list = h.bounds("chat-list");
    let found = h.text_bounds(needle).unwrap_or_else(|| panic!("{needle} is on screen:\n{}", h.text_snapshot()));
    f32::from(found.top()) - f32::from(list.top())
}

fn assert_settled(h: &mut Harness, needle: &str, expected: f32, where_: &str) {
    for k in 0..6 {
        h.draw();
        let at = screen(h, needle);
        assert!((at - expected).abs() <= 0.5, "{where_}, frame {k} after the end: {needle} moved from {expected} to {at}");
    }
    for _ in 0..2 {
        h.tick();
        let at = screen(h, needle);
        assert!((at - expected).abs() <= 0.5, "{where_}, after a refresh: {needle} moved from {expected} to {at}");
    }
    let (asked, drawn) = h.read(|s| (s.frame_requests.get(), s.frames_drawn.get()));
    for _ in 0..3 {
        h.pump();
    }
    let (asked_after, drawn_after) = h.read(|s| (s.frame_requests.get(), s.frames_drawn.get()));
    assert!(drawn_after - drawn <= 6, "{where_}: nothing asks for frame after frame once the reply has ended: {} frames drawn for three settles", drawn_after - drawn);
    assert_eq!(asked_after, asked, "{where_}: no frame is asked for once the reply has ended");
}

#[gpui::test]
fn a_reply_that_ends_does_not_move_the_text_on_screen(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "stream-end-still", W, H);
    a_long_transcript(&mut h, 24);
    streamed_turn(&mut h, &a_long_reply(99));
    let live = h.read(|s| s.open_heights().borrow().len() - 1);
    assert!(h.read(|s| s.chat_follow.following), "the reader is at the end, following the reply");
    let before = screen(&mut h, "Answer 21");
    let height_before = h.read(|s| s.open_heights().borrow().height(live));

    end_turn(&mut h);

    let height_after = h.read(|s| s.open_heights().borrow().height(live));
    assert!(height_before - height_after >= 8., "the reply's steps folded when it ended, so its row changed height: {height_before} -> {height_after}");
    assert!(h.read(|s| s.chat_follow.following), "the reader still follows the end");
    assert_settled(&mut h, "Answer 21", before, "a reply that ends");
}

#[gpui::test]
fn a_reply_that_ends_after_a_resize_does_not_move_the_text_on_screen(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "stream-end-resize", W, H);
    a_long_transcript(&mut h, 24);
    streamed_turn(&mut h, &a_long_reply(99));
    h.resize(1500., 800.);
    let live = h.read(|s| s.open_heights().borrow().len() - 1);
    let before = screen(&mut h, "Answer 21");
    let height_before = h.read(|s| s.open_heights().borrow().height(live));

    end_turn(&mut h);

    let height_after = h.read(|s| s.open_heights().borrow().height(live));
    assert!(height_before - height_after >= 8., "after the resize the reply's steps still folded when it ended: {height_before} -> {height_after}");
    assert_settled(&mut h, "Answer 21", before, "a reply that ends after a resize");
}

#[gpui::test]
fn a_reply_that_ends_over_an_older_page_does_not_move_the_text_on_screen(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "stream-end-older", W, H);
    let mut messages = Vec::new();
    for i in 0..300 {
        if i % 2 == 0 {
            messages.push(user_message(i as i64 + 1, &format!("Question {i}")));
        } else {
            messages.push(assistant_message(i as i64 + 1, &a_long_reply(i as u32)));
        }
    }
    h.fake.set_messages("s-manta", messages);
    h.dispatch(Msg::PickSession("harbor".into(), "s-manta".into()));
    assert!(h.read(|s| s.state.chat("harbor").older_count) > 0, "the tail is one page; older ones are not loaded yet");
    streamed_turn(&mut h, &a_long_reply(99));
    let list = h.bounds("chat-list");
    h.read(|s| s.chat_scroll.set_offset(point(px(0.), px(0.))));
    h.pump();
    h.wheel_up(list.center(), 1, 1.0);
    assert_eq!(h.read(|s| s.state.chat("harbor").older_count), 0, "the wheel at the top loaded the older page: the whole session is held");
    let list = h.bounds("chat-list");
    h.wheel(list.center(), 400, 10.0);
    assert!(h.read(|s| s.chat_follow.following), "back at the end, following the reply: the held history starts at the session's first message");
    assert_eq!(h.read(|s| s.state.chat("harbor").history.first().map(|m| m.id)), Some(1), "both pages are held");
    let live = h.read(|s| s.open_heights().borrow().len() - 1);
    let before = screen(&mut h, "Question 298");
    let height_before = h.read(|s| s.open_heights().borrow().height(live));

    end_turn(&mut h);

    let height_after = h.read(|s| s.open_heights().borrow().height(live));
    assert!(height_before - height_after >= 8., "over an older page the reply's steps still folded when it ended: {height_before} -> {height_after}");
    assert_settled(&mut h, "Question 298", before, "a reply that ends over an older page");
}

