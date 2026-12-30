#[gpui::test]
fn each_session_keeps_its_own_reading_place(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "reader-place", W, H);
    let mut messages = Vec::new();
    for i in 1..=40 {
        messages.push(user_message(i, &format!("Filler message {i}")));
    }
    open_manta(&mut h, messages);
    assert!(h.read(|s| s.chat_follow.following), "Manta starts at its newest message");
    let list = h.bounds("chat-list");
    h.wheel_up(list.center(), 3, 10.0);
    let before = h.text_bounds("Filler message 20").unwrap_or_else(|| panic!("the middle row is on screen after scrolling:\n{}", h.text_snapshot()));
    assert!(!h.read(|s| s.state.chat("harbor").reader.map(|r| r.following).unwrap_or(true)), "the reader left the bottom: the session's own reading place says so");

    h.click("sidebar-row-s-kelp");
    assert_eq!(h.read(|s| s.state.chat("harbor").session_id.clone()), Some("s-kelp".to_owned()), "Kelp is open");
    assert!(!h.has_text("Filler message 20"), "Manta's transcript is not on screen:\n{}", h.text_snapshot());

    h.click("sidebar-row-s-manta");
    assert_eq!(h.read(|s| s.state.chat("harbor").session_id.clone()), Some("s-manta".to_owned()), "back on Manta");
    let after = h.text_bounds("Filler message 20").unwrap_or_else(|| panic!("the row the reader left is drawn again:\n{}", h.text_snapshot()));
    assert!((after.top() - before.top()).abs() <= px(3.), "the row is where the reader left it: before {before:?} after {after:?}");
}

#[gpui::test]
fn a_page_with_a_system_row_inserted_above_keeps_the_row_the_reader_looks_at(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "page-notice-anchor", W, H);
    let mut messages = Vec::new();
    for id in 1..=440 {
        if id % 97 == 0 {
            messages.push(json!({"id": id, "at": "2026-01-02T08:01:00Z", "role": "system", "text": format!("model changed at {id}")}));
        } else {
            messages.push(user_message(id, &format!("m{id}")));
        }
    }
    open_manta(&mut h, messages);
    assert_eq!(h.read(|s| s.state.chat("harbor").older_count), 240, "the tail is the newest bounded page");
    assert_eq!(h.read(|s| s.state.chat("harbor").notices.len()), 2, "the tail carries two system rows");
    h.read(|s| s.chat_scroll.set_offset(point(px(0.), px(0.))));
    h.pump();
    let before = h.text_bounds("m241").unwrap_or_else(|| panic!("the first row of the tail is on screen:\n{}", h.text_snapshot()));

    h.dispatch(Msg::LoadOlderChat("harbor".into()));

    assert_eq!(h.read(|s| (s.state.chat("harbor").older_count, s.state.chat("harbor").notices.len())), (40, 4), "the page arrived and its two system rows are notices above the rows now");
    let after = h.text_bounds("m241").unwrap_or_else(|| panic!("the row the reader looked at is still on screen:\n{}", h.text_snapshot()));
    let row_h = h.read(|s| s.open_heights().borrow().height((41..241).filter(|id| id % 97 != 0).count()));
    let delta = f32::from(after.top()) - f32::from(before.top());
    assert!(delta.abs() <= 2., "the row the reader looks at moved by {delta}px, a row is {row_h}px");
}

#[gpui::test]
fn the_last_page_that_removes_the_line_keeps_the_row_the_reader_looks_at(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "page-line-anchor", W, H);
    open_manta(&mut h, (1..=240).map(|id| user_message(id, &format!("m{id}"))).collect());
    assert_eq!(h.read(|s| s.state.chat("harbor").older_count), 40, "only the oldest page is left out");
    h.read(|s| s.chat_scroll.set_offset(point(px(0.), px(0.))));
    h.pump();
    let before = h.text_bounds("m41").unwrap_or_else(|| panic!("the first row of the tail is on screen:\n{}", h.text_snapshot()));

    h.dispatch(Msg::LoadOlderChat("harbor".into()));

    assert_eq!(h.read(|s| (s.state.chat("harbor").older_count, s.state.chat("harbor").older_line())), (0, None), "the last page arrived and took the quiet line with it");
    let after = h.text_bounds("m41").unwrap_or_else(|| panic!("the row the reader looked at is still on screen:\n{}", h.text_snapshot()));
    let row_h = h.read(|s| s.open_heights().borrow().height(40));
    let delta = f32::from(after.top()) - f32::from(before.top());
    assert!(delta.abs() <= 2., "the row the reader looks at moved by {delta}px, a row is {row_h}px");
}

#[gpui::test]
fn two_older_pages_stay_loaded_when_a_message_arrives_and_the_reader_keeps_their_place(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "pages-stay", W, H);
    open_manta(&mut h, (1..=440).map(|id| user_message(id, &format!("m{id}"))).collect());
    assert_eq!(h.read(|s| s.state.chat("harbor").older_count), 240, "the tail is the newest bounded page");

    h.read(|s| s.chat_scroll.set_offset(point(px(0.), px(0.))));
    h.pump();
    h.dispatch(Msg::LoadOlderChat("harbor".into()));
    assert_eq!(h.read(|s| s.state.chat("harbor").older_count), 40, "the page before the tail is held now");
    h.read(|s| s.chat_scroll.set_offset(point(px(0.), px(0.))));
    h.pump();
    h.dispatch(Msg::LoadOlderChat("harbor".into()));
    assert_eq!(h.read(|s| s.state.chat("harbor").older_count), 0, "both older pages are held: nothing is left out");

    h.read(|s| s.chat_scroll.set_offset(point(px(0.), px(0.))));
    h.pump();
    let before = h.text_bounds("m1").unwrap_or_else(|| panic!("the oldest row the reader loaded is on screen:\n{}", h.text_snapshot()));
    let held_before = h.read(|s| s.state.chat("harbor").history.len());
    assert_eq!(held_before, 440);

    let grown: Vec<serde_json::Value> = (1..=441).map(|id| user_message(id, &format!("m{id}"))).collect();
    h.fake.set_messages("s-manta", grown);
    h.perform_effect(Effect::LoadSession("s-manta".into()));
    h.pump();

    let c = h.read(|s| s.state.chat("harbor").clone());
    assert_eq!(c.history.len(), 441, "the two pages the reader loaded are still held and the message that arrived is merged in");
    assert_eq!(c.history.first().map(|m| m.id), Some(1), "the oldest row held is still the session's first");
    assert_eq!(c.older_count, 0, "so the pane offers no page");
    let after = h.text_bounds("m1").unwrap_or_else(|| panic!("the row the reader looks at is still on screen:\n{}", h.text_snapshot()));
    let delta = f32::from(after.top()) - f32::from(before.top());
    assert!(delta.abs() <= 2., "the row the reader looks at moved by {delta}px");
}

#[gpui::test]
fn a_reload_that_no_longer_reaches_the_rows_held_keeps_them_and_offers_the_missing_middle(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "page-gap", W, H);
    open_manta(&mut h, (1..=2).map(|id| user_message(id, &format!("m{id}"))).collect());
    assert!(!h.has_text("earlier messages"), "a short session is complete: no line:\n{}", h.text_snapshot());

    let grown: Vec<serde_json::Value> = (1..=441).map(|id| user_message(id, &format!("m{id}"))).collect();
    h.fake.set_messages("s-manta", grown);
    h.perform_effect(Effect::LoadSession("s-manta".into()));
    h.pump();

    let c = h.read(|s| s.state.chat("harbor").clone());
    assert_eq!(c.history.first().map(|m| m.id), Some(1), "the rows the reader holds are not thrown away for a tail that does not reach them");
    assert_eq!(c.history.len(), 202, "both runs are held: the two rows the reader had and the tail the server sent");
    assert_eq!(c.older_count, 0, "the oldest row held is the session's first");
    assert_eq!(c.holes, vec![sandbar_ui::state::Hole { at: 2, missing: 239 }], "the rows between the two runs are named as missing, never glued over");
    assert_eq!(c.history.len() + c.older_count + c.holes.iter().map(|hole| hole.missing).sum::<usize>(), 441, "every message of the session is held, counted above, or named in the middle");
    h.read(|s| s.chat_scroll.set_offset(point(px(0.), px(0.))));
    h.pump();
    assert!(h.has_text("239 messages are not loaded here · load"), "so the pane offers the missing middle:\n{}", h.text_snapshot());

    h.dispatch(Msg::LoadGap("harbor".into(), 242));
    let asked: Vec<String> = h.fake.requests().into_iter().filter(|r| r.contains("/v1/sessions/s-manta?before=")).collect();
    assert_eq!(asked, vec!["GET /v1/sessions/s-manta?before=242".to_owned()], "the row that says what is missing asks for the page before the row after it");
    let c = h.read(|s| s.state.chat("harbor").clone());
    assert_eq!(c.history.len(), 402, "the page filled the newest rows of the middle");
    assert_eq!(c.holes, vec![sandbar_ui::state::Hole { at: 2, missing: 39 }], "and what it did not reach is still named");
    assert_eq!(c.history.len() + c.older_count + c.holes.iter().map(|hole| hole.missing).sum::<usize>(), 441);

    h.dispatch(Msg::LoadGap("harbor".into(), 42));
    let c = h.read(|s| s.state.chat("harbor").clone());
    assert_eq!(c.history.len(), 441, "the second page closed the middle");
    assert!(c.holes.is_empty());
    assert!(!h.has_text("not loaded here"), "and the row that said so is gone:\n{}", h.text_snapshot());
}

#[gpui::test]
fn a_trim_is_announced_in_the_composer_band_the_reader_at_the_bottom_is_looking_at(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "trim-said", W, H);
    let long = "x".repeat(3_000);
    open_manta(&mut h, (1..=200).map(|id| user_message(id, &long)).collect());

    let c = h.read(|s| s.state.chat("harbor").clone());
    assert!(c.trimmed > 0, "the page carried more text than the held history may keep: the oldest rows were set aside");
    assert_eq!(c.history.len() + c.older_count, 200, "every message is either held or counted above the rows held");
    assert_eq!(c.older_count, c.trimmed, "so the line at the top offers them again");
    let said = h.texts_within("chat-composer");
    assert!(said.iter().any(|t| t.contains("aside")), "the announcement is drawn in the composer band, which does not scroll: the reader at the bottom sees it:\n{}", h.text_snapshot());
}

#[gpui::test]
fn the_wheel_at_the_top_loads_one_page_and_the_next_only_when_asked(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "page-wheel", W, H);
    open_manta(&mut h, (1..=440).map(|id| user_message(id, &format!("m{id}"))).collect());
    assert!(h.has_text("240 earlier messages · load"), "the pane says the oldest rows are not loaded:\n{}", h.text_snapshot());
    let pages = |h: &mut Harness| h.fake.requests().into_iter().filter(|r| r.contains("/v1/sessions/s-manta?before=")).collect::<Vec<_>>();
    assert!(pages(&mut h).is_empty(), "opening the chat asks for the tail only");

    let list = h.bounds("chat-list");
    h.read(|s| s.chat_scroll.set_offset(point(px(0.), px(0.))));
    h.pump();
    h.wheel_up(list.center(), 1, 1.0);

    assert_eq!(pages(&mut h), vec!["GET /v1/sessions/s-manta?before=241".to_owned()], "the wheel at the top asked for the page before the oldest held row, once");
    assert_eq!(h.read(|s| s.state.chat("harbor").older_count), 40, "the page before the tail is held now");
    assert!(h.has_text("40 earlier messages · load"), "and the line says what is still left out:\n{}", h.text_snapshot());
    h.pump();
    assert_eq!(pages(&mut h).len(), 1, "waiting at the top asks for nothing more by itself");

    h.read(|s| s.chat_scroll.set_offset(point(px(0.), px(0.))));
    h.pump();
    h.wheel_up(list.center(), 1, 1.0);

    assert_eq!(pages(&mut h), vec!["GET /v1/sessions/s-manta?before=241".to_owned(), "GET /v1/sessions/s-manta?before=41".to_owned()], "the second page is asked for only when the reader reaches the new top");
    assert!(!h.has_text("earlier messages"), "everything is loaded: no quiet line:\n{}", h.text_snapshot());
}

fn readers_into(h: &mut Harness) -> f32 {
    h.read(|s| sandbar_ui::viewport::Anchor::capture(&s.chat_laid, -f32::from(s.chat_scroll.offset().y), false).map(|a| a.into)).unwrap_or_default()
}

fn jump_target(h: &mut Harness, jump: sandbar_ui::scroll::MessageJump) -> Option<usize> {
    h.read(|s| {
        let row = sandbar_ui::viewport::Anchor::capture(&s.chat_laid, -f32::from(s.chat_scroll.offset().y), false).map(|a| a.row)?;
        sandbar_ui::scroll::person_message(&s.state.chat("harbor").items, row, jump)
    })
}

#[gpui::test]
fn a_reader_who_scrolled_back_keeps_their_row_while_a_reply_streams(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "anchor-stream", W, H);
    a_long_transcript(&mut h, 60);
    h.dispatch(Msg::TurnStarted("harbor".into()));
    h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Text("The first line of a reply that is still coming.".into())));
    assert!(h.read(|s| s.chat_follow.following), "at the end, following");

    let list = h.bounds("chat-list");
    h.wheel_up(list.center(), 2, 10.0);
    assert!(!h.read(|s| s.chat_follow.following), "the reader left the bottom");
    let (row, before) = readers_row(&mut h);
    let live = h.read(|s| s.open_heights().borrow().len() - 1);
    let (estimate, unbuilt_above, grown) = h.read(|s| {
        let table = s.open_heights();
        let t = table.borrow();
        (t.estimate(), (0..row).filter(|i| t.measured(*i).is_none()).count(), t.height(live))
    });
    assert!(unbuilt_above > 0, "rows above the reader were never built and sit at the estimate: row {row}, {unbuilt_above} unbuilt above it");
    assert!(h.read(|s| s.open_heights().borrow().measured(live)).is_some(), "the live reply is in the window, so it is measured");

    h.send(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Text("A line of the reply that keeps coming.\n\n".repeat(14))));
    h.pump();
    let (estimate_after, live_after) = h.read(|s| {
        let table = s.open_heights();
        let t = table.borrow();
        (t.estimate(), t.height(live))
    });
    assert!(live_after - grown > 200., "the reply grew: {grown} -> {live_after}");
    assert!((estimate_after - estimate).abs() > 20., "…which moved the average the unbuilt rows are placed at: {estimate} -> {estimate_after}");
    let (row_after, after) = readers_row(&mut h);
    assert_eq!(row_after, row, "the same row is at the top of the viewport");
    assert!((after - before).abs() <= 2., "…where the reader had it, while the rows above moved: {before} -> {after}");
    assert!(!h.read(|s| s.chat_follow.following) && h.read(|s| s.chat_follow.unseen), "new content while away is unseen, and does not pull the reader to the end");
}

#[gpui::test]
fn a_row_built_for_the_first_time_above_the_reader_does_not_move_the_row_under_them(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "anchor-measured", W, H);
    let mut messages = Vec::new();
    let mut id = 1;
    for i in 0..20 {
        messages.push(user_message(id, &format!("Short question {i}")));
        id += 1;
    }
    for i in 0..20 {
        messages.push(assistant_message(id, &a_long_reply(i)));
        id += 1;
    }
    for i in 0..20 {
        messages.push(user_message(id, &format!("Last question {i}")));
        id += 1;
    }
    open_manta(&mut h, messages);
    let (top, estimate) = h.read(|s| {
        let table = s.open_heights();
        let t = table.borrow();
        (t.offset(30) + 20., t.estimate())
    });
    assert!(estimate < 150., "the end measured short rows only, so the estimate is a short row's: {estimate}");
    assert!(h.read(|s| (0..40).all(|i| s.open_heights().borrow().measured(i).is_none())), "the middle of the transcript was never built");
    h.read(|s| s.chat_scroll.set_offset(point(px(0.), px(-top))));
    h.draw();
    let list = h.bounds("chat-list");
    let first = f32::from(h.bounds("chat-row-30").top() - list.top());
    assert!(!h.read(|s| s.chat_follow.following), "the reader is away from the bottom");
    let (taller, moved) = h.read(|s| {
        let table = s.open_heights();
        let t = table.borrow();
        ((0..30).filter(|i| t.measured(*i).is_some_and(|m| m - estimate > 200.)).count(), t.offset(30) - (top - 20.))
    });
    assert!(taller >= 3, "the frame built the replies in its margin above the reader and measured them far taller than the estimate: {taller}");
    assert!(moved > 600., "…which moved the reader's row in the table: {moved} px");
    h.pump();
    let (row, after) = readers_row(&mut h);
    assert_eq!(row, 30, "the reader's row is still the one at the top of the viewport");
    assert!((after - first).abs() <= 2., "…where the frame that took the move had it: {first} -> {after}");
}

#[gpui::test]
fn a_resize_while_the_reader_is_away_brings_their_row_back_to_the_top(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "anchor-resize", W, H);
    open_manta(&mut h, (1..=60).map(|i| user_message(i, &format!("Filler message {i}"))).collect());
    let list = h.bounds("chat-list");
    h.wheel_up(list.center(), 4, 10.0);
    assert!(!h.read(|s| s.chat_follow.following), "the reader left the bottom");
    let (row, before) = readers_row(&mut h);
    h.resize(1500., 800.);
    let (row_after, after) = readers_row(&mut h);
    assert_eq!(row_after, row, "the reader's row is still the one at the top of the viewport");
    assert!((after - before).abs() <= 2., "…at the reader's place in it: {before} -> {after}");
    assert!(!h.read(|s| s.chat_follow.following), "the resize did not make the reader follow the end");
}

#[gpui::test]
fn alt_up_and_alt_down_jump_between_the_persons_messages(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "jump-messages", W, H);
    a_long_transcript(&mut h, 40);
    h.click("chat-box");
    assert!(h.read(|s| s.chat_follow.following), "the transcript opens at its end, following");

    let first = jump_target(&mut h, MessageJump::Previous).expect("a person's message above the last reply");
    h.keys("alt-up");
    assert!(!h.read(|s| s.chat_follow.following), "a jump up is the reader leaving the bottom");
    assert_eq!(readers_row(&mut h).0, first, "landed on the person's message the picker named");
    assert!(readers_into(&mut h).abs() <= 2., "…at its top, from the height table: {} px into it", readers_into(&mut h));

    h.read(|s| s.chat_scroll.set_offset(point(px(0.), px(-(s.open_heights().borrow().offset(37) + 200.)))));
    h.pump();
    assert_eq!(readers_row(&mut h).0, 37, "the reader is halfway down a reply");
    assert!(!h.read(|s| s.chat_follow.following), "…away from the bottom");
    h.keys("alt-up");
    assert_eq!(readers_row(&mut h).0, 36, "from halfway down the reply, up lands on the message that started it");
    assert!(readers_into(&mut h).abs() <= 2., "…at its top: {} px into it", readers_into(&mut h));

    h.keys("alt-up");
    assert_eq!(readers_row(&mut h).0, 34, "up crossed to the person's message before");
    h.keys("alt-down");
    assert_eq!(readers_row(&mut h).0, 36, "down came back");
    h.keys("alt-down");
    let end = h.read(|s| -f32::from(s.chat_scroll.max_offset().height));
    let at = h.read(|s| f32::from(s.chat_scroll.offset().y));
    assert!((at - end).abs() <= 1., "down reached the list's end: {at} of {end}");
    let list = h.bounds("chat-list");
    assert!(h.bounds("user-bubble-38").top() >= list.top() - px(1.), "the last person's message is on screen:\n{}", h.text_snapshot());
    let there = h.read(|s| s.chat_scroll.offset().y);
    h.keys("alt-down");
    assert_eq!(h.read(|s| s.chat_scroll.offset().y), there, "no wrap at the last person's message: down stays");

    h.read(|s| s.chat_scroll.set_offset(point(px(0.), px(0.))));
    h.pump();
    let top = h.read(|s| s.chat_scroll.offset().y);
    assert_eq!(readers_row(&mut h).0, 0, "the reader is at the top of the transcript");
    h.keys("alt-up");
    assert_eq!(h.read(|s| s.chat_scroll.offset().y), top, "no person's message above the first: up stays");

    let list = h.bounds("chat-list");
    h.wheel(list.center(), 60, 10.0);
    assert!(h.read(|s| s.chat_follow.following && !s.chat_follow.unseen), "back at the end, following");
    assert!(h.has_text("Answer 39"), "the last reply is on screen:\n{}", h.text_snapshot());
}
