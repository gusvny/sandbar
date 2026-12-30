fn a_long_conversation(h: &mut Harness) {
    let mut messages = Vec::new();
    for i in 0..12 {
        messages.push(user_message(i * 2 + 1, &format!("Question {i}")));
        messages.push(assistant_message(i * 2 + 2, &a_long_reply(i as u32)));
    }
    h.fake.set_messages("s-manta", messages);
    h.dispatch(Msg::PickSession("harbor".into(), "s-manta".into()));
}

fn parsed_so_far() -> u64 {
    sandbar_ui::markdown::parses()
}

#[gpui::test]
fn typing_in_the_composer_does_not_re_parse_the_transcript(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "parse-cache", W, H);
    a_long_conversation(&mut h);
    let drawn = parses(&mut h);
    assert_eq!(drawn, 12, "the loaded transcript parsed its twelve replies, once each: {drawn}");
    let total = parsed_so_far();
    for _ in 0..4 {
        h.draw();
    }
    assert_eq!(parses(&mut h), drawn, "four frames over the same transcript parsed nothing again");
    assert_eq!(parsed_so_far(), total, "…and no path parsed anything: not the replies, not the selection document");
    assert!(h.has_text("One more paragraph, so the reply wraps"), "the replies are what the frame draws:\n{}", h.text_snapshot());

    h.click("chat-box");
    let typed_from = parsed_so_far();
    for _ in 0..20 {
        h.type_text("a");
    }
    assert!(h.has_text("aaaaaaaaaaaaaaaaaaaa"), "the twenty characters are in the field:\n{}", h.text_snapshot());
    assert_eq!(parses(&mut h), drawn, "twenty keystrokes in the composer parsed nothing of the transcript");
    assert_eq!(parsed_so_far(), typed_from, "…no parse at all for twenty keystrokes");

    h.dispatch(Msg::TurnStarted("harbor".into()));
    let before = parses(&mut h);
    let streamed_from = parsed_so_far();
    h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Text("First chunk of the answer.".into())));
    assert_eq!(parses(&mut h), before + 1, "a streamed change parses the message that changed, once");
    assert_eq!(parsed_so_far(), streamed_from + 1, "…one parse in all, not one for the reply and one for the document");
    h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Text(" And the second chunk.".into())));
    assert_eq!(parses(&mut h), before + 2, "…and the next change parses it once more, not the rest of the transcript");
    assert_eq!(parsed_so_far(), streamed_from + 2);
    assert!(h.has_text("First chunk of the answer. And the second chunk."), "the streamed text is on screen whole:\n{}", h.text_snapshot());
}

#[gpui::test]
fn a_burst_of_stream_deltas_costs_one_parse_and_one_frame(cx: &mut TestAppContext) {
    use sandbar_ui::state::STREAM_COALESCE_MS;
    let mut h = Harness::open(cx, "stream-coalesce", W, H);
    a_long_conversation(&mut h);
    let messages = h.read(|s| s.state.chat("harbor").items.len());
    h.dispatch(Msg::TurnStarted("harbor".into()));
    let before = parses(&mut h);
    let (drawn, _) = frames(&mut h);
    for i in 0..40 {
        h.send(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Text(format!("chunk {i} "))));
    }
    assert_eq!(parses(&mut h), before, "no frame drew, so nothing was parsed: the deltas are gathered");
    assert_eq!(frames(&mut h).0, drawn, "…and the window was not asked to draw one per chunk");
    h.advance(STREAM_COALESCE_MS);
    assert_eq!(parses(&mut h), before + 1, "forty chunks of one answer parsed its message once, not forty times");
    assert!(h.has_text("chunk 39"), "the whole answer is there:\n{}", h.text_snapshot());
    assert_eq!(h.read(|s| s.state.chat("harbor").items.len()), messages + 1, "the forty chunks made one more message, the turn's block");
    let (after, _) = frames(&mut h);
    assert!(after - drawn <= 6, "forty chunks cost {} frames, not forty", after - drawn);
}

#[gpui::test]
fn the_composer_is_measured_once_per_width_and_a_pixel_resize_does_not_oscillate(cx: &mut TestAppContext) {
    use sandbar_ui::ui::chat::{bottom_padding, BOTTOM_AIR};
    let mut h = open_fin(cx, "composer-measure", 900., 700.);
    h.dispatch(Msg::RailResize(360.0, 900.0));
    h.click("chat-box");
    h.type_text("a line of typing that wraps the field to a second and a third line, so the height matters");
    let measured = h.read(|s| s.chat_composer_h.get());
    assert!(measured >= 40., "the frame measured the composer: {measured}");
    assert!((bottom_padding(measured) - BOTTOM_AIR).abs() <= 0.01, "the composer is a band below the scroll area (261204 TBbE), so the transcript's padding is the air alone");

    let (started, asked) = frames(&mut h);
    for _ in 0..6 {
        h.pump();
    }
    let (drawn, still) = frames(&mut h);
    assert_eq!(h.read(|s| s.chat_composer_h.get()), measured, "the height is the same at the same width");
    assert_eq!(still, asked, "…so the composer asked for no frame of its own: {asked} -> {still}");
    assert!(drawn - started <= 6, "six frames drawn, and no more: {} for six pumps", drawn - started, );

    h.resize(901., 700.);
    let measured_wider = h.read(|s| s.chat_composer_h.get());
    let (_, asked_wider) = frames(&mut h);
    assert!(asked_wider - still <= 1, "the resize asked for at most one frame: {still} -> {asked_wider}");
    assert!((measured_wider - measured).abs() <= 2., "a pixel of width moved the height by at most a pixel or two: {measured} -> {measured_wider}");
    let (started, _) = frames(&mut h);
    for _ in 0..6 {
        h.pump();
    }
    let (drawn, settled) = frames(&mut h);
    assert_eq!(h.read(|s| s.chat_composer_h.get()), measured_wider, "no oscillation: the height stays where it was measured");
    assert_eq!(settled, asked_wider, "…and nothing asks for another frame: {asked_wider} -> {settled}");
    assert!(drawn - started <= 6, "six frames drawn, and no more: {} for six pumps", drawn - started);
}

#[gpui::test]
fn the_transcript_keeps_its_width_whether_or_not_it_scrolls(cx: &mut TestAppContext) {
    use sandbar_ui::ui::chat::SCROLLBAR_GUTTER;
    let mut h = Harness::open(cx, "scrollbar-gutter", W, H);
    h.fake.set_messages("s-manta", vec![user_message(1, "one short line")]);
    h.dispatch(Msg::PickSession("harbor".into(), "s-manta".into()));
    assert_eq!(h.read(|s| s.chat_scroll.max_offset().height), px(0.), "a short transcript does not scroll");
    let list = h.bounds("chat-list");
    let column = h.bounds("chat-column");
    assert!(list.right() - column.right() >= px(SCROLLBAR_GUTTER), "the scrollbar's strip is kept past the column: list {list:?} column {column:?}");

    h.dispatch(Msg::TurnStarted("harbor".into()));
    h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Text(a_long_reply(0).repeat(6))));
    assert!(h.read(|s| s.chat_scroll.max_offset().height) > px(0.), "the transcript overflows now: it scrolls");
    let column_after = h.bounds("chat-column");
    assert_eq!(column_after.size.width, column.size.width, "the column keeps its width whether or not the transcript scrolls: {column:?} -> {column_after:?}");
    assert_eq!(column_after.left(), column.left(), "…and its left edge, where the prose starts: {column:?} -> {column_after:?}");
    let list_after = h.bounds("chat-list");
    assert!(list_after.right() - column_after.right() >= px(SCROLLBAR_GUTTER), "the strip is still there: list {list_after:?} column {column_after:?}");
}

#[gpui::test]
fn two_hundred_messages_cost_one_parse_each_and_none_per_frame(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "parse-cache-200", W, H);
    let mut messages = Vec::new();
    for i in 0..100 {
        messages.push(user_message(i * 2 + 1, &format!("Question {i}")));
        messages.push(assistant_message(i * 2 + 2, &format!("The reply to question {i}: a sentence, `inline code`, and\n\n```rust\nfn answer() -> u32 {{ {i} }}\n```")));
    }
    h.fake.set_messages("s-manta", messages);
    h.dispatch(Msg::PickSession("harbor".into(), "s-manta".into()));
    assert_eq!(h.read(|s| s.state.chat("harbor").items.len()), 200);
    let parsed = parses(&mut h);
    assert_eq!(parsed, 100, "the hundred replies were parsed once each: {parsed}");
    let total = parsed_so_far();
    for _ in 0..3 {
        h.draw();
    }
    assert_eq!(parses(&mut h), parsed, "three frames over two hundred messages parsed nothing");
    assert_eq!(parsed_so_far(), total, "…and no path parsed anything either");
    h.dispatch(Msg::TurnStarted("harbor".into()));
    let before = parsed_so_far();
    h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Text("One more answer.".into())));
    assert_eq!(parsed_so_far(), before + 1, "a change parses the message that changed, once, in a two-hundred-message transcript");
    assert!(h.has_text("One more answer."));
}

#[gpui::test]
fn the_live_pages_sync_does_not_ask_for_a_frame_of_its_own(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "live-quiet", W, H);
    let mut messages = vec![page_message(1, "page one")];
    for i in 1..=4 {
        messages.push(user_message(i + 1, &format!("Filler message {i}")));
    }
    open_manta(&mut h, messages);
    let live = h.read(|s| s.state.live.live.clone());
    let (started, asked) = frames(&mut h);
    for _ in 0..6 {
        h.pump();
    }
    let (drawn, still) = frames(&mut h);
    assert_eq!(h.read(|s| s.state.live.live.clone()), live, "nothing about the pages changed over six frames");
    assert_eq!(still, asked, "the sync asked for no frame of its own: {asked} -> {still}");
    assert!(drawn - started <= 8, "six pumps drew {} frames: a notify per frame would draw one more each", drawn - started);
}

fn a_thousand_line_transcript(h: &mut Harness, rows: usize) {
    let mut messages = Vec::with_capacity(rows);
    for i in 0..rows {
        if i % 2 == 0 {
            messages.push(user_message(i as i64 + 1, &format!("Question {i}: what does the transcript cost per frame?")));
        } else {
            messages.push(assistant_message(i as i64 + 1, &a_long_reply(i as u32)));
        }
    }
    h.fake.set_messages("s-manta", messages);
    h.dispatch(Msg::PickSession("harbor".into(), "s-manta".into()));
}

#[gpui::test]
#[ignore]
fn frame_time_while_streaming_into_a_1500_entry_transcript(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "frame-time", 1440., 900.);
    a_thousand_line_transcript(&mut h, 1500);
    h.dispatch(Msg::TurnStarted("harbor".into()));
    h.pump();
    let mut times = Vec::new();
    for i in 0..20 {
        h.send(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Text(format!("chunk {i} "))));
        let platform_at = h.now();
        let started = std::time::Instant::now();
        h.draw();
        let elapsed = started.elapsed().as_secs_f64() * 1000.;
        assert_eq!(h.now(), platform_at, "the frame was drawn without the platform's clock moving: no timer, no wait");
        times.push(elapsed);
    }
    let total: f64 = times.iter().sum();
    times.sort_by(f64::total_cmp);
    println!(
        "frame time while streaming into a 1500-entry transcript at 1440x900: median {:.2} ms, p90 {:.2} ms, worst {:.2} ms, mean {:.2} ms over {} frames",
        times[times.len() / 2],
        times[(times.len() * 9) / 10],
        times[times.len() - 1],
        total / times.len() as f64,
        times.len()
    );
}

#[gpui::test]
#[ignore]
fn frame_time_of_a_keystroke_in_a_1500_entry_transcript(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "frame-key", 1440., 900.);
    a_thousand_line_transcript(&mut h, 1500);
    h.click("chat-box");
    let mut times = Vec::new();
    for _ in 0..10 {
        let platform_at = h.now();
        let started = std::time::Instant::now();
        h.type_one("a");
        let elapsed = started.elapsed().as_secs_f64() * 1000.;
        assert_eq!(h.now(), platform_at, "the keystroke's frame was drawn without the platform's clock moving");
        times.push(elapsed);
    }
    let total: f64 = times.iter().sum();
    times.sort_by(f64::total_cmp);
    println!(
        "a keystroke's frame in a 1500-entry transcript at 1440x900: median {:.2} ms, worst {:.2} ms, mean {:.2} ms over {} keystrokes",
        times[times.len() / 2],
        times[times.len() - 1],
        total / times.len() as f64,
        times.len()
    );
}

#[gpui::test]
fn only_the_rows_in_view_are_built_in_a_1500_entry_transcript(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "window-rows", W, H);
    a_long_transcript(&mut h, 1500);
    let built = rows_built(&mut h);
    assert!(built > 0 && built <= 40, "a frame builds the rows in view and one screen each way, not 1500: {built}");
    assert!(!h.has_text("Question 1300"), "the oldest row of the held page is not built (its text, its tool rows and its pages cost nothing)");
    assert!(h.has_text("Answer 1499"), "the newest rows are built:\n{}", h.text_snapshot());

    for _ in 0..3 {
        h.tick();
        let built = rows_built(&mut h);
        assert!(built > 0 && built <= 40, "a tick's frame builds the rows in view: {built}");
    }

    h.read(|s| s.chat_scroll.set_offset(point(px(0.), px(0.))));
    h.pump();
    assert!(h.has_text("Question 1300"), "the top of the held page is built once it is in view:\n{}", h.text_snapshot());
    assert!(!h.has_text("Answer 1499"), "…and the rows at the foot are not");
    assert!(rows_built(&mut h) <= 40, "still a handful of rows: {}", rows_built(&mut h));
}

fn thread_cpu_time() -> std::time::Duration {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    let asked = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    assert_eq!(asked, 0, "this thread's own CPU time is readable");
    std::time::Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
}

#[gpui::test]
fn a_keystroke_in_a_1500_entry_transcript_renders_in_one_frame(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "window-keys", W, H);
    a_long_transcript(&mut h, 1500);
    h.click("chat-box");
    h.type_one("warm");
    let parsed = parses(&mut h);
    let mut times = Vec::new();
    let mut wall = Vec::new();
    for i in 0..8 {
        let platform_at = h.now();
        let started = thread_cpu_time();
        let shown = std::time::Instant::now();
        h.type_one(if i % 2 == 0 { "a" } else { "b" });
        times.push(thread_cpu_time().saturating_sub(started).as_secs_f64() * 1000.);
        wall.push(shown.elapsed().as_secs_f64() * 1000.);
        assert_eq!(h.now(), platform_at, "the keystroke's frame is drawn where it stands, with no platform time spent");
    }
    times.sort_by(f64::total_cmp);
    wall.sort_by(f64::total_cmp);
    let median = times[times.len() / 2];
    assert!(rows_built(&mut h) <= 40, "the keystroke's frame builds the rows in view: {}", rows_built(&mut h));
    assert_eq!(parses(&mut h), parsed, "…and parses nothing of the transcript behind the composer");
    assert!(h.has_text("abababab"), "every character is on screen:\n{}", h.text_snapshot());
    if !cfg!(debug_assertions) {
        assert!(times.iter().sum::<f64>() > 0., "the frames' processor time is measured: {times:?}");
        assert!(median < 50., "a keystroke's frame is inside a 50 ms budget of its own CPU time: {median:.2} ms (of {} keystrokes: {times:?} ms of CPU time; {wall:?} ms of wall clock)", times.len());
    }

}

struct Cost {
    name: &'static str,
    every_ms: u64,
    refreshes: usize,
    frames: u64,
    asked: u64,
    rows: u64,
    cpu_ms: f64,
    seconds: f64,
}

impl Cost {
    fn line(&self) -> String {
        let share = self.cpu_ms / (self.seconds * 1000.) * 100.;
        format!(
            "cost: {} — {} refreshes x {} ms ({} s): {} frames drawn ({} asked for), {} transcript rows laid out, {:.1} ms of processor time = {:.2} % of one core",
            self.name,
            self.refreshes,
            self.every_ms,
            self.seconds,
            self.frames,
            self.asked,
            self.rows,
            self.cpu_ms,
            share
        )
    }
}

fn cost_periods() -> usize {
    std::env::var("SANDBAR_UI_COST_PERIODS").ok().and_then(|v| v.parse().ok()).unwrap_or(1).max(1)
}

fn refresh_cost(h: &mut Harness, name: &'static str, every_ms: u64, ticks: usize, answer: impl Fn(&mut Harness, usize)) -> Cost {
    let periods = cost_periods();
    let mut frames = 0u64;
    let mut rows = 0u64;
    let cpu = h.cpu_ms();
    let asked_before = h.read(|s| s.repaints.get());
    let started = std::time::Instant::now();
    for period in 0..periods {
        for i in 0..ticks {
            if period > 0 || i > 0 {
                answer(h, i);
            }
            let drawn = h.tick_asked();
            frames += drawn.frames;
            rows += drawn.rows;
        }
    }
    let asked = h.read(|s| s.repaints.get()) - asked_before;
    let wall = started.elapsed().as_secs_f64();
    let cost = Cost { name, every_ms, refreshes: ticks * periods, frames, asked, rows, cpu_ms: h.cpu_ms() - cpu, seconds: (ticks * periods) as f64 * every_ms as f64 / 1000. };
    println!("cost: {} ({:.1} s of wall clock for {:.0} s of the screen)", cost.line(), wall, cost.seconds);
    cost
}

fn long_transcript_screen(h: &mut Harness) {
    a_long_transcript(h, 1500);
    h.dispatch(Msg::ShowRail(RailTab::Tasks));
}

fn round_moves_on(h: &mut Harness, i: usize) {
    h.fake.update_task("t-running", |t| {
        t["live"]["elapsed_s"] = json!(754.0 + 5.0 * (i + 1) as f64);
        t["live"]["step"]["for_s"] = json!(12.0 + 5.0 * (i + 1) as f64);
    });
}

#[gpui::test]
#[ignore]
fn cost_of_an_idle_window_with_a_long_transcript(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "cost-idle", W, H);
    long_transcript_screen(&mut h);
    h.fake.set_task_state("t-running", "closed", Some("completed"));
    h.tick();
    refresh_cost(&mut h, "idle, a 1500-entry transcript open", 12_000, 5, |_, _| {});
    println!("cost: process {} (to sample)", std::process::id());
}

#[gpui::test]
#[ignore]
fn cost_of_a_running_task_on_its_tab(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "cost-task", W, H);
    long_transcript_screen(&mut h);
    open_task_tab(&mut h, "t-running");
    refresh_cost(&mut h, "a running task on its tab, a 1500-entry transcript open behind", 5_000, 12, round_moves_on);
    println!("cost: process {} (to sample)", std::process::id());
}

#[gpui::test]
#[ignore]
fn cost_of_a_running_task_in_the_rail_with_the_transcript_on_screen(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "cost-rail", W, H);
    long_transcript_screen(&mut h);
    refresh_cost(&mut h, "a running task in the rail, the 1500-entry transcript on screen", 5_000, 12, round_moves_on);
    println!("cost: process {} (to sample)", std::process::id());
}

#[gpui::test]
#[ignore]
fn cost_of_a_turn_streaming_into_a_long_transcript(cx: &mut TestAppContext) {
    use sandbar_ui::state::STREAM_COALESCE_MS;
    let mut h = Harness::open(cx, "cost-stream", W, H);
    long_transcript_screen(&mut h);
    h.fake.set_task_state("t-running", "closed", Some("completed"));
    h.tick();
    h.dispatch(Msg::TurnStarted("harbor".into()));
    let chunks = 600;
    let periods = cost_periods();
    let mut frames = 0u64;
    let mut rows = 0u64;
    let cpu = h.cpu_ms();
    let asked_before = h.read(|s| s.repaints.get());
    for i in 0..chunks * periods {
        h.send(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Text(format!("chunk {i} "))));
        let drawn = h.advance_asked(STREAM_COALESCE_MS);
        frames += drawn.frames;
        rows += drawn.rows;
    }
    let asked = h.read(|s| s.repaints.get()) - asked_before;
    let cost = Cost { name: "a turn streaming into the 1500-entry transcript", every_ms: STREAM_COALESCE_MS, refreshes: chunks * periods, frames, asked, rows, cpu_ms: h.cpu_ms() - cpu, seconds: (chunks * periods) as f64 * STREAM_COALESCE_MS as f64 / 1000. };
    println!("{}", cost.line());
    println!("cost: process {} (to sample)", std::process::id());
}
