#[gpui::test]
fn a_tasks_id_is_drawn_beside_its_title_in_the_rail_and_in_the_detail_header(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-id-shown", W, H);
    let id = "261211-M1v7";
    let title = "Name the task's id on screen";
    h.fake.push_task(json!({
        "id": id, "project": "harbor", "title": title, "desc": "",
        "state": "awaiting_ruling", "workflow": "quickdev", "created_by": "host",
        "created_at": "2026-01-03T10:00:00Z", "modified_at": "2026-01-03T10:00:00Z",
        "approval": {"required": true, "waiting": true, "waiting_for": "round", "changes": [], "verifications": []}
    }));
    h.tick();

    let row = h.bounds(&format!("task-{id}"));
    assert_eq!(row.size.height, px(46.), "a waiting row keeps its two lines: {row:?}");
    let shown = h.text_bounds(id).unwrap_or_else(|| panic!("the row says the task's id:\n{}", h.text_snapshot()));
    let said = h.text_bounds(title).unwrap_or_else(|| panic!("the row says the title:\n{}", h.text_snapshot()));
    assert!(shown.top() >= row.top() - px(1.) && shown.bottom() <= row.bottom() + px(1.), "the id is inside its row: id {shown:?} row {row:?}");
    assert!(said.left() < shown.left(), "the title comes first and the id follows it: title {said:?} id {shown:?}");
    assert!((said.top() - shown.top()).abs() <= px(2.), "the id shares the title's line: title {said:?} id {shown:?}");
    assert!(shown.size.height <= px(18.) && said.size.height >= shown.size.height, "the id is the smaller, quieter piece: title {said:?} id {shown:?}");

    open_task_tab(&mut h, id);
    let band = h.bounds("task-verdict");
    let box_id = h.bounds("task-id");
    let box_title = h.bounds("task-title");
    let line = h.bounds("task-state");
    assert!(box_id.top() >= band.top() - px(1.) && box_id.bottom() <= band.bottom() + px(1.), "the id is in the band: id {box_id:?} band {band:?}");
    assert!(box_title.top() >= line.bottom() - px(1.) && box_id.top() >= box_title.bottom() - px(1.), "the standing line, then the title on its own line, then the id's: line {line:?} title {box_title:?} id {box_id:?}");
    assert!((box_title.left() - box_id.left()).abs() <= px(1.), "the id starts at the title's left edge, on the line beneath it: title {box_title:?} id {box_id:?}");
    assert!((box_title.center().y - box_id.center().y).abs() >= px(8.), "the id is never on the title's line: title {box_title:?} id {box_id:?}");
    let painted = h.painted();
    let shown = painted.iter().find(|p| p.text.trim() == id).unwrap_or_else(|| panic!("the header says the task's id:\n{}", h.text_snapshot()));
    assert_eq!(shown.family.to_string(), "Menlo", "the id reads as an id");
    assert_eq!(shown.colour, Some(h.read(|s| s.theme.muted)), "the id is quiet");
    assert!(shown.bounds.size.height <= px(18.), "the id is small: {shown:?}");
    let said = painted.iter().find(|p| p.text.trim() == title).unwrap_or_else(|| panic!("the header says the title:\n{}", h.text_snapshot()));
    assert!(said.bounds.size.height >= shown.bounds.size.height, "the title keeps its own size: title {said:?} id {shown:?}");
    let row = h.bounds(&format!("task-{id}"));
    assert_eq!(row.size.height, px(46.), "the rail's row did not grow a line for the id: {row:?}");

    h.resize(1100., H);
    h.dispatch(Msg::RailResize(2000.0, 1100.0));
    h.tick();
    let band = h.bounds("task-verdict");
    let box_id = h.bounds("task-id");
    let box_title = h.bounds("task-title");
    assert!(box_id.right() <= band.right() + px(1.), "the id stays inside the band at the narrowest window: id {box_id:?} band {band:?}");
    assert!(box_title.size.width >= px(96.), "the title keeps a readable prefix there: {box_title:?}");
}

#[gpui::test]
fn the_detail_headers_title_and_id_are_selectable_and_copyable(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-id-select", W, H);
    let id = "261211-M1v7";
    let title = "Name the task's id on screen";
    h.fake.push_task(json!({
        "id": id, "project": "harbor", "title": title, "desc": "",
        "state": "awaiting_ruling", "workflow": "quickdev", "created_by": "host",
        "created_at": "2026-01-03T10:00:00Z", "modified_at": "2026-01-03T10:00:00Z",
        "approval": {"required": true, "waiting": true, "waiting_for": "round", "changes": [], "verifications": []}
    }));
    h.tick();
    open_task_tab(&mut h, id);

    let registered = h.read(|s| s.detail_selection.borrow().registered());
    let said: Vec<String> = registered.iter().map(|(_, text)| text.to_string()).collect();
    assert_eq!(said, vec![title.to_owned(), id.to_owned()], "the header's title and id are registered as selectable text: {registered:?}");

    let box_id = h.bounds("task-id");
    h.drag(point(box_id.left() + px(1.), box_id.center().y), point(box_id.right() - px(1.), box_id.center().y));
    let range = h.read(|s| s.detail_selection.borrow().range);
    assert!(range.is_some_and(|r| !r.is_empty()), "a drag over the id leaves a selection: {range:?}");
    h.keys("cmd-c");
    assert_eq!(h.clipboard_text().as_deref(), Some(id), "the copy takes the id the drag covered");

    let box_title = h.bounds("task-title");
    h.drag(point(box_title.left() + px(1.), box_title.center().y), point(box_title.right() - px(1.), box_title.center().y));
    h.keys("cmd-c");
    assert_eq!(h.clipboard_text().as_deref(), Some(title), "a drag over the title copies the whole title");

    h.double_click_at(point(box_title.left() + px(8.), box_title.center().y));
    let range = h.read(|s| s.detail_selection.borrow().range);
    assert!(range.is_some_and(|r| !r.is_empty()), "a double click on the title takes a word: {range:?}");
    h.keys("cmd-c");
    assert_eq!(h.clipboard_text().as_deref(), Some("Name"), "the word under the pointer");

    h.double_click_at(box_id.center());
    h.keys("cmd-c");
    assert_eq!(h.clipboard_text().as_deref(), Some(id), "a double click on the id takes the whole id as one word");

    h.click_at(point(box_title.left() + px(8.), box_title.center().y));
    assert_eq!(h.read(|s| s.detail_selection.borrow().range), None, "a plain click leaves no selection");
}

#[gpui::test]
fn selecting_text_in_the_detail_leaves_the_rows_buttons_and_tabs_working(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-id-controls", W, H);
    h.fake.push_running_task("harbor", "t-running-2", "Another running task", "2026-01-03T09:00:00Z");
    h.tick();
    open_running_task(&mut h);
    let box_title = h.bounds("task-title");
    h.drag(point(box_title.left() + px(1.), box_title.center().y), point(box_title.left() + px(40.), box_title.center().y));
    assert!(h.read(|s| s.detail_selection.borrow().range).is_some_and(|r| !r.is_empty()), "the drag over the title selected text");

    h.click("task-t-running-2");
    assert_eq!(h.read(|s| s.state.active_of("harbor").key()), "task:t-running-2", "a row of the list still opens its task");
    h.click("task-tab-steps");
    assert!(pane_shown(&mut h, TaskPane::Steps), "a tab of the detail still answers:\n{}", h.text_snapshot());
    h.click("task-cancel");
    let effects = h.effects();
    assert!(effects.iter().any(|e| matches!(e, Effect::CancelTask(id) if id == "t-running-2")), "the detail's button still works: {effects:?}");
    assert!(h.read(|s| s.detail_selection.borrow().range).is_none(), "a press on a control left no selection behind");
}

#[gpui::test]
fn a_long_title_never_pushes_the_id_or_the_owner_off_their_own_line(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-long-title", W, H);
    let id = "261213-gXTX";
    let title = "Make the divider between the centre and the rail follow the mouse and keep the width it was left at, write the width once the drag ends rather than on every move, and keep every word of the interface in the string table while the review runs beside the suite";
    let mut row = task_row(id, title, "verifying", Some("nightwatch"));
    row["approval"] = json!({"required": true, "waiting": false, "changes": [], "verifications": [{"id": "control-tests", "repo": "sandbar", "status": ""}]});
    push_task(&mut h, row);
    open_task_tab(&mut h, id);

    let band = h.bounds("task-verdict");
    let box_title = h.bounds("task-title");
    let box_id = h.bounds("task-id");
    let owner = h.bounds("task-owner");
    let whole = h.text_width(title, f32::from(sandbar_ui::ui::kit::TYPE_BODY));
    assert!(whole > box_title.size.width, "the premise: the title is longer than its line: {whole:?} line {box_title:?}");
    assert!(box_title.size.height > sandbar_ui::ui::kit::LINE_BODY && box_title.size.height % sandbar_ui::ui::kit::LINE_BODY == px(0.), "a title longer than its line wraps on its own line, one line height per row: {box_title:?}");
    assert!(box_id.top() >= box_title.bottom() - px(1.) && owner.top() >= box_title.bottom() - px(1.), "the id and the owner are beneath the title's last line, on a line of their own: title {box_title:?} id {box_id:?} owner {owner:?}");
    assert!((box_id.left() - box_title.left()).abs() <= px(1.), "the id starts where the title starts, never at the title's end: title {box_title:?} id {box_id:?}");
    assert!((owner.center().y - box_id.center().y).abs() <= px(2.) && owner.left() > box_id.right(), "the owner follows the id on that line: id {box_id:?} owner {owner:?}");
    assert!(box_title.right() <= band.right() + px(1.) && owner.right() <= band.right() + px(1.) && owner.bottom() <= band.bottom() + px(1.), "…and nothing leaves the band: band {band:?}");
    assert!(band.size.height > sandbar_ui::ui::kit::BAND_QUIET_HEIGHT, "the band grew a line for the wrapped title: {band:?}");
    h.drag(point(box_title.left() + px(1.), box_title.top() + px(2.)), point(box_title.right() - px(1.), box_title.bottom() - px(2.)));
    h.keys("cmd-c");
    assert_eq!(h.clipboard_text().as_deref(), Some(title), "every word of the title is on screen: a drag over its lines takes them all");
    assert_wears(&mut h, owner, "nightwatch", "the owner's line under a long title");
}
