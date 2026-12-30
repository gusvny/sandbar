#[gpui::test]
fn the_divider_drag_changes_the_rail_width_and_the_saved_config(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "divider", W, H);
    assert_eq!(h.read(|s| s.state.rail_width()), 640.0, "the default before any drag");

    let grip = h.bounds("rail-grip");
    let from = grip.center();
    let to = point(from.x + px(120.), from.y);
    h.drag(from, to);

    assert_eq!(h.read(|s| s.state.rail_width()), 520.0, "the rail is 120 px narrower while dragged");
    assert_eq!(h.cfg().rail_width, 520.0, "the drag ended and the width was written to the config file");
}

#[gpui::test]
fn the_task_rail_lists_waiting_tasks_above_running_ones_and_each_row_is_one_line(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "rail-order", W, H);
    let pin = h.bounds("rail-pinned");
    let running_heading = h.bounds("group-in_progress");
    assert!(pin.bottom() <= running_heading.top() + px(1.), "the waiting group is above the running one: pinned {pin:?} running heading {running_heading:?}");

    let waiting = h.bounds("task-t-waiting");
    let running = h.bounds("task-t-running");
    assert_eq!(waiting.size.height, px(46.), "a row that waits is the one two-line row");
    assert_eq!(running.size.height, px(26.), "every other row is one line");
    assert!(waiting.bottom() <= pin.bottom() + px(1.), "the waiting row is inside the pinned group: row {waiting:?} pinned {pin:?}");
    assert!(running.top() >= pin.bottom() - px(1.), "a running task follows the pinned group: row {running:?} pinned {pin:?}");
    assert!(h.has_text(strings::t("rail.waiting")), "the waiting row says why it is here: {}", h.text_snapshot());
    let action = h.bounds("task-action-t-waiting");
    assert!(action.right() <= waiting.right() + px(1.), "the action sits at the right of the reason line: action {action:?} row {waiting:?}");
    assert!(!h.has_text("editing chat.rs"), "no step word at rest: {}", h.text_snapshot());
}

#[gpui::test]
fn a_task_that_starts_waiting_moves_to_the_pinned_group(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "rail-starts-waiting", W, H);
    let pin = h.bounds("rail-pinned");
    let running = h.text_bounds("Sort the rail").expect("the running task's row is drawn");
    assert!(running.top() >= pin.bottom() - px(1.), "before it waits the task is in the scrolling list, below the pinned group: row {running:?} pinned {pin:?}");

    h.fake.set_task_state("t-running", "awaiting_ruling", None);
    h.tick();

    let pin = h.bounds("rail-pinned");
    let moved = h.bounds("task-t-running");
    assert!(moved.top() >= pin.top() - px(1.) && moved.bottom() <= pin.bottom() + px(1.), "a task that starts waiting moves into the pinned group: row {moved:?} pinned {pin:?}");
    assert_eq!(moved.size.height, px(46.), "there it says its reason on the second line");
    let count = h.painted().into_iter().any(|p| p.text.trim() == "2" && p.bounds.top() >= pin.top() - px(1.) && p.bounds.bottom() <= pin.bottom() + px(1.));
    assert!(count, "the pinned group's count follows the move: {}", h.text_snapshot());
    let groups = h.read(|s| s.state.rail_groups("harbor").iter().map(|(g, ts)| (*g, ts.iter().map(|t| t.id.clone()).collect::<Vec<_>>())).collect::<Vec<_>>());
    assert!(groups.iter().any(|(g, ids)| *g == Group::Waiting && ids.iter().any(|id| id == "t-running")), "the model puts it in the waiting group: {groups:?}");
    assert!(!groups.iter().any(|(g, ids)| *g == Group::InProgress && ids.iter().any(|id| id == "t-running")), "and took it out of the running one: {groups:?}");
}

#[gpui::test]
fn a_task_that_completes_leaves_the_running_group_and_appears_under_the_folded_group(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "rail-completes", W, H);
    assert!(h.has_text("In progress"), "a running group is drawn while the task runs");
    assert!(h.has_text("Sort the rail"), "the running task's row is drawn");
    assert!(!h.has_text("Close the report"), "the done group starts folded, so its rows are not drawn");

    h.fake.set_task_state("t-running", "closed", Some("completed"));
    h.tick();

    let groups = h.read(|s| s.state.rail_groups("harbor").iter().map(|(g, ts)| (*g, ts.iter().map(|t| t.id.clone()).collect::<Vec<_>>())).collect::<Vec<_>>());
    assert!(!groups.iter().any(|(g, ids)| *g == Group::InProgress && ids.iter().any(|id| id == "t-running")), "the completed task left the running group: {groups:?}");
    assert!(groups.iter().any(|(g, ids)| *g == Group::Done && ids.iter().any(|id| id == "t-running")), "it is in the done group: {groups:?}");
    assert!(!h.has_text("In progress"), "no running row is left, so the running group is not drawn: {}", h.text_snapshot());
    assert!(!h.has_text("Sort the rail"), "the folded done group draws none of its rows: {}", h.text_snapshot());

    let done_heading = h.bounds("group-done");
    let pin = h.bounds("rail-pinned");
    h.click("group-done");
    let today = h.bounds("day-today");
    let row = h.bounds("task-t-running");
    assert!(row.top() >= done_heading.bottom() - px(1.), "the completed task's row is under the done heading: row {row:?} heading {done_heading:?}");
    assert!(row.top() >= today.bottom() - px(1.), "it is under its local day's heading: row {row:?} day {today:?}");
    assert!(row.top() >= pin.bottom() - px(1.), "…and below the pinned group: row {row:?} pinned {pin:?}");
    assert_eq!(row.size.height, px(26.), "a done row stays one line");
}

#[gpui::test]
fn the_pinned_group_is_visible_without_scrolling_with_20_running_tasks_below(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "rail-pinned-20", W, H);
    for i in 1..=40 {
        h.fake.push_running_task("harbor", &format!("t-run-{i:02}"), &format!("Running task {i:02}"), &format!("2026-01-03T10:{i:02}:00Z"));
    }
    h.tick();

    let body = h.bounds("rail-body");
    let oldest = h.text_bounds("Running task 01").expect("the last of the twenty running rows is drawn");
    assert!(oldest.top() > body.bottom(), "the running rows push the last one below the fold: row {oldest:?} box {body:?}");

    let pin = h.bounds("rail-pinned");
    assert!(pin.bottom() <= body.top() + px(1.), "the pinned group sits above the scrolling list, not in it: pinned {pin:?} box {body:?}");
    let heading = h.text_bounds("Waiting for you").expect("the pinned group's heading is drawn");
    assert!(heading.top() >= pin.top() - px(1.) && heading.bottom() <= pin.bottom() + px(1.), "the heading is inside the pinned group: heading {heading:?} pinned {pin:?}");
    let waiting = h.bounds("task-t-waiting");
    assert!(waiting.top() >= pin.top() - px(1.) && waiting.bottom() <= pin.bottom() + px(1.), "the row that waits is inside the pinned group: row {waiting:?} pinned {pin:?}");
    assert!(waiting.top() >= px(0.) && waiting.bottom() <= px(H), "…and on screen without scrolling: row {waiting:?}");
}

#[gpui::test]
fn every_row_keeps_its_title_inside_the_rail(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "rail-grid", W, H);
    let long_title = "A title far longer than any rail can show in one line, every time, without fail, and still going";
    let now = chrono::Local::now().to_rfc3339();
    h.fake.push_running_task("harbor", "t-long", long_title, "2026-01-03T10:00:00Z");
    h.fake.push_task(json!({
        "id": "t-long-done", "project": "harbor", "title": long_title, "desc": "",
        "state": "closed", "close_state": "completed", "created_by": "host",
        "created_at": now, "modified_at": now
    }));
    h.tick();

    let rail_w = h.read(|s| s.state.rail_width());
    let rail_left = px(W - rail_w);
    let rail_right = px(W);
    for row in ["task-t-long", "task-t-running"] {
        let row = h.bounds(row);
        assert_eq!(row.size.height, px(26.), "a non-waiting row is one line");
    }
    h.click("group-done");
    let done = h.bounds("task-t-long-done");
    assert_eq!(done.size.height, px(26.), "even a done row is one line");
    let painted = h.painted();
    let cut = painted.iter().filter(|p| p.text.contains("far longer than any rail")).collect::<Vec<_>>();
    assert!(!cut.is_empty(), "the long titles are drawn:\n{}", h.text_snapshot());
    for p in cut {
        assert!(p.bounds.right() <= rail_right + px(1.), "a title's drawn text stays inside the rail: {:?} rail right {rail_right:?}", p.bounds);
    }
    for p in painted.iter().filter(|p| p.bounds.left() >= rail_left - px(1.)) {
        assert!(p.bounds.right() <= rail_right + px(1.), "rail text stays inside the rail: {:?} rail {rail_left:?}..{rail_right:?}", p.bounds);
    }
}

#[gpui::test]
fn the_selected_row_says_its_detail_and_no_other_row_does(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "rail-selected-detail", W, H);
    h.fake.push_running_task("harbor", "t-other", "Another running task", "2026-01-03T09:00:00Z");
    h.tick();
    assert!(!h.has_text("t-running ·"), "nothing is selected at start:\n{}", h.text_snapshot());

    h.click("task-t-running");
    let row = h.bounds("task-t-running");
    assert_eq!(row.size.height, px(46.), "the selected row says one more line");
    let detail = h.bounds("task-detail-t-running");
    let texts = texts_in(&mut h, detail);
    assert!(texts.iter().any(|t| t.starts_with("t-running ·")), "the detail starts with the id: {texts:?}");
    assert!(texts.iter().any(|t| t.contains("editing chat.rs")), "it names this step: {texts:?}");
    assert!(texts.iter().any(|t| t.contains("this turn")), "and this turn's time: {texts:?}");
    assert!(!h.has_text("t-other ·"), "a row that is not selected says no detail: {}", h.text_snapshot());
}

#[gpui::test]
fn the_group_headings_carry_counts_and_the_oldest_running_age(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "rail-headings", W, H);
    let running = h.bounds("group-in_progress");
    let texts = texts_in(&mut h, running);
    assert!(texts.iter().any(|t| t == "1"), "In progress says its count: {texts:?}");
    assert!(texts.iter().any(|t| t == "oldest 13 m"), "and the largest age in the group, in one unit: {texts:?}");
    let pin = h.bounds("rail-pinned");
    let titles = texts_in(&mut h, pin);
    assert!(titles.iter().any(|t| t == "Waiting for you") && titles.iter().any(|t| t == "1"), "Waiting for you says its count: {titles:?}");
    let done = h.bounds("group-done");
    let texts = texts_in(&mut h, done);
    assert!(texts.iter().any(|t| t == "Done") && texts.iter().any(|t| t == "2"), "Done says its count: {texts:?}");
}

#[gpui::test]
fn done_is_folded_by_day_and_a_day_with_nothing_is_not_drawn(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "rail-days", W, H);
    h.click("group-done");
    assert!(h.has_text("Today") && h.has_text("Earlier"), "the days that have rows are drawn: {}", h.text_snapshot());
    assert!(!h.has_text("Yesterday"), "the day with nothing is not: {}", h.text_snapshot());

    let yesterday = (chrono::Local::now() - chrono::Duration::days(1)).to_rfc3339();
    h.fake.push_task(json!({
        "id": "t-yesterday", "project": "harbor", "title": "Closed yesterday", "desc": "",
        "state": "closed", "close_state": "completed", "created_by": "host",
        "created_at": yesterday, "modified_at": yesterday
    }));
    h.tick();
    assert!(h.has_text("Yesterday"), "a task closed yesterday draws its day: {}", h.text_snapshot());
    let day = h.bounds("day-today");
    let texts = texts_in(&mut h, day);
    assert!(texts.iter().any(|t| t == "Today") && texts.iter().any(|t| t == "1"), "a day heading says its count: {texts:?}");
}

#[gpui::test]
fn earlier_stops_at_30_rows_and_show_more_extends_it(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "rail-earlier", W, H);
    for i in 1..=31 {
        let modified = (chrono::Local::now() - chrono::Duration::days(40) + chrono::Duration::seconds(i)).to_rfc3339();
        h.fake.push_task(json!({
            "id": format!("t-e{i:02}"), "project": "harbor", "title": format!("Earlier task {i:02}"), "desc": "",
            "state": "closed", "close_state": "completed", "created_by": "host",
            "created_at": modified, "modified_at": modified
        }));
    }
    h.tick();
    h.click("group-done");
    assert!(h.has_text("Show more"), "the earlier day has more than one page:\n{}", h.text_snapshot());
    assert!(h.has_text("Earlier task 31"), "the newest earlier row is on the first page: {}", h.text_snapshot());
    assert!(!h.has_text("Earlier task 01"), "the oldest is past the first page: {}", h.text_snapshot());

    let body = h.bounds("rail-body");
    h.wheel(body.center(), 80, 10.0);
    h.click("done-show-more");
    assert!(h.has_text("Earlier task 01"), "Show more extends the earlier day: {}", h.text_snapshot());
    assert!(!h.has_text("Show more"), "there is nothing left to show: {}", h.text_snapshot());
}

#[gpui::test]
fn same_title_done_rows_fold_into_one_row_with_both_ids_in_the_tooltip(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "rail-fold", W, H);
    let title = "Rounds interrupted by infrastructure resume";
    let now = chrono::Local::now();
    for (id, at) in [("t-retry-new", now + chrono::Duration::minutes(1)), ("t-retry-old", now)] {
        let at = at.to_rfc3339();
        h.fake.push_task(json!({
            "id": id, "project": "harbor", "title": title, "desc": "",
            "state": "closed", "close_state": "completed", "created_by": "host",
            "created_at": at, "modified_at": at
        }));
    }
    h.tick();
    h.click("group-done");
    assert_eq!(h.text_bounds_all(title).len(), 1, "the two rows are one:\n{}", h.text_snapshot());
    let folded = h.text_bounds("×2").unwrap_or_else(|| panic!("the folded row says its count:\n{}", h.text_snapshot()));
    let row = h.bounds("task-t-retry-new");

    h.mouse_move(row.center());
    h.pump();
    h.advance(600);
    let texts = h.texts();
    assert!(texts.iter().any(|t| t.contains("t-retry-new")) && texts.iter().any(|t| t.contains("t-retry-old")), "the tooltip carries both ids: {texts:?}");
    assert!(folded.right() <= row.right() + px(1.), "the ×N stays in the row: {folded:?} row {row:?}");
}

#[gpui::test]
fn a_tasks_owner_puts_the_bots_name_and_mark_on_its_row_and_a_creator_does_not(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "rail-bot", W, H);
    let now = chrono::Local::now().to_rfc3339();
    for (id, title, by, owner) in [
        ("t-bot", "Disk: worktree build output pruned", "nightwatch", Some("nightwatch")),
        ("t-created", "Opened by a bot, handed back to nobody", "nightwatch", None),
        ("t-session", "Opened from a session", "session:s-orca", None),
    ] {
        h.fake.push_task(json!({
            "id": id, "project": "harbor", "title": title, "desc": "",
            "state": "running", "created_by": by, "owner": owner, "created_at": now, "modified_at": now
        }));
    }
    h.tick();

    let bot = h.bounds("task-t-bot");
    let texts = texts_in(&mut h, bot);
    assert!(texts.iter().any(|t| t == "nightwatch ·"), "the owner leads its task: {texts:?}");
    assert_wears(&mut h, bot, "nightwatch", "its owner's row");
    let nightwatch = bot_look(&mut h, "nightwatch");
    let unowned = h.bounds("task-t-created");
    assert!(!h.painted_marks(&mark_name(nightwatch)).into_iter().any(|m| inside(m.bounds, unowned)), "a task nobody owns wears no bot's mark, yet {} is drawn in {:?}:\n{}", nightwatch.mark.name(), unowned, h.text_snapshot());

    for id in ["t-created", "t-session"] {
        let row = h.bounds(&format!("task-{id}"));
        let texts = texts_in(&mut h, row);
        assert!(!texts.iter().any(|t| t.contains("nightwatch")), "{id} has no bot prefix: {texts:?}");
        assert!(!texts.iter().any(|t| t.contains("session:")), "{id} does not print the raw creator: {texts:?}");
    }
}

#[gpui::test]
fn the_rails_running_row_is_one_line_until_it_is_selected(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "rail-live-step", W, H);
    let row = h.bounds("task-t-running");
    assert_eq!(row.size.height, px(26.), "a running row is one line");
    assert!(!h.has_text("editing chat.rs"), "the step word is not at rest:\n{}", h.text_snapshot());
    let right = texts_in(&mut h, row);
    assert!(right.iter().any(|t| t == "13 m"), "the age is the row's only time, in one unit (13 m, not 13 m 0 s): {right:?}");

    h.click("task-t-running");
    let row = h.bounds("task-t-running");
    let detail = h.bounds("task-detail-t-running");
    let texts = texts_in(&mut h, detail);
    assert!(texts.iter().any(|t| t.contains("editing chat.rs")), "the step is on the detail line, not beside the age: {texts:?}");
    assert!(texts.iter().any(|t| t.starts_with("t-running ·")), "with the id: {texts:?}");
    assert_eq!(row.size.height, px(46.), "the selected row has room for it");

    h.fake.push_running_task("harbor", "t-between", "Between rounds", "2026-01-03T10:00:00Z");
    h.tick();
    assert!(!h.has_text("thinking"), "no step is invented for a task that is not in a round: {}", h.text_snapshot());
}

#[gpui::test]
fn the_task_rail_draws_queued_tasks_apart_from_the_running_ones_in_queue_order(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "rail-queue", W, H);
    h.fake.push_queued_task("harbor", "t-q3", "Third in the line", "nightwatch", 3, 1, 1, "2026-12-08T20:14:00Z");
    h.fake.push_queued_task("harbor", "t-q1", "First in the line", "nightwatch", 1, 1, 1, "2026-12-08T20:14:00Z");
    h.fake.push_queued_task("harbor", "t-q2", "Second in the line", "nightwatch", 2, 1, 1, "2026-12-08T20:14:00Z");
    h.tick();

    let queue = h.bounds("group-queued");
    let running = h.bounds("group-in_progress");
    assert!(queue.bottom() <= running.top() + px(1.), "the queue has its own heading above the running group: queue {queue:?} running {running:?}");
    let first = h.bounds("task-t-q1");
    let second = h.bounds("task-t-q2");
    let third = h.bounds("task-t-q3");
    assert!(first.top() < second.top() && second.top() < third.top(), "the rows read in the order they will start, not the order they arrived: {first:?} {second:?} {third:?}");
    assert_eq!(first.size.height, px(46.), "a queued row says what holds it on its second line");

    let groups = h.read(|s| s.state.rail_groups("harbor").iter().map(|(g, ts)| (*g, ts.iter().map(|t| t.id.clone()).collect::<Vec<_>>())).collect::<Vec<_>>());
    let in_group = |g: Group| groups.iter().find(|(gg, _)| *gg == g).map(|(_, ids)| ids.clone()).unwrap_or_default();
    assert_eq!(in_group(Group::Queued), vec!["t-q1", "t-q2", "t-q3"], "the model's queue is in place order: {groups:?}");
    assert!(!in_group(Group::InProgress).iter().any(|id| id.starts_with("t-q")), "no queued task is drawn among the running ones: {groups:?}");

    for (id, place) in [("task-t-q1", "1st"), ("task-t-q2", "2nd"), ("task-t-q3", "3rd")] {
        let texts = texts_at(&mut h, id);
        let place_line = strings::tf("rail.queue_place", &[("place", place)]);
        assert!(texts.iter().any(|t| t == &place_line), "{id} says its place ({place_line}): {texts:?}");
        assert!(texts.iter().any(|t| t.contains("1 running, at most 1")), "{id} says what holds it: {texts:?}");
    }
    assert!(!h.has_text("Working"), "a queued row never reads as the running word:\n{}", h.text_snapshot());
}
