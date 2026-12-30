#[gpui::test]
fn a_row_in_the_rail_says_what_its_landing_could_not_bring_along(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "rail-row-warning", W, H);
    let now = chrono::Local::now().to_rfc3339();
    h.fake.push_task(json!({
        "id": "t-left-behind", "project": "harbor", "title": "Land the fix", "desc": "",
        "state": "closed", "close_state": "completed", "created_by": "host",
        "created_at": now, "modified_at": now,
        "warnings": ["app: main checkout NOT refreshed: the checkout has uncommitted work (staged changes); the checkout is 2 landing(s) behind; run `git -C /w/app reset --hard main` after checking `git status`"],
    }));
    h.tick();
    h.click("group-done");

    let row = h.bounds("task-t-left-behind");
    assert_eq!(row.size.height, px(46.), "a row with something to warn about is a two-line row: {row:?}");
    let said = h.bounds("task-warning-t-left-behind");
    assert!(said.top() >= row.top() && said.bottom() <= row.bottom() + px(1.) && said.left() >= row.left() && said.right() <= row.right() + px(1.), "the warning's line is inside the task's own row: line {said:?} row {row:?}");
    assert!(h.has_text("main checkout NOT refreshed") && h.has_text("the checkout is 2 landing(s) behind"), "the row says what the landing could not bring along:\n{}", h.text_snapshot());
    assert_eq!(h.bounds("task-t-running").size.height, px(26.), "a row with nothing to warn about is still one line");
}

#[gpui::test]
fn a_waiting_row_says_its_reason_and_the_action_its_task_view_offers(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "rail-waiting-reason", W, H);
    let reason = "stalled for 300 s: no model call or tool result";
    h.fake.push_stalled_task("t-stalled", "harbor", reason);
    h.tick();

    let row = h.bounds("task-t-stalled");
    assert_eq!(row.size.height, px(46.), "a waiting row says one more line");
    let said = h.text_bounds(reason).unwrap_or_else(|| panic!("the reason line is drawn:\n{}", h.text_snapshot()));
    assert!(said.top() >= row.top() - px(1.) && said.bottom() <= row.bottom() + px(1.), "the reason is inside its row: reason {said:?} row {row:?}");
    let action = h.bounds("task-action-t-stalled");
    assert!(action.top() >= said.top() - px(2.) && action.bottom() <= said.bottom() + px(2.), "the one action is on the reason line: action {action:?} reason {said:?}");

    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-stalled".into())));
    h.pump();
    let before = h.effects().len();
    h.click("task-continue");
    let view_sent = h.effects()[before..].iter().any(|e| matches!(e, Effect::Continue(id) if id == "t-stalled"));
    assert!(view_sent, "the task view's button continues the task: {:?}", &h.effects()[before..]);

    let before = h.effects().len();
    h.click("task-action-t-stalled");
    let rail_sent = h.effects()[before..].iter().any(|e| matches!(e, Effect::Continue(id) if id == "t-stalled"));
    assert!(rail_sent, "the rail's link sends the same message the task view's button does: {:?}", &h.effects()[before..]);
}

#[gpui::test]
fn a_blocked_agent_row_says_answer_while_its_reason_line_shows_the_summary(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "rail-answer", W, H);
    let summary = "Could not choose between the two layouts.";
    h.fake.push_blocked_task("t-blocked", "harbor", summary, &["Which way?"]);
    h.tick();

    let row = h.bounds("task-t-blocked");
    assert_eq!(row.size.height, px(46.), "a waiting row is the one two-line row");
    let texts = texts_in(&mut h, row);
    assert!(texts.iter().any(|t| t == strings::t("rail.wait.answer")), "the right slot says answer: {texts:?}");
    assert!(!texts.iter().any(|t| t == strings::t("rail.wait.stopped")), "…never stopped: {texts:?}");
    assert!(texts.iter().any(|t| t.contains(summary)), "the reason line says the agent's summary: {texts:?}");
    assert!(!texts.iter().any(|t| t.contains("Open questions:")), "the machine list is not on the row: {texts:?}");
}

#[gpui::test]
fn a_waiting_rows_reason_and_action_are_separate_pieces_on_one_line_and_the_action_continues(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "rail-waiting-apart", W, H);
    h.fake.push_blocked_task("t-apart", "harbor", "the round stopped without a tool result", &["Which way?"]);
    h.tick();

    let row = h.bounds("task-t-apart");
    assert_eq!(row.size.height, px(46.), "at the default rail the reason and its action share the one 16 px line: {row:?}");
    let said = h.text_bounds("run_agent ended").unwrap_or_else(|| panic!("the reason is drawn:\n{}", h.text_snapshot()));
    let action = h.bounds("task-action-t-apart");
    assert!(said.right() <= action.left() - px(1.), "the action is beside the reason, never over it: reason {said:?} action {action:?}");
    assert_eq!(action.top(), said.top(), "the action is on the reason's own line: action {action:?} reason {said:?}");
    assert!(said.left() >= row.left() && action.right() <= row.right() - px(1.), "both pieces are inside the row: reason {said:?} action {action:?} row {row:?}");
    let whole = h.text_width(strings::t("task.continue"), 12.);
    assert!(action.size.width >= whole - px(1.), "the action's word is drawn whole: action {action:?} word {whole:?}");

    let title = h.text_bounds("Ship the divider").unwrap_or_else(|| panic!("the title is drawn:\n{}", h.text_snapshot()));
    let wait = h.text_bounds(strings::t("rail.wait.answer")).unwrap_or_else(|| panic!("the wait word is drawn:\n{}", h.text_snapshot()));
    assert!(title.right() <= wait.left() - px(1.), "the title ends before the wait word, never under it: title {title:?} wait {wait:?}");
    assert!(title.size.width >= px(96.), "the title keeps a readable prefix: title {title:?}");

    let before = h.effects().len();
    h.click("task-action-t-apart");
    let effects = h.effects()[before..].to_vec();
    assert!(effects.iter().any(|e| matches!(e, Effect::Continue(id) if id == "t-apart")), "the action continues the task: {effects:?}");
    assert!(!effects.iter().any(|e| matches!(e, Effect::LoadTask(id) if id == "t-apart")), "the press stops at the action and does not select the task: {effects:?}");
    assert_eq!(h.read(|s| s.state.rail_selected.clone()), None, "the action's press left the selection alone");

    let before = h.effects().len();
    h.click_at(said.center());
    assert_eq!(h.read(|s| s.state.rail_selected.clone()), Some("t-apart".to_owned()), "the rest of the row still selects the task");
    let effects = h.effects()[before..].to_vec();
    assert!(effects.iter().any(|e| matches!(e, Effect::LoadTask(id) if id == "t-apart")), "and opens it: {effects:?}");
}

#[gpui::test]
fn a_waiting_rows_approve_action_sends_the_approval_and_leaves_the_row_unselected(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "rail-waiting-approve", W, H);
    let reason = "every check is green; the landing waits for your approval";
    h.fake.push_task(json!({
        "id": "t-approve", "project": "harbor", "title": "Land the rail fix", "desc": "",
        "state": "awaiting_ruling", "workflow": "quickdev", "created_by": "host",
        "created_at": "2026-01-03T10:00:00Z", "modified_at": "2026-01-03T10:00:00Z",
        "reason": reason,
        "approval": {"required": true, "waiting": true, "waiting_for": "approval", "changes": [], "verifications": [{"id": "control-tests", "status": "green"}]}
    }));
    h.tick();

    let row = h.bounds("task-t-approve");
    let said = h.text_bounds(reason).unwrap_or_else(|| panic!("the reason is drawn:\n{}", h.text_snapshot()));
    let action = h.bounds("task-action-t-approve");
    assert!(said.right() <= action.left() - px(1.), "the approve sits beside the reason, never over it: reason {said:?} action {action:?}");
    assert_eq!(action.top(), said.top(), "the approve is on the reason's own line: action {action:?} reason {said:?}");
    assert!(said.left() >= row.left() && action.right() <= row.right() - px(1.), "both pieces are inside the row: reason {said:?} action {action:?} row {row:?}");
    let whole = h.text_width(strings::t("task.approve"), 12.);
    assert!(action.size.width >= whole - px(1.), "the approve's word is drawn whole: action {action:?} word {whole:?}");

    let title = h.text_bounds("Land the rail fix").unwrap_or_else(|| panic!("the title is drawn:\n{}", h.text_snapshot()));
    let wait = h.text_bounds(strings::t("rail.wait.merge")).unwrap_or_else(|| panic!("the wait word is drawn:\n{}", h.text_snapshot()));
    assert!(title.right() <= wait.left() - px(1.), "the title ends before the wait word, never under it: title {title:?} wait {wait:?}");

    let before = h.effects().len();
    h.click("task-action-t-approve");
    let effects = h.effects()[before..].to_vec();
    assert!(effects.iter().any(|e| matches!(e, Effect::Approve(id) if id == "t-approve")), "the action lands the task: {effects:?}");
    assert!(!effects.iter().any(|e| matches!(e, Effect::LoadTask(id) if id == "t-approve")), "the press stops at the action and does not select the task: {effects:?}");
    assert_eq!(h.read(|s| s.state.rail_selected.clone()), None, "the action's press left the selection alone");
}

#[gpui::test]
fn a_long_reason_and_a_long_action_word_never_share_the_line(cx: &mut TestAppContext) {
    let word = "Continue with another round";
    let _written = strings::rewrite("task.continue", word);
    let mut h = Harness::open(cx, "rail-waiting-long-word", W, H);
    let summary = "the round stopped after 300 s without a model call or a tool result, and this sentence is long enough that no line of the rail can hold it beside an action word";
    let reason = format!("run_agent ended with status \"blocked\": {summary}\nOpen questions:\n- Which way?");
    h.fake.push_task(json!({
        "id": "t-word", "project": "harbor", "title": "A row whose action word is long", "desc": "",
        "state": "awaiting_ruling", "workflow": "quickdev", "created_by": "host",
        "created_at": "2026-01-03T10:00:00Z", "modified_at": "2026-01-03T10:00:00Z",
        "reason": reason,
        "approval": {"required": true, "waiting": true, "waiting_for": "round", "changes": [], "verifications": []}
    }));
    h.tick();
    assert_eq!(strings::t("task.continue"), word, "the row's action word is the long one this test wrote");

    let whole = h.text_width(word, 12.);
    let row = h.bounds("task-t-word");
    let said = h.text_bounds(summary).unwrap_or_else(|| panic!("the reason is drawn:\n{}", h.text_snapshot()));
    let pressed = h.text_bounds(word).unwrap_or_else(|| panic!("the long action word is drawn:\n{}", h.text_snapshot()));
    let action = h.bounds("task-action-t-word");
    assert!(action.size.width >= whole - px(1.), "at the default rail the long action word is drawn whole: action {action:?} word {whole:?}");
    assert!(pressed.left() >= action.left() && pressed.right() <= action.right() + px(1.), "the word sits inside its action: word {pressed:?} action {action:?}");
    assert!(not_over(said, action), "the long action word never sits over the reason at the default rail: reason {said:?} action {action:?}");
    assert!(said.left() >= row.left() && action.right() <= row.right() - px(9.), "both pieces are inside the row: reason {said:?} action {action:?} row {row:?}");

    h.dispatch(Msg::RailResize(360.0, W));
    h.tick();
    assert_eq!(h.read(|s| s.state.rail_width()), 360.0);

    let row = h.bounds("task-t-word");
    let said = h.text_bounds(summary).unwrap_or_else(|| panic!("the reason is drawn at 360:\n{}", h.text_snapshot()));
    let action = h.bounds("task-action-t-word");
    assert!(row.size.height > px(46.), "at 360 the row grows instead of truncating the reason or the long action word: {row:?}");
    assert!(said.bottom() <= action.top() - px(1.), "the long action word moves to its own line under the reason, so neither is drawn over the other: reason {said:?} action {action:?}");
    assert!(action.size.width >= whole - px(1.), "the long action word is still drawn whole at 360: action {action:?} word {whole:?}");
    assert!(action.left() >= said.left() && action.right() <= row.right() - px(9.), "the action stays inside the row: action {action:?} row {row:?}");
    assert!(said.left() >= row.left() && said.right() <= row.right(), "the reason stays inside its row: reason {said:?} row {row:?}");
    assert!(said.size.width >= px(240.), "the reason keeps a readable line of its own: {said:?}");
    assert_eq!(said.size.height, px(16.), "the reason is one 16 px line: {said:?}");
    assert_eq!(action.size.height, px(16.), "the action is one 16 px line: {action:?}");

    let before = h.effects().len();
    h.click("task-action-t-word");
    let effects = h.effects()[before..].to_vec();
    assert!(effects.iter().any(|e| matches!(e, Effect::Continue(id) if id == "t-word")), "the long action still continues the task: {effects:?}");
    assert!(!effects.iter().any(|e| matches!(e, Effect::LoadTask(id) if id == "t-word")), "the press stops at the action and does not select the task: {effects:?}");
    assert_eq!(h.read(|s| s.state.rail_selected.clone()), None, "the action's press left the selection alone");
}

fn not_over(a: Bounds<Pixels>, b: Bounds<Pixels>) -> bool {
    [a.right() <= b.left() - px(1.), a.bottom() <= b.top() - px(1.), b.right() <= a.left() - px(1.), b.bottom() <= a.top() - px(1.)].into_iter().any(|apart| apart)
}

#[gpui::test]
fn a_long_reason_at_the_narrowest_rail_moves_the_action_to_its_own_line(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "rail-waiting-narrow", W, H);
    let summary = "the round stopped after 300 s without a model call or a tool result, and this sentence is long enough that it cannot fit beside the action at the narrowest rail";
    let reason = format!("run_agent ended with status \"blocked\": {summary}\nOpen questions:\n- Which way?");
    let title = "A very long task title that cannot fit in the rail beside the wait word at three hundred and sixty pixels";
    h.fake.push_task(json!({
        "id": "t-narrow", "project": "harbor", "title": title, "desc": "",
        "state": "awaiting_ruling", "workflow": "quickdev", "created_by": "host",
        "created_at": "2026-01-03T10:00:00Z", "modified_at": "2026-01-03T10:00:00Z",
        "owner": "an-extremely-long-bot-name-for-the-rail",
        "reason": reason,
        "approval": {"required": true, "waiting": true, "waiting_for": "round", "changes": [], "verifications": []}
    }));
    h.dispatch(Msg::RailResize(360.0, W));
    h.tick();
    assert_eq!(h.read(|s| s.state.rail_width()), 360.0);

    let row = h.bounds("task-t-narrow");
    assert!(row.size.height > px(46.), "the row grew instead of truncating the reason or the action: {row:?}");
    let said = h.text_bounds(summary).unwrap_or_else(|| panic!("the reason is drawn:\n{}", h.text_snapshot()));
    let action = h.bounds("task-action-t-narrow");
    assert!(said.bottom() <= action.top() - px(1.), "the action moved to its own line below the reason, so neither is drawn over the other: reason {said:?} action {action:?}");
    assert!(said.size.width >= px(240.), "the reason keeps a readable line of its own: {said:?}");
    assert!(said.left() >= row.left() && action.right() <= row.right() - px(1.), "both pieces are inside the row: reason {said:?} action {action:?} row {row:?}");
    let whole = h.text_width(strings::t("task.continue"), 12.);
    assert!(action.size.width >= whole - px(1.), "the action's word is drawn whole on its own line: action {action:?} word {whole:?}");

    let title_box = h.text_bounds(title).unwrap_or_else(|| panic!("the title is drawn:\n{}", h.text_snapshot()));
    let wait = h.text_bounds(strings::t("rail.wait.answer")).unwrap_or_else(|| panic!("the wait word is drawn:\n{}", h.text_snapshot()));
    assert!(title_box.right() <= wait.left() - px(1.), "the title ends before the wait word, never under it: title {title_box:?} wait {wait:?}");
    assert!(title_box.size.width >= px(96.), "the title keeps a readable prefix, not a stub: {title_box:?}");
    let prefix = h.text_bounds("an-extremely-long-bot-name-for-the-rail").unwrap_or_else(|| panic!("the bot's name is drawn:\n{}", h.text_snapshot()));
    assert!(prefix.right() <= title_box.left() + px(1.), "the bot's name yields the room to the title: prefix {prefix:?} title {title_box:?}");
    assert!(prefix.left() >= row.left() && prefix.right() <= row.right() - px(1.), "the bot's name stays inside the row: {prefix:?} row {row:?}");

    let before = h.effects().len();
    h.click("task-action-t-narrow");
    assert!(h.effects()[before..].iter().any(|e| matches!(e, Effect::Continue(id) if id == "t-narrow")), "the action still continues the task: {:?}", &h.effects()[before..]);
}

#[gpui::test]
fn a_waiting_rows_action_and_reason_never_come_together_at_any_rail_width(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "rail-waiting-widths", W, H);
    let summary = "the round gave up after 300 s without a model call or a tool result, and this sentence is long enough that it cannot fit beside the action at any rail a person drags to";
    let reason = format!("run_agent ended with status \"blocked\": {summary}\nOpen questions:\n- Which way?");
    let title = "A very long task title that cannot fit in the rail beside the wait word at every width a person can drag the divider to";
    h.fake.push_task(json!({
        "id": "t-widths", "project": "harbor", "title": title, "desc": "",
        "state": "awaiting_ruling", "workflow": "quickdev", "created_by": "host",
        "created_at": "2026-01-03T10:00:00Z", "modified_at": "2026-01-03T10:00:00Z",
        "owner": "an-extremely-long-bot-name-for-the-rail",
        "reason": reason,
        "approval": {"required": true, "waiting": true, "waiting_for": "round", "changes": [], "verifications": []}
    }));
    let stalled_reason = "run_agent ended with status \"failed\": the model provider's usage limit, which resets in three hours";
    h.fake.push_stalled_task("t-stalled", "harbor", stalled_reason);
    h.tick();

    for width in [360., 372., 380., 420., 480., 560., 640., 760., 960.] {
        h.dispatch(Msg::RailResize(width, W));
        h.tick();
        assert_eq!(h.read(|s| s.state.rail_width()), width, "the rail is at the width asked");
        assert_waiting_row_apart(&mut h, width, "t-widths", summary, title, "rail.wait.answer");
        assert_waiting_row_apart(&mut h, width, "t-stalled", stalled_reason, "Chat pane: the newest message above the composer", "rail.wait.stopped");
    }
}

fn assert_waiting_row_apart(h: &mut Harness, width: f32, id: &str, reason: &str, title: &str, word: &str) {
    let row = h.bounds(&format!("task-{id}"));
    let said = h.text_bounds(reason).unwrap_or_else(|| panic!("the reason of {id} is drawn at {width}:\n{}", h.text_snapshot()));
    let action = h.bounds(&format!("task-action-{id}"));
    assert!(said.left() >= row.left() && said.right() <= row.right(), "the reason of {id} is inside its row at {width}: reason {said:?} row {row:?}");
    assert!(action.left() >= row.left() && action.right() <= row.right() - px(9.), "the action of {id} is inside its row's padding at {width}: action {action:?} row {row:?}");
    let whole = h.text_width(strings::t("task.continue"), 12.);
    assert!(action.size.width >= whole - px(1.), "the action's word of {id} is drawn whole at {width}: action {action:?} word {whole:?}");
    let beside = said.right() <= action.left() - px(1.);
    let below = said.bottom() <= action.top() - px(1.);
    assert!(beside || below, "the action of {id} is beside the reason or under it, never over it, at {width}: reason {said:?} action {action:?}");
    if below {
        assert!(said.size.width >= px(240.), "the reason of {id} keeps a readable line of its own at {width}: {said:?}");
    }
    let title_box = h.text_bounds(title).unwrap_or_else(|| panic!("the title of {id} is drawn at {width}:\n{}", h.text_snapshot()));
    let wait = h.text_bounds(strings::t(word)).unwrap_or_else(|| panic!("the wait word of {id} is drawn at {width}:\n{}", h.text_snapshot()));
    assert!(title_box.right() <= wait.left() - px(1.), "the title of {id} ends before its wait word, never under it, at {width}: title {title_box:?} wait {wait:?}");
    assert!(title_box.size.width >= px(96.), "the title of {id} keeps a readable prefix at {width}: {title_box:?}");
    assert!(wait.right() <= row.right(), "the wait word of {id} stays inside its row at {width}: wait {wait:?} row {row:?}");
    assert_eq!(said.size.height, px(16.), "the reason of {id} is one 16 px line at {width}: {said:?}");
    assert_eq!(action.size.height, px(16.), "the action of {id} is one 16 px line at {width}: {action:?}");
}

#[gpui::test]
fn a_waiting_row_with_a_reason_and_no_action_keeps_its_one_reason_line(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "rail-waiting-no-action", W, H);
    let reason = "a person must look at this one before anything else happens";
    h.fake.push_task(json!({
        "id": "t-note", "project": "harbor", "title": "A row with nothing to press", "desc": "",
        "state": "awaiting_ruling", "workflow": "quickdev", "created_by": "host",
        "created_at": "2026-01-03T10:00:00Z", "modified_at": "2026-01-03T10:00:00Z",
        "reason": reason,
        "approval": {"required": true, "waiting": false, "changes": [], "verifications": []}
    }));
    h.tick();

    let row = h.bounds("task-t-note");
    assert_eq!(row.size.height, px(46.), "a row with no action keeps today's two lines: {row:?}");
    assert!(h.bounds_or_none("task-action-t-note").is_none(), "no action is drawn");
    let said = h.text_bounds(reason).unwrap_or_else(|| panic!("the reason is drawn:\n{}", h.text_snapshot()));
    assert_eq!(said.left(), row.left() + px(30.), "the reason starts after the mark's column and the row's border: {said:?} {row:?}");
    assert_eq!(said.right(), row.right() - px(10.), "and takes the whole line to the row's padding, with no action beside it: {said:?} {row:?}");
    assert_eq!(said.size.height, px(16.), "one 16 px line, as before: {said:?}");
}
