#[test]
fn approval_decisions_show_named_refusals_and_refresh() {
    let mut s = AppState::default();
    s.tasks.insert("p".into(), vec![task("t1", "awaiting_ruling", None, "")]);
    s.open_tab("p", CentreTab::Task("t1".into()));
    let fx = reduce(&mut s, Msg::Approve("t1".into()));
    assert_eq!(fx, vec![Effect::Approve("t1".into())]);
    assert!(s.task_tabs["t1"].deciding);
    assert!(reduce(&mut s, Msg::Approve("t1".into())).is_empty(), "no double approve");
    reduce(&mut s, Msg::Decided("t1".into(), Box::new(Err(crate::api::ApiError::Refused { status: 409, code: "task-already-decided".into(), message: "an approve, reject or cancel for task t1 is already under way".into() }))));
    let tt = &s.task_tabs["t1"];
    assert!(!tt.deciding);
    assert!(tt.error.as_deref().unwrap().contains("task-already-decided"));
    reduce(&mut s, Msg::OpenSheet(Sheet::Reject { task: "t1".into(), reason: "  ".into(), error: None }));
    reduce(&mut s, Msg::SheetSubmit);
    assert!(matches!(&s.sheet, Some(Sheet::Reject { error: Some(_), .. })));
    reduce(&mut s, Msg::SheetUpdate(Sheet::Reject { task: "t1".into(), reason: "wrong approach".into(), error: None }));
    let fx = reduce(&mut s, Msg::SheetSubmit);
    assert_eq!(fx, vec![Effect::Reject("t1".into(), "wrong approach".into())]);
    assert!(s.sheet.is_none());
}

#[test]
fn a_continue_sends_once_shows_a_named_refusal_and_starts_the_round_with_no_window_notice() {
    let mut s = AppState::default();
    s.tasks.insert("p".into(), vec![task("t1", "awaiting_ruling", None, "")]);
    s.open_tab("p", CentreTab::Task("t1".into()));
    let fx = reduce(&mut s, Msg::Continue("t1".into()));
    assert_eq!(fx, vec![Effect::Continue("t1".into())]);
    assert!(s.task_tabs["t1"].deciding);
    assert!(reduce(&mut s, Msg::Continue("t1".into())).is_empty(), "no double continue");
    reduce(&mut s, Msg::Continued("t1".into(), Box::new(Err(crate::api::ApiError::Refused { status: 409, code: "task-not-stopped".into(), message: "cannot continue task t1: the task waits for approval after a clean review: approve it (POST /v1/tasks/{id}/approve) or reject it".into() }))));
    let tt = &s.task_tabs["t1"];
    assert!(!tt.deciding, "the click is back");
    assert!(tt.error.as_deref().unwrap().contains("task-not-stopped"), "{}", tt.error.as_deref().unwrap_or(""));

    let detail: TaskDetail = serde_json::from_value(json!({"id": "t1", "project": "p", "title": "t1", "state": "running", "approval": {"waiting": false, "decision": "continue"}})).unwrap();
    let fx = reduce(&mut s, Msg::Continued("t1".into(), Box::new(Ok(detail))));
    assert_eq!(fx, vec![Effect::LoadActivities("t1".into()), Effect::LoadTasks("p".into())], "{fx:?}");
    assert!(s.notice.is_none(), "nothing landed, and the round it started is the task's own state: no window notice");
    assert!(!s.task_tabs["t1"].deciding && s.task_tabs["t1"].error.is_none());
    assert_eq!(s.task("t1").unwrap().state, "running");
    assert_eq!(s.task("t1").unwrap().approval.as_ref().and_then(|a| a.decision.as_deref()), Some("continue"));
}

#[test]
fn a_routine_confirmation_raises_no_window_notice_and_trouble_still_raises_the_card() {
    let mut s = AppState::default();
    s.projects = vec![project("p"), project("q")];
    s.selected = Some("p".into());
    s.tasks.insert("p".into(), vec![task("t1", "awaiting_ruling", None, ""), task("t2", "stopped", None, "")]);
    let detail = |id: &str, state: &str, close: &str, decision: &str| -> Result<TaskDetail, ApiError> {
        Ok(serde_json::from_value(json!({"id": id, "project": "p", "title": id, "state": state, "close_state": close, "rejected": decision == "reject", "approval": {"waiting": false, "decision": decision}})).unwrap())
    };
    reduce(&mut s, Msg::Decided("t1".into(), Box::new(detail("t1", "closed", "completed", "approve"))));
    assert_eq!(s.task("t1").unwrap().state, "closed", "the landing is the task's own state");
    assert!(s.notice.is_none(), "a landing raises no window notice: the task's state and its tab are the confirmation");
    reduce(&mut s, Msg::Decided("t1".into(), Box::new(detail("t1", "closed", "canceled", "reject"))));
    assert_eq!(s.task("t1").unwrap().close_state.as_deref(), Some("canceled"), "the refused review is the task's own state");
    assert!(s.notice.is_none(), "a task closed by the person's rejection raises no window notice");
    reduce(&mut s, Msg::Continued("t2".into(), Box::new(detail("t2", "running", "", "continue"))));
    assert_eq!(s.task("t2").unwrap().state, "running", "the next round is the task's own state");
    assert!(s.notice.is_none(), "a continued round raises no window notice");
    reduce(&mut s, Msg::Canceled("t2".into(), Ok(json!({"close_state": "canceled", "reason": "wrong approach"}))));
    assert_eq!(s.task("t2").unwrap().close_state.as_deref(), Some("canceled"), "the cancel is the task's own state");
    assert!(s.notice.is_none(), "a canceled task raises no window notice");
    let t: Task = serde_json::from_value(json!({"id": "n1", "project": "p", "title": "T", "state": "pending"})).unwrap();
    reduce(&mut s, Msg::TaskCreated(Ok(t)));
    assert_eq!(s.active_of("p"), CentreTab::Task("n1".into()), "an opened task is its own confirmation: it is the tab");
    assert!(s.notice.is_none(), "opening a task raises no window notice");
    reduce(&mut s, Msg::ProjectAdded(Ok(project("r"))));
    assert_eq!(s.selected_id().as_deref(), Some("r"), "an added project is its own confirmation: it is the tab");
    assert!(s.notice.is_none(), "adding a project raises no window notice");
    reduce(&mut s, Msg::ProjectRemoved("r".into(), Ok(json!({"id": "r", "removed": true}))));
    assert!(s.projects.iter().all(|p| p.id != "r"), "the tab that went is the confirmation");
    assert!(s.notice.is_none(), "removing a project raises no window notice");
    let b: Bot = serde_json::from_value(json!({"id": "b1", "name": "Heron", "project": "p", "role": "developer", "model": "m", "kind": "bot"})).unwrap();
    let fx = reduce(&mut s, Msg::BotCreated(Ok(b)));
    assert!(fx.contains(&Effect::LoadSession("b1".into())) && s.active_of("p") == CentreTab::Chat, "the bot's chat opening is the confirmation: {fx:?}");
    assert!(s.notice.is_none(), "a created bot raises no window notice");

    let failed = ApiError::Unreachable("the control plane stopped answering".into());
    reduce(&mut s, Msg::ProjectRemoved("q".into(), Err(failed.clone())));
    assert_eq!(s.notice.as_ref().map(|n| n.text.as_str()), Some(plain_error(&failed).as_str()), "a failed request is trouble: the card carries the whole message");
    reduce(&mut s, Msg::DismissNotice);
    assert!(s.notice.is_none(), "and Dismiss is what takes a trouble card away");
    let refusal = ApiError::Refused { status: 409, code: "session-busy".into(), message: "a session turn is running".into() };
    reduce(&mut s, Msg::TaskCreated(Err(refusal.clone())));
    assert_eq!(s.notice.as_ref().map(|n| n.text.as_str()), Some(refusal.to_string().as_str()), "a refused request with no sheet open is trouble: the card carries the refusal");
    assert!(s.sheet.is_none(), "and it is the card, not a sheet");
    reduce(&mut s, Msg::ProjectsLoaded(Err(ApiError::Refused { status: 404, code: "no-such-route".into(), message: "no such route".into() })));
    assert_eq!(s.notice.as_ref().map(|n| n.text.as_str()), Some(strings::t("notice.projects_too_old")), "a control plane too old to list projects is critical: the card carries it");
}

#[test]
fn an_oversize_task_view_keeps_the_listed_task_and_still_loads_its_diff() {
    let mut s = AppState::default();
    let mut row = task("t1", "running", None, "");
    row.worktrees = vec![serde_json::json!({"repo": "app"})];
    s.tasks.insert("p".into(), vec![row]);
    s.open_tab("p", CentreTab::Task("t1".into()));
    let too_large = || crate::api::ApiError::Refused { status: 413, code: "response-too-large".into(), message: "the changes are too large to show".into() };
    let fx = reduce(&mut s, Msg::TaskLoaded("t1".into(), Box::new(Err(too_large()))));
    assert_eq!(fx, vec![Effect::LoadDiff("t1".into(), "app".into())]);
    assert_eq!(s.task_tabs["t1"].error.as_deref(), Some("the changes are too large to show"));
    assert!(s.task("t1").is_some(), "the listed task still renders the page");
    reduce(&mut s, Msg::DiffLoaded("t1".into(), "app".into(), Err(too_large())));
    assert_eq!(s.task_tabs["t1"].diffs["app"].as_ref().unwrap_err(), "the changes are too large to show");
}

#[test]
fn a_task_fetch_error_goes_away_with_the_next_fetch_that_succeeds() {
    let mut s = AppState::default();
    s.tasks.insert("p".into(), vec![task("t1", "running", None, "")]);
    s.open_tab("p", CentreTab::Task("t1".into()));
    let detail: TaskDetail = serde_json::from_value(json!({"id": "t1", "project": "p", "title": "t1", "state": "running"})).unwrap();
    let failed = || Box::new(Err(crate::api::ApiError::Unreachable("timeout: global".into())));
    reduce(&mut s, Msg::TaskLoaded("t1".into(), failed()));
    assert_eq!(s.task_tabs["t1"].error.as_deref(), Some("unreachable: timeout: global"), "the failed fetch is the red line");
    assert!(s.task_tabs["t1"].detail.is_none());
    reduce(&mut s, Msg::TaskLoaded("t1".into(), Box::new(Ok(detail.clone()))));
    assert_eq!(s.task_tabs["t1"].error, None, "the next fetch that succeeds takes the red line away");
    assert_eq!(s.task_tabs["t1"].detail.as_ref().map(|d| d.task.id.as_str()), Some("t1"));
    assert!(!s.unchanged, "the frame that takes the line away is drawn");

    reduce(&mut s, Msg::TaskLoaded("t1".into(), failed()));
    assert!(s.task_tabs["t1"].error.is_some(), "a later failed fetch puts the line back");
    reduce(&mut s, Msg::TaskLoaded("t1".into(), Box::new(Ok(detail.clone()))));
    assert_eq!(s.task_tabs["t1"].error, None, "an answer that sets the detail already held still takes the line away");
    assert!(!s.unchanged, "and that frame is drawn: the line leaving is a change, whatever the detail says");
    reduce(&mut s, Msg::TaskLoaded("t1".into(), Box::new(Ok(detail))));
    assert!(s.unchanged, "with no line left to take away, the same answer asks the window for no frame");
}

#[test]
fn events_refresh_what_they_touch_and_keep_polling() {
    let mut s = AppState::default();
    s.projects = vec![project("p"), project("q")];
    s.tasks.insert("p".into(), vec![task("t1", "running", None, "")]);
    let page = EventsPage { events: vec![serde_json::from_value(json!({"id": 5, "at": "t", "task": "t1", "kind": "task", "change": {"state": "closed"}})).unwrap()], next: 5, first: 1 };
    let fx = reduce(&mut s, Msg::EventsLoaded(Ok(page)));
    assert_eq!(s.since, 5);
    assert!(fx.contains(&Effect::LoadTasks("p".into())) && !fx.contains(&Effect::LoadTasks("q".into())));
    assert!(fx.contains(&Effect::PollEvents(5)));
    let page = EventsPage { events: vec![serde_json::from_value(json!({"id": 6, "at": "t", "task": "unknown", "kind": "task", "change": {}})).unwrap()], next: 6, first: 1 };
    let fx = reduce(&mut s, Msg::EventsLoaded(Ok(page)));
    assert!(fx.contains(&Effect::LoadTasks("q".into())), "an unknown task refreshes every project");
    let fx = reduce(&mut s, Msg::EventsLoaded(Err(crate::api::ApiError::Unreachable("x".into()))));
    assert!(fx.contains(&Effect::PollEvents(6)), "a failed poll schedules the next one");
    let page = EventsPage { events: vec![serde_json::from_value(json!({"id": 7, "at": "t", "task": "p", "kind": "project", "change": {"state": "removed"}})).unwrap()], next: 7, first: 1 };
    let fx = reduce(&mut s, Msg::EventsLoaded(Ok(page)));
    assert!(fx.contains(&Effect::LoadProjects), "a project event reads the project list, so the heading follows without a restart");
}

#[test]
fn a_page_that_dropped_events_before_its_cursor_reloads_everything() {
    let mut s = AppState::default();
    s.projects = vec![project("p"), project("q")];
    s.since = 10;
    s.task_tabs.insert("t1".into(), TaskTab::default());
    s.chat.insert("s1".into(), ChatState { session_id: Some("s1".into()), ..Default::default() });
    let page = EventsPage { events: vec![serde_json::from_value(json!({"id": 6000, "at": "t", "task": "t9", "kind": "task", "change": {}})).unwrap()], next: 6000, first: 5000 };
    let fx = reduce(&mut s, Msg::EventsLoaded(Ok(page)));
    assert_eq!(s.since, 6000, "the cursor still follows the page");
    for wanted in [Effect::LoadProjects, Effect::LoadTasks("p".into()), Effect::LoadTasks("q".into()), Effect::LoadSessions("q".into()), Effect::LoadBots("q".into()), Effect::LoadTask("t1".into()), Effect::LoadActivities("t1".into()), Effect::LoadSession("s1".into())] {
        assert!(fx.contains(&wanted), "a page that dropped events reloads {wanted:?}: {fx:?}");
    }
    assert!(fx.contains(&Effect::PollEvents(6000)), "and keeps polling");

    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.since = 4999;
    let page = EventsPage { events: vec![serde_json::from_value(json!({"id": 5000, "at": "t", "task": "t9", "kind": "task", "change": {}})).unwrap()], next: 5000, first: 5000 };
    let fx = reduce(&mut s, Msg::EventsLoaded(Ok(page)));
    assert!(!fx.contains(&Effect::LoadProjects), "a cursor one below the oldest held id lost nothing: {fx:?}");

    let mut s = AppState::default();
    s.projects = vec![project("p")];
    let page = EventsPage { events: vec![serde_json::from_value(json!({"id": 6000, "at": "t", "task": "t9", "kind": "task", "change": {}})).unwrap()], next: 6000, first: 5000 };
    let fx = reduce(&mut s, Msg::EventsLoaded(Ok(page)));
    assert!(!fx.contains(&Effect::LoadProjects), "the first page after the window starts is no gap: the start reads everything by itself: {fx:?}");

    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.since = 10;
    let page = EventsPage { events: vec![], next: 10, first: 0 };
    let fx = reduce(&mut s, Msg::EventsLoaded(Ok(page)));
    assert!(!fx.contains(&Effect::LoadProjects), "a control plane that predates the figure reports none: {fx:?}");
}

#[test]
fn a_goal_set_elsewhere_reaches_an_open_bots_row_and_line_and_clearing_it_returns_the_branch_alone() {
    let mut s = AppState::default();
    s.projects = vec![project("p"), project("q")];
    s.selected = Some("p".into());
    s.sessions.insert("p".into(), vec![Session {
        id: "s1".into(), project: "p".into(), title: Some("nightwatch".into()), kind: Some("bot".into()),
        bot_name: Some("nightwatch".into()), bot_goal: Some("old line".into()), ..Default::default()
    }]);
    s.chat.insert("p".into(), ChatState { session_id: Some("s1".into()), bot_name: Some("nightwatch".into()), bot_goal: Some("old line".into()), ..Default::default() });
    assert_eq!(s.bot_line("p").as_deref(), Some("old line · bot/nightwatch"));

    let set = EventsPage { events: vec![serde_json::from_value(json!({"id": 5, "at": "t", "task": "s1", "kind": "session", "change": {"state": "goal", "goal": "Get the phone app's timing-only mode working", "by": "host"}})).unwrap()], next: 5, first: 1 };
    let fx = reduce(&mut s, Msg::EventsLoaded(Ok(set)));
    assert_eq!(s.bot_line("p").as_deref(), Some("Get the phone app's timing-only mode working · bot/nightwatch"), "the open reader's line follows the event");
    let row = s.sidebar_rows("p").into_iter().find(|r| r.id == "s1").expect("the bot's row");
    assert_eq!(row.goal, "Get the phone app's timing-only mode working", "…and its row carries the same words");
    assert!(fx.contains(&Effect::LoadSessions("p".into())) && fx.contains(&Effect::LoadBots("p".into())), "the project's sessions and bots are read again at the event: {fx:?}");
    assert!(!fx.contains(&Effect::LoadSessions("q".into())), "the session event touches its own project alone: {fx:?}");
    assert!(fx.contains(&Effect::PollEvents(5)), "the next poll is asked for");

    let cleared = EventsPage { events: vec![serde_json::from_value(json!({"id": 6, "at": "t", "task": "s1", "kind": "session", "change": {"state": "goal", "goal": null, "by": "host"}})).unwrap()], next: 6, first: 1 };
    reduce(&mut s, Msg::EventsLoaded(Ok(cleared)));
    assert_eq!(s.bot_line("p").as_deref(), Some("bot/nightwatch"), "clearing falls back to the branch alone");
    let row = s.sidebar_rows("p").into_iter().find(|r| r.id == "s1").expect("the bot's row");
    assert_eq!(row.goal, "", "…and the row shows no goal");
}

#[test]
fn clearing_a_goal_from_a_bots_menu_asks_the_server_and_the_answer_clears_it_everywhere_at_once() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    let bot = |id: &str, name: &str, goal: Option<&str>| Session {
        id: id.into(), project: "p".into(), title: Some(name.into()), kind: Some("bot".into()), bot_name: Some(name.into()), bot_goal: goal.map(str::to_owned), ..Default::default()
    };
    s.sessions.insert("p".into(), vec![bot("s1", "nightwatch", Some("old line")), bot("s2", "watcher", Some("  ")), Session { id: "s3".into(), project: "p".into(), title: Some("kelp".into()), ..Default::default() }]);
    s.bots.insert("p".into(), vec![serde_json::from_value(json!({"id": "s1", "name": "nightwatch", "project": "p", "goal": "old line"})).unwrap()]);
    s.chat.insert("p".into(), ChatState { session_id: Some("s1".into()), bot_name: Some("nightwatch".into()), bot_goal: Some("old line".into()), ..Default::default() });

    assert_eq!(reduce(&mut s, Msg::ClearGoal("p".into(), "s1".into())), vec![Effect::ClearGoal("p".into(), "nightwatch".into())], "the row's click is the server's to do, by the bot's name");
    assert!(reduce(&mut s, Msg::ClearGoal("p".into(), "s2".into())).is_empty(), "a bot whose goal is blank has nothing to clear");
    assert!(reduce(&mut s, Msg::ClearGoal("p".into(), "s3".into())).is_empty(), "nor a person's session");
    assert!(reduce(&mut s, Msg::ClearGoal("q".into(), "s1".into())).is_empty(), "nor a session the project does not list");
    assert_eq!(s.bot_line("p").as_deref(), Some("old line · bot/nightwatch"), "asking changes nothing yet");

    let answer = crate::model::BotGoal { name: "nightwatch".into(), session: "s1".into(), goal: None };
    assert!(reduce(&mut s, Msg::GoalCleared(Ok(answer))).is_empty(), "the answer is applied in place; nothing is read again");
    assert_eq!(s.bot_line("p").as_deref(), Some("bot/nightwatch"), "the open header drops the goal at once, before the event that says the same");
    let rows = s.sidebar_rows("p");
    assert_eq!(rows.iter().find(|r| r.id == "s1").expect("the bot's row").goal, "", "…and its row shows the branch alone");
    assert_eq!(rows.iter().find(|r| r.id == "s2").expect("the other bot's row").goal, "", "a blank goal was never a goal");
    assert_eq!(s.bots["p"][0].goal, None, "the project's bot list agrees");
    assert!(s.notice.is_none(), "a cleared goal needs no notice: the header and the row say it");

    let refused = Err(crate::api::ApiError::Refused { status: 409, code: "goal-refused".into(), message: "bot nightwatch cannot change its own goal; a person sets it with sandbar bot goal".into() });
    assert!(reduce(&mut s, Msg::GoalCleared(refused)).is_empty(), "a refusal changes nothing but the notice");
    assert!(s.notice.as_ref().is_some_and(|n| n.text.contains("cannot change its own goal")), "{:?}", s.notice);
}

#[test]
fn a_bots_wakes_are_read_into_its_chat_and_a_deleted_one_leaves_without_a_reload() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    s.chat.insert("p".into(), ChatState { session_id: Some("s1".into()), bot_name: Some("nightwatch".into()), loaded: true, ..Default::default() });
    assert!(s.wake_lines("p").is_empty(), "nothing read yet: the header says nothing rather than guessing");

    let rows = json!([
        {"id": "sub-waiting", "source": {"kind": "task"}, "condition_summary": "a task stops and waits (my tasks)", "active": true, "last_fired_at": null},
        {"id": "sub-tick", "source": {"kind": "time"}, "condition_summary": "every 600 s", "active": true, "next_due_at": "2026-12-10T03:00:00Z"}
    ]);
    let two: Vec<crate::bot::Subscription> = serde_json::from_value(rows).unwrap();
    let fx = reduce(&mut s, Msg::SubscriptionsLoaded("s1".into(), Ok(two.clone())));
    assert_eq!(s.wake_lines("p").len(), 4, "a heading per kind and one row per wake: {:?}", s.wake_lines("p"));
    assert!(fx.is_empty(), "nothing fired: no session is read again");

    let one = vec![two[1].clone()];
    reduce(&mut s, Msg::SubscriptionsLoaded("s1".into(), Ok(one)));
    assert_eq!(s.wake_lines("p").len(), 2, "a deleted subscription leaves the line without a reload: {:?}", s.wake_lines("p"));
    assert!(s.wake_lines("p").iter().any(|l| l.contains("every 10 minutes")));

    let mut fired = two[0].clone();
    fired.last_fired_at = Some("2026-12-09T10:00:00Z".into());
    let fx = reduce(&mut s, Msg::SubscriptionsLoaded("s1".into(), Ok(vec![fired])));
    assert_eq!(fx, vec![Effect::LoadSession("s1".into())], "a wake that fired reads the session again, so the round it started is on screen");
    let mut quieter = two[0].clone();
    quieter.active = false;
    quieter.last_fired_at = Some("2026-12-09T10:00:00Z".into());
    let fx = reduce(&mut s, Msg::SubscriptionsLoaded("s1".into(), Ok(vec![quieter])));
    assert!(fx.is_empty(), "the same firing is not read twice");

    reduce(&mut s, Msg::SubscriptionsLoaded("s1".into(), Err(crate::api::ApiError::Unreachable("x".into()))));
    assert_eq!(s.wake_lines("p").len(), 2, "a read that failed leaves the line as it was");
}

#[test]
fn the_header_names_the_wake_that_started_the_round_and_a_persons_session_shows_none_of_it() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    let source = crate::model::WakeSource { kind: "time".into(), subscription: "261208-sub9".into(), condition: "daily".into(), coalesced: 2 };
    let reminder = ChatItem::Reminder { id: None, at: "t".into(), text: "⏰ tick".into(), source: source.clone() };
    let assistant = ChatItem::Assistant { id: None, at: "t".into(), parts: Vec::new(), status: None, usage: None, turns: None, live: false, meter: None };
    s.chat.insert("p".into(), ChatState { session_id: Some("s1".into()), bot_name: Some("nightwatch".into()), loaded: true, items: vec![reminder.clone(), assistant.clone()], ..Default::default() });
    assert_eq!(s.round_wake_line("p").as_deref(), Some("woken by time · daily · 2 fires"));

    let steered = ChatItem::User { id: None, at: "t".into(), text: "go left".into(), attachments: Vec::new(), steered: true, delivery: None, sent_after: 0 };
    s.chat.get_mut("p").unwrap().items = vec![reminder.clone(), steered, assistant.clone()];
    assert!(s.round_wake_line("p").is_some(), "a message steered into the round does not make it the person's round");

    let mine = ChatItem::User { id: None, at: "t".into(), text: "look at this".into(), attachments: Vec::new(), steered: false, delivery: None, sent_after: 0 };
    s.chat.get_mut("p").unwrap().items = vec![reminder, assistant.clone(), mine, assistant];
    assert_eq!(s.round_wake_line("p"), None, "the next round is the person's: the wake's line goes");

    s.chat.insert("p".into(), ChatState { session_id: Some("s1".into()), loaded: true, items: s.chat.get("p").map(|c| c.items.clone()).unwrap_or_default(), ..Default::default() });
    let rows: Vec<crate::bot::Subscription> = serde_json::from_value(json!([{"id": "sub-tick", "source": {"kind": "time"}, "condition_summary": "every 600 s", "active": true}])).unwrap();
    reduce(&mut s, Msg::SubscriptionsLoaded("s1".into(), Ok(rows)));
    assert!(s.wake_lines("p").is_empty(), "a person's session has no wakes line, even if the server lists one");
    assert_eq!(s.round_wake_line("p"), None, "…and no round line");
    assert!(s.open_bot_session("p").is_none());
}

#[test]
fn a_ticks_refresh_reads_the_open_bots_wakes_and_a_session_load_asks_for_them() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    let bot = Session { id: "s1".into(), project: "p".into(), title: Some("nightwatch".into()), kind: Some("bot".into()), bot_name: Some("nightwatch".into()), ..Default::default() };
    s.sessions.insert("p".into(), vec![bot.clone()]);
    reduce(&mut s, Msg::PickSession("p".into(), "s1".into()));
    let fx = reduce(&mut s, Msg::SessionLoaded(Ok(bot)));
    assert!(fx.contains(&Effect::LoadSubscriptions("s1".into())), "opening a bot's chat reads what wakes it: {fx:?}");
    let fx = reduce(&mut s, Msg::Tick);
    assert!(fx.contains(&Effect::LoadSubscriptions("s1".into())), "every refresh re-reads them, so a fired, expired or deleted wake stays current: {fx:?}");

    let person = Session { id: "s2".into(), project: "p".into(), title: Some("Kelp".into()), ..Default::default() };
    s.sessions.insert("p".into(), vec![person.clone()]);
    reduce(&mut s, Msg::PickSession("p".into(), "s2".into()));
    let fx = reduce(&mut s, Msg::SessionLoaded(Ok(person)));
    assert!(!fx.iter().any(|e| matches!(e, Effect::LoadSubscriptions(_))), "a person's session has no wakes to read: {fx:?}");
    let fx = reduce(&mut s, Msg::Tick);
    assert!(!fx.iter().any(|e| matches!(e, Effect::LoadSubscriptions(_))), "…and the refresh does not ask either: {fx:?}");
}

#[test]
fn the_window_asks_for_the_event_stream_when_it_starts() {
    let mut s = AppState::default();
    let fx = reduce(&mut s, Msg::Start);
    assert!(fx.contains(&Effect::PollEvents(0)), "the window's start asks for the event long poll: {fx:?}");
    assert!(s.started);
    assert_eq!(reduce(&mut s, Msg::Start), Vec::<Effect>::new(), "one start, one poll");
    let page = EventsPage { events: vec![serde_json::from_value(json!({"id": 9, "at": "t", "task": "p", "kind": "project", "change": {"state": "removed"}})).unwrap()], next: 9, first: 1 };
    let fx = reduce(&mut s, Msg::EventsLoaded(Ok(page)));
    assert!(fx.contains(&Effect::PollEvents(9)), "the answer asks for the next poll: {fx:?}");
}

#[test]
fn health_says_nothing_when_green_and_names_the_part_otherwise() {
    let mut s = AppState::default();
    assert_eq!(s.health.health, Health::Unknown);
    reduce(&mut s, Msg::StatusLoaded(Ok(serde_json::from_value(json!({"temporal": {"reachable": true}, "gateway": {"reachable": true}})).unwrap()), "{}".into()));
    assert_eq!(s.health.health, Health::Ok);
    reduce(&mut s, Msg::StatusLoaded(Ok(serde_json::from_value(json!({"temporal": {"reachable": false}, "gateway": {"reachable": true}})).unwrap()), "{}".into()));
    assert_eq!(s.health.health, Health::Degraded(vec!["temporal".into()]));
    reduce(&mut s, Msg::StatusLoaded(Err(crate::api::ApiError::Unreachable("refused".into())), String::new()));
    assert_eq!(s.health.health, Health::Unreachable(String::new()));
    reduce(&mut s, Msg::HealthRetry);
    assert!(s.health.checking);
    assert!(reduce(&mut s, Msg::HealthRetry).is_empty(), "one retry at a time");
}

#[test]
fn remove_project_confirmation_carries_force_only_when_ticked_and_drops_the_tab() {
    let mut s = AppState::default();
    s.projects = vec![project("p"), project("q")];
    s.selected = Some("p".into());
    reduce(&mut s, Msg::OpenSheet(Sheet::RemoveProject { project: "p".into(), force: false, error: None }));
    assert_eq!(reduce(&mut s, Msg::SheetSubmit), vec![Effect::RemoveProject("p".into(), false)], "the unticked box is no force");
    assert!(matches!(&s.sheet, Some(Sheet::RemoveProject { force: false, .. })), "the sheet waits for the answer");
    reduce(&mut s, Msg::ToggleRemoveForce);
    assert_eq!(reduce(&mut s, Msg::SheetSubmit), vec![Effect::RemoveProject("p".into(), true)], "the ticked box is force");
    reduce(&mut s, Msg::ProjectRemoved("p".into(), Err(crate::api::ApiError::Refused { status: 409, code: "project-has-open-tasks".into(), message: "p has open tasks".into() })));
    assert_eq!(s.sheet.as_ref().and_then(Sheet::error_ref).map(String::as_str), Some("p has open tasks"));
    assert_eq!(s.selected_id().as_deref(), Some("p"), "a refusal changes no tab");
    reduce(&mut s, Msg::ProjectRemoved("p".into(), Ok(json!({"id": "p", "removed": true}))));
    assert!(s.projects.iter().all(|p| p.id != "p"));
    assert_eq!(s.selected_id().as_deref(), Some("q"));
    assert!(s.sheet.is_none());
    assert!(s.notice.is_none(), "the tab that went is the confirmation: no window notice");
}

#[test]
fn a_removed_selected_project_selects_the_tab_beside_it() {
    let mut s = AppState::default();
    s.projects = vec![project("a"), project("b"), project("c")];
    s.selected = Some("b".into());
    reduce(&mut s, Msg::ProjectRemoved("b".into(), Ok(json!({"id": "b", "removed": true}))));
    assert_eq!(s.selected_id().as_deref(), Some("c"), "the next tab is the neighbour");
    reduce(&mut s, Msg::ProjectRemoved("c".into(), Ok(json!({"id": "c", "removed": true}))));
    assert_eq!(s.selected_id().as_deref(), Some("a"), "with no next tab, the previous one");
    let mut s = AppState::default();
    s.projects = vec![project("a"), project("b"), project("c")];
    s.selected = Some("c".into());
    reduce(&mut s, Msg::ProjectsLoaded(Ok(vec![project("a"), project("b")])));
    assert_eq!(s.selected_id().as_deref(), Some("b"), "the event path selects the previous neighbour");
}

#[test]
fn the_new_bot_sheet_sends_a_bot_with_no_goal_and_still_checks_the_name() {
    let mut s = AppState::default();
    s.sheet = Some(Sheet::NewBot { project: "p".into(), role: "developer".into(), model: "m".into(), goal: "   ".into(), name: " heron ".into(), error: None });
    assert_eq!(reduce(&mut s, Msg::SheetSubmit), vec![Effect::CreateBot("p".into(), "developer".into(), "heron".into(), "".into(), "m".into())], "an empty goal is no refusal");

    let mut s = AppState::default();
    s.sheet = Some(Sheet::NewBot { project: "p".into(), role: "developer".into(), model: "m".into(), goal: String::new(), name: "host".into(), error: None });
    assert!(reduce(&mut s, Msg::SheetSubmit).is_empty(), "a reserved name sends nothing");
    assert_eq!(s.sheet.as_ref().unwrap().error_ref().map(String::as_str), Some(strings::t("bot.name.host")));
}

#[test]
fn sheets_build_the_right_effects() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    reduce(&mut s, Msg::OpenSheet(Sheet::NewTask { title: " Add up ".into(), desc: " d ".into(), workflow: Some("quickdev".into()), error: None }));
    assert_eq!(reduce(&mut s, Msg::SheetSubmit), vec![Effect::NewTask("p".into(), "Add up".into(), "d".into(), Some("quickdev".into()))]);
    reduce(&mut s, Msg::OpenSheet(Sheet::Land { title: "T".into(), desc: String::new(), error: None }));
    assert_eq!(reduce(&mut s, Msg::SheetSubmit), vec![Effect::NewTask("p".into(), "T".into(), "".into(), Some("land-only".into()))]);
    reduce(&mut s, Msg::OpenSheet(Sheet::NewTask { title: "T".into(), desc: "  ".into(), workflow: None, error: None }));
    assert!(reduce(&mut s, Msg::SheetSubmit).is_empty());
    assert_eq!(s.sheet.as_ref().unwrap().error_ref().map(String::as_str), Some(strings::t("task.new_desc_needed")));
    s.sheet = Some(Sheet::Land { title: "T".into(), desc: String::new(), error: None });
    reduce(&mut s, Msg::TaskCreated(Err(crate::api::ApiError::Refused { status: 409, code: "session-busy".into(), message: "a session turn is running".into() })));
    assert!(s.sheet.as_ref().unwrap().error_ref().is_some());
    reduce(&mut s, Msg::Escape);
    assert!(s.sheet.is_none());
    reduce(&mut s, Msg::CloseActiveTab);
    let t: Task = serde_json::from_value(json!({"id": "n1", "project": "p", "title": "T", "state": "pending"})).unwrap();
    let fx = reduce(&mut s, Msg::TaskCreated(Ok(t)));
    assert_eq!(s.active_of("p"), CentreTab::Task("n1".into()));
    assert!(fx.contains(&Effect::LoadTask("n1".into())));
}

#[test]
fn the_sidebar_drag_saves_on_release_and_the_keys_walk_the_rows() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    s.sessions.insert("p".into(), vec![
        serde_json::from_value(json!({"id": "a", "title": "Orca", "created_at": "2026-01-01T00:00:00Z"})).unwrap(),
        serde_json::from_value(json!({"id": "z", "title": "Manta", "created_at": "2026-01-02T00:00:00Z"})).unwrap(),
        serde_json::from_value(json!({"id": "s", "title": "Harbour", "created_at": "2026-01-01T00:00:00Z", "kind": "super"})).unwrap(),
    ]);
    assert_eq!(s.sidebar_rows("p").iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["s", "z", "a"], "super first, then newest open");
    assert_eq!(reduce(&mut s, Msg::SidebarKey(SidebarKey::Down)), vec![]);
    assert_eq!(s.sidebar_selected.as_deref(), Some("s"));
    reduce(&mut s, Msg::SidebarKey(SidebarKey::Down));
    assert_eq!(s.sidebar_selected.as_deref(), Some("z"));
    reduce(&mut s, Msg::SidebarKey(SidebarKey::Up));
    reduce(&mut s, Msg::SidebarKey(SidebarKey::Up));
    assert_eq!(s.sidebar_selected.as_deref(), Some("a"), "it wraps upward");
    let fx = reduce(&mut s, Msg::SidebarKey(SidebarKey::Open));
    assert_eq!(fx, vec![Effect::LoadSession("a".into())]);
    assert_eq!(s.chat("p").session_id.as_deref(), Some("a"));
    assert_eq!(s.cfg.sidebar_width, 150.0, "an old ui.json without the field gets the default");
    assert_eq!(reduce(&mut s, Msg::SidebarResize(50.0, 1440.0)), vec![]);
    assert_eq!(s.sidebar_width(), crate::sidebar::MIN_WIDTH, "live, clamped");
    assert_eq!(s.cfg.sidebar_width, 150.0);
    assert_eq!(reduce(&mut s, Msg::SidebarDragEnd), vec![Effect::SaveConfig]);
    assert_eq!(s.cfg.sidebar_width, crate::sidebar::MIN_WIDTH);
    assert_eq!(s.sidebar_live, None);
    reduce(&mut s, Msg::SidebarResize(120.5, 1440.0));
    assert_eq!(reduce(&mut s, Msg::SidebarDragEnd), vec![], "half a pixel is not a change: nothing written");
    assert_eq!(reduce(&mut s, Msg::SidebarReset), vec![Effect::SaveConfig]);
    assert_eq!(s.cfg.sidebar_width, 150.0);
    let old: UiConfig = serde_json::from_str(r#"{"rail_width": 640}"#).unwrap();
    assert_eq!(old.sidebar_width, 150.0);
    let round: UiConfig = serde_json::from_str(&serde_json::to_string(&s.cfg).unwrap()).unwrap();
    assert_eq!(round.sidebar_width, 150.0, "the width is kept across a save");
}

#[test]
fn files_pane_lists_lazily_and_marks_changed_files() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    let fx = reduce(&mut s, Msg::ShowRail(RailTab::Files));
    assert_eq!(fx, vec![Effect::ListDir("p".into(), String::new(), String::new()), Effect::LoadRepoStatus("p".into(), "app".into()), Effect::ListDir("p".into(), "app".into(), String::new())], "the project root is listed first, then the repositories");
    let st: RepoStatus = serde_json::from_value(json!({"branch": "main", "entries": [{"path": "src/x.rs", "status": "M"}]})).unwrap();
    reduce(&mut s, Msg::RepoStatusLoaded("p".into(), "app".into(), Ok(st)));
    reduce(&mut s, Msg::DirListed("p".into(), "app".into(), String::new(), Ok(vec![
        serde_json::from_value(json!({"name": "src", "kind": "dir"})).unwrap(),
        serde_json::from_value(json!({"name": "README.md", "kind": "file", "size": 3})).unwrap(),
    ])));
    assert_eq!(s.files.repos["app"].status.as_ref().unwrap().entries.len(), 1);
    let fx = reduce(&mut s, Msg::ToggleDir("p".into(), "app".into(), "src".into()));
    assert_eq!(fx, vec![Effect::ListDir("p".into(), "app".into(), "src".into())]);
    assert!(s.files.repos["app"].open.contains("src"));
    reduce(&mut s, Msg::ToggleDir("p".into(), "app".into(), "src".into()));
    assert!(!s.files.repos["app"].open.contains("src"));
    reduce(&mut s, Msg::OpenTab("p".into(), CentreTab::File { repo: "app".into(), path: "src/x.rs".into() }));
    let fx = reduce(&mut s, Msg::OpenTab("p".into(), CentreTab::File { repo: "app".into(), path: "src/x.rs".into() }));
    assert!(fx.is_empty(), "opening the same file twice loads it once");
    reduce(&mut s, Msg::FileLoaded("p".into(), "app".into(), "src/x.rs".into(), Ok("fn main(){}".into())));
    assert_eq!(s.files.tabs["file:app:src/x.rs"].content.as_deref(), Ok("fn main(){}"));
}

#[test]
fn the_files_tree_starts_at_the_project_root_and_opens_a_root_file() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    let entry = |v: serde_json::Value| serde_json::from_value(v).unwrap();
    let fx = reduce(&mut s, Msg::ShowRail(RailTab::Files));
    assert_eq!(fx, vec![Effect::ListDir("p".into(), String::new(), String::new()), Effect::LoadRepoStatus("p".into(), "app".into()), Effect::ListDir("p".into(), "app".into(), String::new())]);
    reduce(&mut s, Msg::DirListed("p".into(), String::new(), String::new(), Ok(vec![
        entry(json!({"name":"AGENTS.md","kind":"file","link":true})),
        entry(json!({"name":"sandbar.project","kind":"file","link":true})),
        entry(json!({"name":"README.md","kind":"file","size":7})),
        entry(json!({"name":"app","kind":"dir"})),
        entry(json!({"name":"sandbox","kind":"dir"})),
    ])));
    reduce(&mut s, Msg::DirListed("p".into(), "app".into(), String::new(), Ok(vec![entry(json!({"name":"src","kind":"dir"})), entry(json!({"name":"README.md","kind":"file"}))])));
    let rows = s.file_rows("p");
    let names: Vec<(&str, &str, bool)> = rows.iter().map(|r| (r.repo.as_str(), r.path.as_str(), r.link)).collect();
    assert_eq!(names, vec![
        ("", "AGENTS.md", true),
        ("", "sandbar.project", true),
        ("", "README.md", false),
        ("", "sandbox", false),
        ("app", "", false),
        ("app", "src", false),
        ("app", "README.md", false),
    ], "the root's links and files first, then a root directory that is not a repository, then the repository");
    assert!(rows.iter().filter(|r| r.repo.is_empty() && !r.dir).all(|r| r.status.is_none()));

    let fx = reduce(&mut s, Msg::OpenTab("p".into(), CentreTab::File { repo: String::new(), path: "AGENTS.md".into() }));
    assert_eq!(fx, vec![Effect::LoadFile("p".into(), String::new(), "AGENTS.md".into())]);
    reduce(&mut s, Msg::FileLoaded("p".into(), String::new(), "AGENTS.md".into(), Ok("# map\n".into())));
    assert_eq!(s.files.tabs["file::AGENTS.md"].content.as_deref(), Ok("# map\n"));

    let fx = reduce(&mut s, Msg::ToggleDir("p".into(), String::new(), "sandbox".into()));
    assert_eq!(fx, vec![Effect::ListDir("p".into(), String::new(), "sandbox".into())]);
    assert!(s.files.roots["p"].open.contains("sandbox"));
    reduce(&mut s, Msg::DirListed("p".into(), String::new(), "sandbox".into(), Ok(vec![entry(json!({"name":"notes.md","kind":"file"}))])));
    let paths: Vec<String> = s.file_rows("p").iter().map(|r| r.path.clone()).collect();
    assert!(paths.contains(&"sandbox/notes.md".to_owned()));
    assert!(s.files.roots["p"].open.contains("sandbox"), "the expansion is still remembered");
    let fx = reduce(&mut s, Msg::ToggleDir("p".into(), "app".into(), "src".into()));
    assert_eq!(fx, vec![Effect::ListDir("p".into(), "app".into(), "src".into())]);
    assert!(s.files.repos["app"].open.contains("src") && s.files.roots["p"].open.contains("sandbox"));
}

#[test]
fn each_project_keeps_its_own_root_tree_and_expansion() {
    let mut s = AppState::default();
    s.projects = vec![project("p"), project("q")];
    s.selected = Some("p".into());
    let entry = |v: serde_json::Value| serde_json::from_value(v).unwrap();
    reduce(&mut s, Msg::ShowRail(RailTab::Files));
    reduce(&mut s, Msg::DirListed("p".into(), String::new(), String::new(), Ok(vec![entry(json!({"name":"README.md","kind":"file"})), entry(json!({"name":"sandbox","kind":"dir"}))])));
    s.selected = Some("q".into());
    reduce(&mut s, Msg::ShowRail(RailTab::Files));
    reduce(&mut s, Msg::DirListed("q".into(), String::new(), String::new(), Ok(vec![entry(json!({"name":"AGENTS.md","kind":"file","link":true}))])));
    let p_paths: Vec<String> = s.file_rows("p").iter().filter(|r| r.repo.is_empty()).map(|r| r.path.clone()).collect();
    let q_paths: Vec<String> = s.file_rows("q").iter().filter(|r| r.repo.is_empty()).map(|r| r.path.clone()).collect();
    assert_eq!(p_paths, vec!["README.md", "sandbox"]);
    assert_eq!(q_paths, vec!["AGENTS.md"], "the root listing of one project is not shown under another");
    let before = reduce(&mut s, Msg::ToggleDir("p".into(), String::new(), "sandbox".into()));
    assert_eq!(before, vec![Effect::ListDir("p".into(), String::new(), "sandbox".into())]);
    assert!(s.files.roots["p"].open.contains("sandbox"));
    assert!(!s.files.roots.contains_key("q") || !s.files.roots["q"].open.contains("sandbox"), "the expansion belongs to its project");
}

#[test]
fn the_knowledge_segment_draws_the_tree_folds_a_folder_and_opens_a_reader() {
    let mut s = AppState::default();
    s.projects = vec![serde_json::from_value(json!({"id": "p", "name": "p", "repo": "knowledge", "project": {"repositories": [{"id": "knowledge"}], "history_as_knowledge": {"repo": "knowledge", "path": "internal/history"}}})).unwrap()];
    s.selected = Some("p".into());
    let fx = reduce(&mut s, Msg::ShowRail(RailTab::Knowledge));
    assert_eq!(fx, vec![Effect::LoadKnowledge("p".into())]);
    assert_eq!(reduce(&mut s, Msg::ShowRail(RailTab::Knowledge)), vec![Effect::LoadKnowledge("p".into())]);
    let entry = |path: &str, cat: &str, st: &str| serde_json::from_value(json!({"id": "k", "repo": "knowledge", "path": path, "title": path, "category": cat, "status": st, "updated": "2026-12-01", "tags": [], "task": if cat == "history" { json!("t1") } else { Value::Null }})).unwrap();
    let listed = vec![entry("internal/spec/a.md", "spec", "final"), entry("internal/history/b.md", "history", "completed"), entry("internal/history/c.md", "history", "canceled")];
    let fx = reduce(&mut s, Msg::KnowledgeLoaded("p".into(), knowledge(listed.clone(), None)));
    assert!(fx.contains(&Effect::ListKnowledgeDir("p".into(), "knowledge".into(), String::new())), "the tree lists the knowledge directory: {fx:?}");
    assert!(reduce(&mut s, Msg::ShowRail(RailTab::Knowledge)).is_empty(), "a list already read is not asked for again");
    assert_eq!(s.knowledge_visible("p"), vec!["knowledge:", "knowledge:internal"], "every folder starts folded");
    let fx = reduce(&mut s, Msg::KnowledgeToggleDir("knowledge".into(), "internal".into()));
    assert_eq!(fx, vec![Effect::ListKnowledgeDir("p".into(), "knowledge".into(), "internal".into())]);
    assert_eq!(s.knowledge_visible("p"), vec!["knowledge:", "knowledge:internal", "knowledge:internal/history", "knowledge:internal/spec"], "the history folder is folded by default");
    let fx = reduce(&mut s, Msg::KnowledgeToggleDir("knowledge".into(), "internal/spec".into()));
    assert_eq!(fx, vec![Effect::ListKnowledgeDir("p".into(), "knowledge".into(), "internal/spec".into())]);
    reduce(&mut s, Msg::KnowledgeDirListed("p".into(), "knowledge".into(), "internal/spec".into(), Ok(vec![serde_json::from_value(json!({"name": "a.md", "kind": "file", "size": 12})).unwrap(), serde_json::from_value(json!({"name": "diagram.png", "kind": "file", "size": 2048})).unwrap()])));
    assert_eq!(s.knowledge_visible("p"), vec!["knowledge:", "knowledge:internal", "knowledge:internal/history", "knowledge:internal/spec", "knowledge:internal/spec/a.md", "knowledge:internal/spec/diagram.png"], "a file the page cannot read as knowledge is a row too");
    reduce(&mut s, Msg::KnowledgeSelect(Some("knowledge:internal/spec/a.md".into())));
    let fx = reduce(&mut s, Msg::RailKey(RailKey::Open));
    assert!(matches!(&fx[0], Effect::LoadKnowledgeBody(p, key, r, path) if p == "p" && key == "know:knowledge:internal/spec/a.md" && r == "knowledge" && path == "internal/spec/a.md"));
    assert!(matches!(&s.tabs["p"][1], CentreTab::Knowledge { ref path, .. } if path == "internal/spec/a.md"));
    assert!(s.knowledge.tabs["know:knowledge:internal/spec/a.md"].loading);
    reduce(&mut s, Msg::KnowledgeBodyLoaded("know:knowledge:internal/spec/a.md".into(), Ok("# A\n".into())));
    assert_eq!(s.knowledge.tabs["know:knowledge:internal/spec/a.md"].content.as_deref(), Ok("# A\n"));
    reduce(&mut s, Msg::KnowledgeSelect(Some("knowledge:internal/spec".into())));
    reduce(&mut s, Msg::RailKey(RailKey::Left));
    assert_eq!(s.knowledge_visible("p"), vec!["knowledge:", "knowledge:internal", "knowledge:internal/history", "knowledge:internal/spec"], "Left folds the selected folder");
    reduce(&mut s, Msg::RailKey(RailKey::Right));
    assert!(s.knowledge_visible("p").contains(&"knowledge:internal/spec/a.md".to_string()), "Right unfolds it again");
    reduce(&mut s, Msg::KnowledgeToggleDir("knowledge".into(), "internal/history".into()));
    assert!(s.knowledge_visible("p").contains(&"knowledge:internal/history/b.md".to_string()), "the history folder unfolds when asked, and the fold is remembered");
    let fx = reduce(&mut s, Msg::KnowledgeLoaded("p".into(), knowledge(listed, None)));
    assert!(fx.contains(&Effect::ListKnowledgeDir("p".into(), "knowledge".into(), "internal/spec".into())), "a folder already listed is listed again, so a new file appears: {fx:?}");
    assert!(s.knowledge_visible("p").contains(&"knowledge:internal/history/b.md".to_string()), "the folds survive a refresh");
    reduce(&mut s, Msg::KnowledgeSelect(Some("knowledge:internal/history/c.md".into())));
    reduce(&mut s, Msg::KnowledgeFilter(crate::knowledge::Filter::Specs));
    assert_eq!(s.knowledge.selected, None);
    reduce(&mut s, Msg::KnowledgeText("nope".into()));
    reduce(&mut s, Msg::KnowledgeTextSettled("nope".into()));
    assert!(s.knowledge_rows("p").is_empty());
    reduce(&mut s, Msg::CloseTab("p".into(), "know:knowledge:internal/spec/a.md".into()));
    assert!(s.knowledge.tabs.is_empty());
    let mut s2 = AppState::default();
    s2.projects = vec![project("p")];
    s2.selected = Some("p".into());
    reduce(&mut s2, Msg::ShowRail(RailTab::Knowledge));
    reduce(&mut s2, Msg::KnowledgeLoaded("p".into(), Err(crate::api::ApiError::Refused { status: 404, code: "http-404".into(), message: "no route".into() })));
    assert!(s2.knowledge.errors.contains_key("p"));
    assert_eq!(reduce(&mut s2, Msg::ShowRail(RailTab::Knowledge)), vec![Effect::LoadKnowledge("p".into())]);
}

#[test]
fn a_knowledge_directory_inside_a_code_repository_is_the_root_of_the_page() {
    let mut s = AppState::default();
    s.projects = vec![serde_json::from_value(json!({"id": "p", "name": "p", "repo": "app", "project": {"repositories": [{"id": "app"}], "history_as_knowledge": {"repo": "app", "path": "docs/history"}}})).unwrap()];
    s.selected = Some("p".into());
    let entry = |path: &str, cat: &str| serde_json::from_value(json!({"id": "k", "repo": "app", "path": path, "title": path, "category": cat, "status": "final", "updated": "2026-12-01", "tags": []})).unwrap();
    let listed = |names: &[(&str, &str)]| names.iter().map(|(name, kind)| serde_json::from_value(json!({"name": name, "kind": kind})).unwrap()).collect::<Vec<FileEntry>>();
    let roots = vec![
        KnowledgeRoot { id: "design".into(), repo: "app".into(), path: "docs/design".into(), history: false },
        KnowledgeRoot { id: "history".into(), repo: "app".into(), path: "docs/history".into(), history: true },
    ];
    let entries = vec![entry("docs/design/a.md", "design"), entry("docs/history/t.md", "history")];
    let fx = reduce(&mut s, Msg::KnowledgeLoaded("p".into(), knowledge(entries.clone(), Some(roots.clone()))));
    assert!(fx.contains(&Effect::ListKnowledgeDir("p".into(), "app".into(), "docs/design".into())), "the declared knowledge directory is listed: {fx:?}");
    assert!(!fx.iter().any(|e| matches!(e, Effect::ListKnowledgeDir(_, _, p) if p.is_empty())), "the repository's own root is not listed: {fx:?}");
    s.knowledge.folders_mut("p", "app").listings.insert(String::new(), listed(&[("src", "dir"), ("docs", "dir"), ("README.txt", "file")]));
    assert_eq!(s.knowledge_visible("p"), vec!["app:docs/design", "app:docs/design/a.md", "app:docs/history"], "the page draws the declared knowledge directories and their documents, not the code around them: {:?}", s.knowledge_visible("p"));
    assert_eq!(reduce(&mut s, Msg::KnowledgeToggleDir("app".into(), "docs/history".into())), vec![Effect::ListKnowledgeDir("p".into(), "app".into(), "docs/history".into())]);
    assert!(s.knowledge_visible("p").contains(&"app:docs/history/t.md".to_string()), "the history folder unfolds when asked");
    let fx = reduce(&mut s, Msg::KnowledgeLoaded("p".into(), knowledge(entries, Some(roots))));
    assert!(fx.contains(&Effect::ListKnowledgeDir("p".into(), "app".into(), "docs/design".into())), "a refresh lists the knowledge directory again, so a new file appears: {fx:?}");
    assert!(s.knowledge_visible("p").contains(&"app:docs/history/t.md".to_string()), "and the folds survive it");
}

#[test]
fn two_projects_that_name_the_same_repository_keep_their_own_tree() {
    let both = |id: &str| serde_json::from_value::<Project>(json!({"id": id, "name": id, "repo": "knowledge", "project": {"repositories": [{"id": "knowledge"}], "history_as_knowledge": {"repo": "knowledge", "path": "internal/history"}}})).unwrap();
    let mut s = AppState::default();
    s.projects = vec![both("alpha"), both("beta")];
    s.selected = Some("alpha".into());
    let entry = |path: &str, cat: &str| serde_json::from_value(json!({"id": "k", "repo": "knowledge", "path": path, "title": path, "category": cat, "status": "final", "updated": "2026-12-01", "tags": []})).unwrap();
    let listed = |names: &[(&str, &str)]| names.iter().map(|(name, kind)| serde_json::from_value(json!({"name": name, "kind": kind})).unwrap()).collect::<Vec<FileEntry>>();
    reduce(&mut s, Msg::KnowledgeLoaded("alpha".into(), knowledge(vec![entry("internal/spec/alpha-only.md", "spec"), entry("internal/history/alpha-done.md", "history")], None)));
    reduce(&mut s, Msg::KnowledgeDirListed("alpha".into(), "knowledge".into(), String::new(), Ok(listed(&[("internal", "dir"), ("roles", "dir"), ("alpha-only-note.md", "file"), ("README.md", "file")]))));
    reduce(&mut s, Msg::KnowledgeLoaded("beta".into(), knowledge(vec![entry("internal/spec/beta-only.md", "spec"), entry("internal/history/beta-done.md", "history")], None)));
    reduce(&mut s, Msg::KnowledgeDirListed("beta".into(), "knowledge".into(), String::new(), Ok(listed(&[("internal", "dir"), ("beta-only.md", "file")]))));
    let alpha = s.knowledge_visible("alpha");
    assert!(alpha.contains(&"knowledge:alpha-only-note.md".to_string()), "alpha draws the listing alpha asked for, though beta answered after it: {alpha:?}");
    assert!(!alpha.iter().any(|id| id.contains("beta")), "beta's names are not on alpha's page: {alpha:?}");
    let beta = s.knowledge_visible("beta");
    assert!(beta.contains(&"knowledge:beta-only.md".to_string()), "beta draws the listing beta asked for: {beta:?}");
    assert!(!beta.iter().any(|id| id.contains("alpha")), "alpha's names are not on beta's page: {beta:?}");
    assert_eq!(reduce(&mut s, Msg::KnowledgeToggleDir("knowledge".into(), "internal".into())), vec![Effect::ListKnowledgeDir("alpha".into(), "knowledge".into(), "internal".into())]);
    s.selected = Some("beta".into());
    assert_eq!(reduce(&mut s, Msg::KnowledgeToggleDir("knowledge".into(), "internal".into())), vec![Effect::ListKnowledgeDir("beta".into(), "knowledge".into(), "internal".into())], "beta asks for its own listing, though alpha listed that folder");
    assert!(s.knowledge_visible("beta").contains(&"knowledge:internal".to_string()), "beta's folder is unfolded");
    s.selected = Some("alpha".into());
    assert!(s.knowledge_visible("alpha").contains(&"knowledge:internal".to_string()), "and alpha's is still unfolded");
    reduce(&mut s, Msg::KnowledgeToggleDir("knowledge".into(), "internal/history".into()));
    assert!(s.knowledge_visible("alpha").contains(&"knowledge:internal/history/alpha-done.md".to_string()), "alpha's history is unfolded");
    assert!(!s.knowledge_visible("beta").contains(&"knowledge:internal/history/beta-done.md".to_string()), "beta's history is still folded: the fold is the project's own");
}

#[test]
fn a_knowledge_refresh_that_reads_the_same_asks_the_window_for_no_frame() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    let entry = |path: &str| serde_json::from_value(json!({"id": "k", "repo": "knowledge", "path": path, "title": path, "category": "spec", "status": "final", "updated": "2026-12-01", "tags": []})).unwrap();
    let listed = vec![entry("internal/spec/a.md")];
    let root: Vec<FileEntry> = vec![serde_json::from_value(json!({"name": "internal", "kind": "dir"})).unwrap()];
    reduce(&mut s, Msg::KnowledgeLoaded("p".into(), knowledge(listed.clone(), None)));
    reduce(&mut s, Msg::KnowledgeDirListed("p".into(), "knowledge".into(), String::new(), Ok(root.clone())));
    let fx = reduce(&mut s, Msg::KnowledgeLoaded("p".into(), knowledge(listed, None)));
    assert!(fx.contains(&Effect::ListKnowledgeDir("p".into(), "knowledge".into(), String::new())), "the folders are listed again, so a new file appears: {fx:?}");
    assert!(s.unchanged, "the same knowledge list asks the window for no frame");
    reduce(&mut s, Msg::KnowledgeDirListed("p".into(), "knowledge".into(), String::new(), Ok(root)));
    assert!(s.unchanged, "and neither does a folder listing that reads the same");
    let more: Vec<FileEntry> = vec![serde_json::from_value(json!({"name": "internal", "kind": "dir"})).unwrap(), serde_json::from_value(json!({"name": "new.md", "kind": "file"})).unwrap()];
    reduce(&mut s, Msg::KnowledgeDirListed("p".into(), "knowledge".into(), String::new(), Ok(more)));
    assert!(!s.unchanged, "a new file in a folder is a change the window draws");
}

#[test]
fn a_folder_the_listing_marks_opaque_is_not_opened() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    reduce(&mut s, Msg::ShowRail(RailTab::Knowledge));
    let entry = |path: &str| serde_json::from_value(json!({"id": "k", "repo": "knowledge", "path": path, "title": path, "category": "spec", "status": "final", "updated": "2026-12-01", "tags": []})).unwrap();
    reduce(&mut s, Msg::KnowledgeLoaded("p".into(), knowledge(vec![entry("internal/spec/a.md")], None)));
    let root: Vec<FileEntry> = vec![
        serde_json::from_value(json!({"name": "internal", "kind": "dir"})).unwrap(),
        serde_json::from_value(json!({"name": "node_modules", "kind": "dir", "opaque": true})).unwrap(),
    ];
    reduce(&mut s, Msg::KnowledgeDirListed("p".into(), "knowledge".into(), String::new(), Ok(root)));
    let row = s.knowledge_rows("p").into_iter().find(|r| r.path == "node_modules").expect("the opaque folder is a row");
    assert!(!row.expandable && !row.open, "the listing says the tree does not walk into it");
    reduce(&mut s, Msg::KnowledgeSelect(Some(row.id)));
    assert!(reduce(&mut s, Msg::RailKey(RailKey::Open)).is_empty(), "Enter does not open it");
    assert!(reduce(&mut s, Msg::RailKey(RailKey::Right)).is_empty(), "and neither does Right: the server is not asked to list it");
    assert!(s.knowledge_rows("p").iter().all(|r| !r.path.starts_with("node_modules/")), "no child of it is drawn");
}

#[test]
fn a_knowledge_search_waits_for_the_pause_and_matches_a_body() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    let entry = |path: &str, title: &str, tags: &[&str]| serde_json::from_value(json!({"id": "k", "repo": "knowledge", "path": path, "title": title, "category": "design", "status": "final", "updated": "2026-12-01", "tags": tags})).unwrap();
    reduce(&mut s, Msg::KnowledgeLoaded("p".into(), knowledge(vec![entry("design/a.md", "Review the landing", &[]), entry("design/b.md", "Tag rule", &["review"]), entry("design/c.md", "A body note", &[])], None)));
    assert!(reduce(&mut s, Msg::KnowledgeText("review".into())).is_empty());
    assert_eq!(s.knowledge.draft, "review");
    assert_eq!(s.knowledge.text, "");
    assert!(!s.knowledge_visible("p").contains(&"knowledge:design/a.md".to_string()), "nothing has narrowed yet: the folder is folded");
    let fx = reduce(&mut s, Msg::KnowledgeTextSettled("review".into()));
    assert_eq!(s.knowledge.text, "review");
    assert_eq!(crate::knowledge::match_count(&s.knowledge_rows("p")), 2, "the title and the tag");
    assert_eq!(fx, vec![Effect::LoadKnowledgeSearchBody("p".into(), "knowledge:design/c.md".into(), "knowledge".into(), "design/c.md".into())], "the one row the metadata did not match");
    reduce(&mut s, Msg::KnowledgeSearchBodyLoaded("p".into(), "knowledge:design/c.md".into(), Ok("---\ntitle: A body note\n---\n\nThe reviewer reads it.\n".into())));
    assert_eq!(crate::knowledge::match_count(&s.knowledge_rows("p")), 3);
    reduce(&mut s, Msg::KnowledgeText("revie".into()));
    reduce(&mut s, Msg::KnowledgeTextSettled("revie".into()));
    reduce(&mut s, Msg::KnowledgeText("review".into()));
    reduce(&mut s, Msg::KnowledgeTextSettled("revie".into()));
    assert_eq!(s.knowledge.text, "revie", "the late settle of an older text changes nothing while the box holds another");
    reduce(&mut s, Msg::KnowledgeTextSettled("review".into()));
    assert_eq!(s.knowledge.text, "review");
    assert!(reduce(&mut s, Msg::KnowledgeTextSettled("review".into())).is_empty());
}

#[test]
fn closing_the_reader_returns_to_the_tab_before_it() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    reduce(&mut s, Msg::OpenTab("p".into(), CentreTab::Task("t1".into())));
    reduce(&mut s, Msg::OpenTab("p".into(), CentreTab::Task("t2".into())));
    reduce(&mut s, Msg::OpenTab("p".into(), CentreTab::Knowledge { repo: "k".into(), path: "a.md".into(), title: "A".into() }));
    assert_eq!(s.active_of("p").key(), "know:k:a.md");
    reduce(&mut s, Msg::CloseActiveTab);
    assert_eq!(s.tabs_of("p").iter().map(|t| t.key()).collect::<Vec<_>>(), vec!["chat", "task:t1", "task:t2"]);
    assert_eq!(s.active_of("p").key(), "task:t2", "the pane the reader was opened from");
    reduce(&mut s, Msg::OpenTab("p".into(), CentreTab::Knowledge { repo: "k".into(), path: "b.md".into(), title: "B".into() }));
    reduce(&mut s, Msg::CloseTab("p".into(), "task:t1".into()));
    reduce(&mut s, Msg::CloseTab("p".into(), "task:t2".into()));
    reduce(&mut s, Msg::CloseActiveTab);
    assert_eq!(s.active_of("p"), CentreTab::Chat);
}

#[test]
fn selecting_a_delivery_mode_emits_the_effect_and_applies_the_saved_mode_to_bot_header() {
    let mut s = AppState::default();
    s.bots.insert("p".into(), vec![serde_json::from_value(json!({"id": "s1", "name": "nightwatch", "project": "p", "delivery_mode": "off"})).unwrap()]);
    s.chat.insert("p".into(), ChatState { session_id: Some("s1".into()), bot_name: Some("nightwatch".into()), ..Default::default() });
    assert_eq!(s.bot_header("p").unwrap().delivery_mode, "off");
    assert_eq!(reduce(&mut s, Msg::SetBotDelivery("p".into(), "nightwatch".into(), "task-pr".into())), vec![Effect::SetBotDelivery("p".into(), "nightwatch".into(), "task-pr".into())]);
    assert!(reduce(&mut s, Msg::BotDeliverySaved("p".into(), "nightwatch".into(), "task-pr".into(), Ok("task-pr".into()))).is_empty());
    assert_eq!(s.bot_header("p").unwrap().delivery_mode, "task-pr");
}
