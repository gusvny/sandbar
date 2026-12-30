#[gpui::test]
fn an_ended_session_leaves_the_sidebar(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "sessions", W, H);
    let texts = h.texts();
    assert!(texts.iter().any(|t| t == "Kelp") && texts.iter().any(|t| t == "Manta"), "both live sessions are in the sidebar: {texts:?}");
    assert!(!texts.iter().any(|t| t == "Nemo"), "the fixture's ended session is not: {texts:?}");

    h.fake.end_session("s-manta");
    h.tick();

    let texts = h.texts();
    assert!(!texts.iter().any(|t| t == "Manta"), "an ended session leaves the sidebar without a restart: {texts:?}");
    assert!(texts.iter().any(|t| t == "Kelp"), "the live one stays: {texts:?}");
}

#[gpui::test]
fn end_then_delete_removes_an_ended_bot_from_the_sidebar_through_the_server(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-end-then-delete", W, H);
    assert!(h.bounds_or_none("sidebar-row-s-nightwatch").is_some(), "the bot's row is in the sidebar");
    let row = h.bounds("sidebar-row-s-nightwatch");
    assert!(texts_in(&mut h, row).iter().any(|t| t.starts_with("night")), "under its name");

    h.click("sbmenu-s-nightwatch");
    h.click("menu-End session");
    assert!(h.has_text("End this session?"), "End asks first:\n{}", h.text_snapshot());
    h.click("sheet-ok");
    let requests = h.fake.requests();
    assert!(requests.iter().any(|r| r == "POST /v1/sessions/s-nightwatch/end"), "End is its own route: {requests:?}");
    assert!(!requests.iter().any(|r| r == "DELETE /v1/sessions/s-nightwatch"), "End never calls the delete route: {requests:?}");
    assert!(!h.text_bounds_all("nightwat").is_empty(), "an ended bot stays listed:\n{}", h.text_snapshot());
    let row = h.bounds("sidebar-row-s-nightwatch");
    assert!(texts_in(&mut h, row).iter().any(|t| t == "ended"), "its row says ended: {:?}", texts_in(&mut h, row));

    h.click("sbmenu-s-nightwatch");
    h.click("menu-Delete");
    assert!(h.has_text("Delete this session?"), "Delete asks first, and says what goes:\n{}", h.text_snapshot());
    assert!(!h.fake.requests().iter().any(|r| r == "DELETE /v1/sessions/s-nightwatch"), "nothing reaches the server before the person confirms: {:?}", h.fake.requests());
    h.click("sheet-cancel");
    assert!(!h.text_bounds_all("daily: the whole").is_empty(), "a cancelled delete leaves the row:\n{}", h.text_snapshot());

    h.click("sbmenu-s-nightwatch");
    h.click("menu-Delete");
    h.click("sheet-ok");
    assert!(h.fake.requests().iter().any(|r| r == "DELETE /v1/sessions/s-nightwatch"), "the confirmed delete reaches the server: {:?}", h.fake.requests());
    assert!(h.text_bounds_all("nightwat").is_empty() && h.text_bounds_all("daily: the whole").is_empty(), "the deleted bot left the sidebar:\n{}", h.text_snapshot());
    assert!(h.read(|s| s.state.notice.is_none()) && !h.has_text(strings::t("notice.dismiss")), "the row that left the sidebar is the confirmation: no window notice\n{}", h.text_snapshot());
    assert!(h.has_text("watcher") && h.has_text("Kelp"), "the other bot and a person's session stay:\n{}", h.text_snapshot());
}

#[gpui::test]
fn a_bot_deleted_in_another_window_leaves_this_sidebar_at_the_event(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-deleted-elsewhere", W, H);
    assert!(h.bounds_or_none("sidebar-row-s-nightwatch").is_some(), "the bot's row is in this window too");
    h.fake.end_session("s-nightwatch");
    h.tick();
    assert!(!h.text_bounds_all("nightwat").is_empty(), "ended elsewhere, still listed here:\n{}", h.text_snapshot());

    let since = h.read(|s| s.state.since);
    h.fake.delete_session("s-nightwatch");
    assert!(h.fake.events_since(since).events.iter().any(|e| e.kind == "session" && e.task == "s-nightwatch"), "the fake has the delete event");
    h.poll_events();
    assert!(h.fake.requests().iter().any(|r| r == &format!("GET /v1/events?since={since}")), "the poll read the delete from the stream: {:?}", h.fake.requests());
    assert!(h.text_bounds_all("nightwat").is_empty() && h.text_bounds_all("daily: the whole").is_empty(), "the deleted bot left this window's sidebar at the event:\n{}", h.text_snapshot());
    assert!(h.has_text("watcher"), "the other bot stays:\n{}", h.text_snapshot());
}

#[gpui::test]
fn a_removed_project_leaves_the_heading(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "projects", W, H);
    let texts = h.texts();
    assert!(texts.iter().any(|t| t == "harbor") && texts.iter().any(|t| t == "driftwood"), "both project tabs are in the heading: {texts:?}");
    h.click("ptab-driftwood");
    assert_eq!(h.read(|s| s.state.selected_id()).as_deref(), Some("driftwood"), "the clicked tab is the selected project");

    h.fake.remove_project("driftwood");
    h.tick();

    let texts = h.texts();
    assert!(!texts.iter().any(|t| t == "driftwood"), "the removed project's tab is gone from the heading: {texts:?}");
    assert!(texts.iter().any(|t| t == "harbor"), "the remaining project stays: {texts:?}");
    assert_eq!(h.read(|s| s.state.selected_id()).as_deref(), Some("harbor"), "the neighbour is selected");
}

#[gpui::test]
fn the_window_starts_the_event_poll_when_it_opens(cx: &mut TestAppContext) {
    let h = Harness::open(cx, "start-poll", W, H);
    let requests = h.fake.requests();
    assert!(requests.iter().any(|r| r == "GET /v1/events?since=0"), "the window's start read the event stream by itself: {requests:?}");
}

#[gpui::test]
fn a_project_removed_by_another_client_leaves_the_heading_at_the_event(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "project-removed-event", W, H);
    h.fake.add_project("seaglass");
    h.poll_events();
    assert!(h.fake.requests().iter().any(|r| r == "GET /v1/events?since=0"), "the poll read the event stream: {:?}", h.fake.requests());
    assert!(h.texts().iter().any(|t| t == "seaglass"), "the added project has a tab:\n{}", h.text_snapshot());
    h.click("ptab-seaglass");
    assert_eq!(h.read(|s| s.state.selected_id()).as_deref(), Some("seaglass"), "seaglass is the selected project");

    h.fake.remove_project("seaglass");
    let since = h.read(|s| s.state.since);
    assert!(h.fake.events_since(since).events.iter().any(|e| e.kind == "project" && e.task == "seaglass"), "the fixture has the removal event");
    h.poll_events();
    assert!(h.fake.requests().iter().any(|r| r == &format!("GET /v1/events?since={since}")), "the poll read the removal from the stream: {:?}", h.fake.requests());

    let texts = h.texts();
    assert!(!texts.iter().any(|t| t == "seaglass"), "the removed project's tab is gone at once: {texts:?}");
    assert!(texts.iter().any(|t| t == "harbor") && texts.iter().any(|t| t == "driftwood"), "the others stay: {texts:?}");
    assert_eq!(h.read(|s| s.state.selected_id()).as_deref(), Some("driftwood"), "the neighbour before it is selected");
}

#[gpui::test]
fn a_project_added_elsewhere_appears_in_the_heading_at_the_event(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "project-added-event", W, H);
    h.fake.add_project("seaglass");
    assert!(h.fake.events_since(0).events.iter().any(|e| e.kind == "project" && e.task == "seaglass"), "the fixture has the addition event");
    h.poll_events();
    assert!(h.fake.requests().iter().any(|r| r == "GET /v1/events?since=0"), "the poll read the event stream: {:?}", h.fake.requests());
    let texts = h.texts();
    assert!(texts.iter().any(|t| t == "seaglass"), "the project added elsewhere has a tab at the event: {texts:?}");
    assert!(texts.iter().any(|t| t == "harbor") && texts.iter().any(|t| t == "driftwood"), "the others stay: {texts:?}");
}

#[gpui::test]
fn a_refresh_reads_the_task_detail_only_for_the_task_on_screen(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "poll-shown", W, H);
    open_three_tabs(&mut h);
    h.click("ctab-task:t-running");
    let seen = h.fake.requests().len();
    h.tick();
    let mut asked = h.fake.requests();
    let asked = asked.split_off(seen);
    assert!(asked.iter().any(|r| r == "GET /v1/tasks/t-running"), "the refresh reads the task on screen: {asked:?}");
    assert!(!asked.iter().any(|r| r == "GET /v1/tasks/t-waiting"), "…and not a task behind another tab: {asked:?}");

    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Chat));
    let seen = h.fake.requests().len();
    h.tick();
    let mut asked = h.fake.requests();
    let asked = asked.split_off(seen);
    assert!(!asked.iter().any(|r| r.starts_with("GET /v1/tasks/")), "with the chat on screen no task detail is read: {asked:?}");
    assert!(asked.iter().any(|r| r == "GET /v1/tasks?project=harbor"), "the rail's list is still read: {asked:?}");
}

#[gpui::test]
fn an_idle_refresh_of_a_1500_entry_transcript_asks_for_no_frame(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "idle-tick", W, H);
    a_long_transcript(&mut h, 1500);
    h.dispatch(Msg::ShowRail(RailTab::Tasks));
    h.fake.set_task_state("t-running", "closed", Some("completed"));
    h.tick();
    let watched = |h: &mut Harness| h.read(|s| (s.repaints.get(), s.frame_requests.get(), s.chat_laid.clone(), s.rows_built.get()));
    let (asked, frames, table, rows) = watched(&mut h);
    assert!(rows > 0 && rows <= 40, "the transcript on screen lays out the rows in view: {rows}");
    let parsed = parses(&mut h);
    let mut laid = 0u64;
    let mut drawn = 0u64;
    for _ in 0..12 {
        let d = h.tick_asked();
        laid += d.rows;
        drawn += d.frames;
    }
    assert_eq!(drawn, 0, "twelve idle refreshes drew no frame at all");
    let (asked_after, frames_after, table_after, rows_after) = watched(&mut h);
    assert_eq!(asked_after, asked, "twelve idle refreshes asked the window for no frame at all: {asked} -> {asked_after}");
    assert_eq!(frames_after, frames, "…and no row, list, page or measure asked for one either: {frames} -> {frames_after}");
    assert!(laid <= 12 * 80, "a refresh lays out a handful of rows, never the session: {laid} rows over twelve of them");
    assert_eq!(table_after, table, "the height table is the one the last frame left: no row of the 1500 was laid out again");
    assert_eq!(parses(&mut h), parsed, "…and no reply was parsed again");
    assert!(rows_after <= 40, "the frame this read drew builds the rows in view, not the session: {rows_after}");
    assert!(h.has_text("Answer 1499"), "the newest rows are what it draws:\n{}", h.text_snapshot());
}

#[gpui::test]
fn a_refresh_that_finds_news_asks_for_one_frame(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "tick-news", W, H);
    a_long_transcript(&mut h, 1500);
    h.dispatch(Msg::ShowRail(RailTab::Tasks));
    h.tick();
    let asked = h.read(|s| s.repaints.get());
    h.fake.update_task("t-running", |t| {
        t["live"]["elapsed_s"] = json!(1000.0);
    });
    h.tick();
    let after = h.read(|s| s.repaints.get());
    assert!(after > asked, "a refresh whose round moved on asks for a frame: {asked} -> {after}");
    assert!(after - asked <= 4, "a handful, one per answer that changed: {} frames", after - asked);
}
