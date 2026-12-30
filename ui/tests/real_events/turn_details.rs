fn meter_message(id: i64, text: &str, usage: serde_json::Value, meter_turn: i64, meter_line: &str, calls: Vec<serde_json::Value>) -> serde_json::Value {
    json!({
        "id": id, "at": "2026-01-02T08:01:00Z", "role": "assistant", "text": text,
        "status": "done", "usage": usage, "turns": 1,
        "meter": {"turn": meter_turn, "line": meter_line},
        "tool_calls": calls,
    })
}

fn opened_call(id: &str, title: &str) -> serde_json::Value {
    json!({"id": id, "name": "open_task", "arguments": {"title": title}, "result": json!({"id": format!("task-{id}"), "title": title}).to_string(), "is_error": false})
}

#[gpui::test]
fn the_details_row_is_one_line_for_any_meter_and_opens_and_folds(cx: &mut TestAppContext) {
    use sandbar_ui::ui::chat::{DETAIL_BODY_MAX, DETAIL_LINE_H};
    let long = "turn 161 · this turn 819.8k in (817.2k cached) · 1.5k out · context 100k of a 150k window · session 819.8k in (817.2k cached) · 1.5k out · 13 s";
    let short = "turn 2 · this turn 10 in · 5 out · 1 s";
    let mut h = Harness::open(cx, "details-fold", W, H);
    h.fake.set_messages("s-manta", vec![
        meter_message(1, "Long.", json!({"input": 819_800, "output": 1_500, "cached": 817_200}), 161, long, vec![]),
        meter_message(2, "Short.", json!({"input": 10, "output": 5, "cached": 0}), 2, short, vec![]),
    ]);
    h.dispatch(Msg::PickSession("harbor".into(), "s-manta".into()));

    let first = h.bounds("usage-0");
    let second = h.bounds("usage-1");
    assert_eq!(first.size.height, px(DETAIL_LINE_H), "the folded row is one line");
    assert_eq!(second.size.height, first.size.height, "a short and a long meter line fold to the same height");
    assert!(h.has_text("819.8k in (817.2k cached)"), "the summary carries the tokens:\n{}", h.text_snapshot());
    assert!(h.has_text("turn 161"), "…and the turn:\n{}", h.text_snapshot());
    assert!(!h.has_text("context 100k of a 150k window"), "the full meter sentence is folded away:\n{}", h.text_snapshot());

    h.click("usage-0");
    assert!(h.has_text("context 100k of a 150k window"), "the click opens the full meter sentence:\n{}", h.text_snapshot());
    let open = h.bounds("usage-0");
    assert!(open.size.height > first.size.height, "the open block is taller: {first:?} -> {open:?}");
    assert!(open.size.height <= px(DETAIL_LINE_H + DETAIL_BODY_MAX + 8.), "its height is capped: {open:?}");
    h.pump();
    assert!(h.has_text("context 100k of a 150k window"), "a re-render keeps it open:\n{}", h.text_snapshot());

    h.click("usage-0");
    assert!(!h.has_text("context 100k of a 150k window"), "a second click folds it:\n{}", h.text_snapshot());
    assert_eq!(h.bounds("usage-0").size.height, px(DETAIL_LINE_H), "back to the one line");

    h.click("usage-0");
    h.dispatch(Msg::PickSession("harbor".into(), "s-orca".into()));
    h.dispatch(Msg::PickSession("harbor".into(), "s-manta".into()));
    assert!(h.has_text("context 100k of a 150k window"), "the open choice came back with the session:\n{}", h.text_snapshot());
}

#[gpui::test]
fn a_live_turn_reserves_the_details_line_and_keeps_it_at_the_end(cx: &mut TestAppContext) {
    use sandbar_ui::ui::chat::DETAIL_LINE_H;
    let mut h = Harness::open(cx, "details-live", W, H);
    h.dispatch(Msg::PickSession("harbor".into(), "s-manta".into()));
    let n = h.read(|s| s.state.chat("harbor").items.len());
    h.dispatch(Msg::TurnStarted("harbor".into()));
    let id = format!("usage-{n}");
    assert_eq!(h.bounds(&id).size.height, px(DETAIL_LINE_H), "the folded line is there from the first frame");
    assert!(h.has_text("0 tools") && h.has_text("turn 1"), "it says what the turn has so far:\n{}", h.text_snapshot());
    h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Text("An answer.".into())));
    assert_eq!(h.bounds(&id).size.height, px(DETAIL_LINE_H), "streaming does not change its height");
    h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Done(json!({"status": "done", "usage": {"input": 1200, "output": 56, "cached": 0}, "turns": 1, "meter": {"turn": 1, "line": "turn 1 · this turn 1.2k in · 56 out · 1 s"}}))));
    assert_eq!(h.bounds(&id).size.height, px(DETAIL_LINE_H), "the completed row is still the same one line");
    assert!(h.has_text("1.2k in") && h.has_text("turn 1"), "it now carries the meter's summary:\n{}", h.text_snapshot());
    assert!(!h.has_text("this turn 1.2k"), "the full sentence stays folded:\n{}", h.text_snapshot());
}

#[gpui::test]
fn clicking_details_or_steps_keeps_the_top_of_the_viewport(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "details-pin", W, H);
    let mut messages: Vec<_> = (1..=16).map(|i| user_message(i, &format!("Filler message {i}"))).collect();
    let calls = vec![opened_call("c1", "First"), opened_call("c2", "Second")];
    messages.push(meter_message(17, "Both opened.", json!({"input": 1200, "output": 56, "cached": 0}), 7, "turn 7 · this turn 1.2k in · 56 out · 1 s", calls));
    open_manta(&mut h, messages);
    assert!(h.read(|s| s.chat_follow.following), "the transcript opens at its end");

    let (row, before) = readers_row(&mut h);
    let steps = h.text_bounds("2 steps").expect("the settled trace folds into one row").center();
    h.click_at(steps);
    let (row_after, after) = readers_row(&mut h);
    assert_eq!(row_after, row, "opening the steps does not move the top row");
    assert!((after - before).abs() <= 2., "…or its place in the viewport: {before} -> {after}");

    let steps = h.text_bounds("2 steps").expect("the folded row stays");
    h.click_at(steps.center());
    let (row_after, after) = readers_row(&mut h);
    assert_eq!(row_after, row, "folding the steps back does not move the top row");
    assert!((after - before).abs() <= 2., "…or its place: {before} -> {after}");

    let (row, before) = readers_row(&mut h);
    h.click("usage-16");
    let (row_after, after) = readers_row(&mut h);
    assert_eq!(row_after, row, "opening the Details line does not move the top row");
    assert!((after - before).abs() <= 2., "…or its place: {before} -> {after}");
    h.click("usage-16");
    let (row_after, after) = readers_row(&mut h);
    assert_eq!(row_after, row, "folding it again does not move the top row");
    assert!((after - before).abs() <= 2., "…or its place: {before} -> {after}");
}

#[gpui::test]
fn a_finished_turn_keeps_the_readers_place_while_its_steps_fold(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "details-end-anchor", W, H);
    let messages: Vec<_> = (1..=30).map(|i| user_message(i, &format!("Filler message {i}"))).collect();
    open_manta(&mut h, messages);
    let n = h.read(|s| s.state.chat("harbor").items.len());
    h.dispatch(Msg::TurnStarted("harbor".into()));
    h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Text("Both open.".into())));
    for (id, title) in [("c1", "First"), ("c2", "Second")] {
        let result = json!({"id": format!("task-{id}"), "title": title}).to_string();
        h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Tool { phase: "start".into(), name: "open_task".into(), summary: title.into(), description: None, arguments: None }));
        h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Tool { phase: "end".into(), name: "open_task".into(), summary: result, description: None, arguments: None }));
    }
    let list = h.bounds("chat-list");
    h.wheel_up(list.center(), 3, 10.0);
    assert!(!h.read(|s| s.chat_follow.following), "the reader left the bottom");
    let before = h.bounds(&format!("assistant-msg-{n}")).top() - list.top();
    h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Done(json!({"status": "done", "usage": {"input": 1200, "output": 56, "cached": 0}, "turns": 1, "meter": {"turn": 3, "line": "turn 3 · this turn 1.2k in · 56 out · 1 s"}}))));
    let list = h.bounds("chat-list");
    let after = h.bounds(&format!("assistant-msg-{n}")).top() - list.top();
    assert!((after - before).abs() <= px(2.), "the streaming message's own top did not jump: {before} -> {after}");
    assert!(h.has_text("2 steps"), "the finished trace folded into its one row:\n{}", h.text_snapshot());
    assert_eq!(h.bounds(&format!("usage-{n}")).size.height, px(sandbar_ui::ui::chat::DETAIL_LINE_H), "the details row is still one line");
}

#[gpui::test]
fn a_turn_without_steps_finishes_exactly_where_it_was_streaming(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "details-still", W, H);
    let messages: Vec<_> = (1..=12).map(|i| user_message(i, &format!("Filler message {i}"))).collect();
    open_manta(&mut h, messages);
    h.dispatch(Msg::TurnStarted("harbor".into()));
    h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Text("One answer, and not one step.".into())));
    assert!(h.read(|s| s.chat_follow.following), "the turn opened at the end of the transcript");
    let n = h.read(|s| s.state.chat("harbor").items.len()) - 1;
    let place = |h: &mut Harness| {
        let rows = h.read(|s| { let t = s.open_heights(); let t = t.borrow(); (0..=n).map(|i| t.offset(i)).collect::<Vec<_>>() });
        let msg = h.bounds(&format!("assistant-msg-{n}"));
        let details = h.bounds(&format!("usage-{n}"));
        let words = h.text_bounds("One answer").expect("the reply is drawn");
        (rows, msg.size, details.size, words.top() - msg.top(), words.size)
    };
    assert!(!h.has_text("2 steps") && !h.has_text("1 step") && !h.has_text("calls so far"), "the turn streams no trace to fold:\n{}", h.text_snapshot());
    let before = place(&mut h);
    h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Done(json!({"status": "done", "usage": {"input": 1200, "output": 56, "cached": 0}, "turns": 1, "meter": {"turn": 1, "line": "turn 1 · this turn 1.2k in · 56 out · 3 calls · 1 s"}}))));
    let after = place(&mut h);
    assert_eq!(before, after, "a turn with no trace to fold ends where it streamed: every row's place in the transcript, the message's height, its details line and its words are the ones the streaming frame had");
    assert!(h.has_text("1.2k in"), "the details line now carries the meter's summary:\n{}", h.text_snapshot());
    assert!(!h.has_text("3 calls"), "…in one line, not the meter sentence:\n{}", h.text_snapshot());
}

#[gpui::test]
fn the_tail_follows_at_the_bottom_and_lets_go_when_the_reader_scrolls_up(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "details-tail", W, H);
    let messages: Vec<_> = (1..=24).map(|i| user_message(i, &format!("Filler message {i}"))).collect();
    open_manta(&mut h, messages);
    h.dispatch(Msg::TurnStarted("harbor".into()));
    for i in 0..12 {
        h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Text(format!("Line {i} of an answer still coming.\n"))));
    }
    let list = h.bounds("chat-list");
    let newest = h.text_bounds("Line 11 of an answer still coming.").expect("the newest line is on screen");
    assert!(newest.top() >= list.top() && newest.bottom() <= list.bottom() + px(1.), "the tail followed the turn to the bottom: text {newest:?} list {list:?}");
    assert!(h.read(|s| s.chat_follow.following), "following while the reader is at the bottom");
    h.wheel_up(list.center(), 2, 10.0);
    assert!(!h.read(|s| s.chat_follow.following), "a scroll up lets go of the tail");
    let (row, into) = readers_row(&mut h);
    for i in 12..18 {
        h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Text(format!("Line {i} of an answer still coming.\n"))));
    }
    let (row_after, into_after) = readers_row(&mut h);
    assert_eq!(row_after, row, "the row the reader is on stays at the top of the viewport");
    assert!((into_after - into).abs() <= 2., "…where they had it: {into} -> {into_after}");
    assert!(!h.read(|s| s.chat_follow.following) && h.read(|s| s.chat_follow.unseen), "the new words are unseen and never pull the reader to the end");
}

#[gpui::test]
fn a_turn_that_ends_while_the_reader_watches_the_tail_keeps_the_readers_place(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "details-bottom-end", W, H);
    let messages: Vec<_> = (1..=24).map(|i| user_message(i, &format!("Filler message {i}"))).collect();
    open_manta(&mut h, messages);
    h.dispatch(Msg::TurnStarted("harbor".into()));
    for (id, title) in [("c1", "First"), ("c2", "Second"), ("c3", "Third")] {
        let result = json!({"id": format!("task-{id}"), "title": title}).to_string();
        h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Tool { phase: "start".into(), name: "open_task".into(), summary: title.into(), description: None, arguments: None }));
        h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Tool { phase: "end".into(), name: "open_task".into(), summary: result, description: None, arguments: None }));
    }
    h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Text("The last words.".into())));
    assert!(h.read(|s| s.chat_follow.following), "the reader is at the bottom, watching the turn stream");
    let n = h.read(|s| s.state.chat("harbor").items.len()) - 1;
    let place = |h: &mut Harness| {
        let list = h.bounds("chat-list");
        let words = h.text_bounds("The last words.").expect("the reply is drawn");
        let details = h.bounds(&format!("usage-{n}"));
        let msg = f32::from(h.bounds(&format!("assistant-msg-{n}")).top() - list.top());
        let on_screen = words.top() >= list.top() && words.bottom() <= list.bottom() + px(1.) && details.bottom() <= list.bottom() + px(1.);
        let (row, into) = readers_row(h);
        (msg, details.size.height, row, into, on_screen)
    };
    let (msg, height, row, into, on_screen) = place(&mut h);
    assert!(on_screen, "the reply's last words and its details line are on screen while it streams");
    h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Done(json!({"status": "done", "usage": {"input": 1200, "output": 56, "cached": 0}, "turns": 1, "meter": {"turn": 1, "line": "turn 1 · this turn 1.2k in · 56 out · 3 Tool · 1 s"}}))));
    let (msg_after, height_after, row_after, into_after, on_screen_after) = place(&mut h);
    assert_eq!(row_after, row, "the topmost visible row at the end of the turn is the one the streaming frame had: row {row} -> {row_after}\n{}", h.text_snapshot());
    assert!((into_after - into).abs() <= 2., "…at the same place in the viewport: {into} -> {into_after}");
    assert!((msg_after - msg).abs() <= 2., "the streaming message's own first line did not jump: {msg} -> {msg_after}");
    assert_eq!(height_after, height, "and the details line they sit over kept its one height: {height:?} -> {height_after:?}");
    assert_eq!(height_after, px(sandbar_ui::ui::chat::DETAIL_LINE_H), "which is the folded line");
    assert!(on_screen_after, "the tail is still on screen after the turn ends");
    assert!(h.read(|s| s.chat_follow.following), "the tail is still the reader's");
    assert!(h.has_text("1.2k in") && h.has_text("3 tools"), "the details line now says what the turn used:\n{}", h.text_snapshot());
    assert!(!h.has_text("this turn 1.2k in"), "…in one line, not the meter sentence:\n{}", h.text_snapshot());
}

#[gpui::test]
fn a_status_line_appearing_leaves_the_readers_row_where_it_was(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "details-status", W, H);
    let messages: Vec<_> = (1..=24).map(|i| user_message(i, &format!("Filler message {i}"))).collect();
    open_manta(&mut h, messages);
    let list = h.bounds("chat-list");
    h.wheel_up(list.center(), 2, 10.0);
    assert!(!h.read(|s| s.chat_follow.following), "the reader left the bottom");
    let (row, into) = readers_row(&mut h);
    h.dispatch(Msg::TurnStarted("harbor".into()));
    h.pump();
    let after = h.bounds("chat-list");
    assert!(after.size.height < list.size.height - px(4.), "the status line took a line of the transcript's viewport: {list:?} -> {after:?}");
    let (row_after, into_after) = readers_row(&mut h);
    assert_eq!(row_after, row, "the shorter viewport does not move the top row");
    assert!((into_after - into).abs() <= 2., "…nor its place in it: {into} -> {into_after}");
}

#[gpui::test]
fn a_turn_with_nothing_to_say_draws_no_details_row(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "details-none", W, H);
    h.fake.set_messages("s-manta", vec![json!({"id": 1, "at": "2026-01-02T08:01:00Z", "role": "assistant", "text": "A plain answer."})]);
    h.dispatch(Msg::PickSession("harbor".into(), "s-manta".into()));
    assert!(h.has_text("A plain answer."), "the reply is drawn:\n{}", h.text_snapshot());
    assert!(h.bounds_or_none("usage-0").is_none(), "no details row without usage, status or meter:\n{}", h.text_snapshot());
    assert!(!h.has_text("tools · turn"), "…and no empty summary:\n{}", h.text_snapshot());
}
