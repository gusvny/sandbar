fn no_window_notice(h: &mut Harness, what: &str) {
    assert!(h.read(|s| s.state.notice.is_none()), "{what}: state.notice is None");
    assert!(!h.has_text(strings::t("notice.dismiss")), "{what}: no card offers a Dismiss\n{}", h.text_snapshot());
    assert!(h.bounds_or_none("app-notice").is_none(), "{what}: no notice card is on screen\n{}", h.text_snapshot());
}

fn open_a_task(h: &mut Harness, id: &str, title: &str) {
    push_task(h, task_row(id, title, "pending", None));
    h.dispatch(Msg::OpenSheet(Sheet::NewTask { title: title.into(), desc: String::new(), workflow: Some("quickdev".into()), error: None }));
    let task: sandbar_ui::model::Task = serde_json::from_value(task_row(id, title, "pending", None)).unwrap();
    h.dispatch(Msg::TaskCreated(Ok(task)));
    assert!(matches!(h.read(|s| s.state.active_of("harbor")), CentreTab::Task(open) if open == id) && h.read(|s| s.state.sheet.is_none()), "the opened task is the tab and the sheet closed: that is the confirmation");
}

#[gpui::test]
fn a_landing_a_continue_and_a_cancel_leave_no_window_notice(cx: &mut TestAppContext) {
    let stall = "stalled for 300 s: no model call or tool result";
    let mut h = Harness::open(cx, "notice-decisions", W, H);
    h.fake.push_stalled_task("t-stalled", "harbor", stall);
    h.fake.push_clean_task("t-clean", "harbor");
    h.fake.push_reworking_task("t-rework", "harbor");
    h.tick();
    let asked = |h: &mut Harness, route: &str| h.fake.requests().iter().any(|r| r == &format!("POST /v1/tasks/{route}"));
    let answered = |h: &mut Harness, id: &str, state: &str, close: &str, decision: &str| {
        let mut row = task_row(id, id, state, None);
        row["close_state"] = json!(close);
        row["approval"] = json!({"waiting": false, "decision": decision});
        h.dispatch(Msg::Decided(id.into(), Box::new(Ok(serde_json::from_value(row).unwrap()))));
    };
    let settled = |h: &mut Harness, id: &str, state: &str| h.read(|s| !s.state.task_tabs[id].deciding && s.state.task_tabs[id].error.is_none() && s.state.task_tabs[id].detail.as_ref().is_some_and(|d| d.task.state == state));

    open_task_tab(&mut h, "t-clean");
    h.click("task-approve");
    assert!(asked(&mut h, "t-clean/approve"), "the landing was asked for: {:?}", h.fake.requests());
    h.tick();
    answered(&mut h, "t-clean", "closed", "completed", "approve");
    assert!(settled(&mut h, "t-clean", "closed"), "the control plane's answer is the tab's own state");
    no_window_notice(&mut h, "a landing");

    open_task_tab(&mut h, "t-stalled");
    h.click("task-continue");
    assert!(asked(&mut h, "t-stalled/continue"), "the continue was asked for: {:?}", h.fake.requests());
    h.tick();
    let mut row = task_row("t-stalled", "t-stalled", "running", None);
    row["approval"] = json!({"waiting": false, "decision": "continue"});
    h.dispatch(Msg::Continued("t-stalled".into(), Box::new(Ok(serde_json::from_value(row).unwrap()))));
    assert!(settled(&mut h, "t-stalled", "running"), "the control plane's answer is the tab's own state");
    no_window_notice(&mut h, "a continued round");

    open_task_tab(&mut h, "t-rework");
    h.click("task-cancel");
    assert!(asked(&mut h, "t-rework/cancel"), "the cancel was asked for: {:?}", h.fake.requests());
    h.tick();
    h.dispatch(Msg::Canceled("t-rework".into(), Ok(json!({"close_state": "canceled", "reason": "wrong approach"}))));
    assert!(settled(&mut h, "t-rework", "closed"), "the control plane's answer is the tab's own state");
    no_window_notice(&mut h, "a canceled task");
}

#[gpui::test]
fn an_opened_task_a_created_bot_an_added_project_and_a_removed_one_leave_no_window_notice(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "notice-routine", W, H);

    open_a_task(&mut h, "t-new", "A new task");
    no_window_notice(&mut h, "an opened task");

    h.click("sidebar-new-bot");
    h.click("sheet-ok");
    assert_eq!(h.fake.requests().iter().filter(|r| *r == "POST /v1/bots").count(), 1, "the control plane was asked for the bot once: {:?}", h.fake.requests());
    assert!(matches!(h.read(|s| s.state.active_of("harbor")), CentreTab::Chat) && h.read(|s| s.state.sheet.is_none()), "the bot's chat opened and the sheet closed: that is the confirmation");
    no_window_notice(&mut h, "a created bot");

    h.fake.add_project("kelp");
    let project: sandbar_ui::model::Project = serde_json::from_value(json!({"id": "kelp", "name": "kelp", "workspace": "/tmp/sandbar-fixtures/kelp", "project": {"repositories": [{"id": "app"}], "roles": {"developer": {}}}})).unwrap();
    h.dispatch(Msg::ProjectAdded(Ok(project)));
    assert_eq!(h.read(|s| s.state.selected_id()).as_deref(), Some("kelp"), "the added project is the selected tab: that is the confirmation");
    no_window_notice(&mut h, "an added project");

    open_remove_sheet(&mut h, "driftwood");
    h.click("sheet-ok");
    let deletes = |h: &mut Harness| h.fake.requests().into_iter().filter(|r| r.starts_with("DELETE /v1/projects/driftwood")).collect::<Vec<_>>();
    assert_eq!(deletes(&mut h), vec!["DELETE /v1/projects/driftwood"], "the removal was asked for once, with no force: {:?}", h.fake.requests());
    assert!(h.read(|s| s.state.selected_id().as_deref() != Some("driftwood") && s.state.projects.iter().all(|p| p.id != "driftwood") && s.state.sheet.is_none()), "the removed project's tab went and the sheet closed: that is the confirmation");
    no_window_notice(&mut h, "a removed project");
}

#[gpui::test]
fn a_failed_request_after_a_routine_confirmation_still_shows_the_card_with_its_dismiss(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "notice-trouble", W, H);
    open_a_task(&mut h, "t-new", "A new task");
    no_window_notice(&mut h, "an opened task");

    let trouble = "the control plane stopped answering";
    h.dispatch(Msg::ProjectRemoved("harbor".into(), Err(sandbar_ui::api::ApiError::Unreachable(trouble.into()))));
    assert!(h.read(|s| s.state.notice.as_ref().is_some_and(|n| n.text == format!("unreachable: {trouble}"))), "a failed request is trouble: the card carries the whole message");
    let card = h.bounds("app-notice");
    let dismiss = h.bounds("notice-dismiss");
    assert!(dismiss.is_contained_within(&card) && h.has_text(trouble), "the card is on screen with its Dismiss:\n{}", h.text_snapshot());
    h.click("notice-dismiss");
    assert!(h.read(|s| s.state.notice.is_none()), "Dismiss takes it away");
    assert!(!h.has_text(trouble) && !h.has_text(strings::t("notice.dismiss")), "and the card is gone with it:\n{}", h.text_snapshot());
}
