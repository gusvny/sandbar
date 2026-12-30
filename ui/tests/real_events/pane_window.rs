#[gpui::test]
fn a_head_taller_than_the_viewport_leaves_no_row_in_view_unbuilt(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "pane-window", 1440., 700.);
    let mut messages = Vec::new();
    for i in 0..16 {
        messages.push(json!({"id": i as i64 + 1, "at": "2026-01-02T08:01:00Z", "role": "system", "text": format!("▶ 261212-task{i} starts after waiting for a slot: 4 of Otter's tasks were running (at most 4 at once)")}));
    }
    for i in 0..60 {
        let id = 17 + i as i64;
        if i % 2 == 0 {
            messages.push(user_message(id, &format!("Question {i}")));
        } else {
            messages.push(assistant_message(id, &format!("Answer {i}")));
        }
    }
    h.fake.set_messages("s-manta", messages);
    h.dispatch(Msg::PickSession("harbor".into(), "s-manta".into()));
    let list = h.bounds("chat-list");
    let head = h.bounds("chat-head");
    let viewport = f32::from(list.size.height);
    let head = f32::from(head.size.height);
    assert!(head > viewport, "the head, with its notices, is taller than the list's viewport: {head} against {viewport}");
    h.wheel_up(list.center(), 4, 10.0);
    h.draw();
    assert!(!h.read(|s| s.chat_follow.following), "the reader scrolled up into the conversation and lets go of the foot");
    let list = h.bounds("chat-list");
    let head = f32::from(h.bounds("chat-head").size.height);
    let (laid, offset) = h.read(|s| (s.chat_laid.clone(), -f32::from(s.chat_scroll.offset().y)));
    let rows_top = offset - 40. - head;
    let shown: Vec<usize> = (0..laid.len()).filter(|i| laid.offset(*i) >= rows_top - 1. && laid.offset(*i) + laid.height(*i) <= rows_top + viewport + 1.).collect();
    assert!(shown.len() >= 3, "the viewport shows a few whole rows: {shown:?} (offset {offset}, head {head}, rows from {rows_top})");
    for i in &shown {
        let marker = if i % 2 == 0 { format!("Question {i}") } else { format!("Answer {i}") };
        assert!(text_in(&mut h, list, &marker).is_some(), "row {i} is in view and is built ({marker} is painted inside the list);\n{}", h.text_snapshot());
    }
}
