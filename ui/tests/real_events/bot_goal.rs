#[gpui::test]
fn clear_goal_is_offered_only_to_a_bot_with_a_goal_and_clears_it_through_the_server(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-clear-goal", W, H);
    let goal = "daily: the whole fault suite green";
    let clear = strings::t("bot.clear_goal");
    let clear_row = format!("menu-{clear}");
    let menu_open = |h: &mut Harness| h.has_text(strings::t("chat.end_session"));
    let goal_of = |h: &mut Harness, id: &str| h.read(|s| s.state.sessions["harbor"].iter().find(|s| s.id == id).and_then(|s| s.bot_goal.clone()));
    open_session(&mut h, "s-nightwatch");
    h.click("bot-block-row");
    assert!(h.has_text(goal), "the goal is in the header before:\n{}", h.text_snapshot());
    let row = h.bounds("sidebar-row-s-nightwatch");
    assert!(texts_in(&mut h, row).iter().any(|t| t == goal), "…and in the sidebar's row: {:?}", texts_in(&mut h, row));
    assert!(!h.has_text(&clear), "no menu, no row to clear it");

    h.click("sbmenu-s-nightwatch");
    assert!(menu_open(&mut h) && h.has_text(&clear), "a bot with a goal offers to clear it:\n{}", h.text_snapshot());
    assert!(h.fake.goal_posts().is_empty() && !h.fake.requests().iter().any(|r| r.ends_with("/goal")), "opening the menu asks the server for nothing: {:?}", h.fake.requests());
    h.dispatch(Msg::CloseMenu);
    assert!(!menu_open(&mut h), "the menu closed");

    h.fake.set_bot_goal("s-watcher", "");
    h.poll_events();
    assert_eq!(goal_of(&mut h, "s-watcher"), None, "watcher lost its goal elsewhere, and the event says so here");
    h.click("sbmenu-s-watcher");
    assert!(menu_open(&mut h), "watcher's menu is open:\n{}", h.text_snapshot());
    assert!(!h.has_text(&clear), "a bot without a goal has nothing to clear:\n{}", h.text_snapshot());
    h.dispatch(Msg::CloseMenu);

    h.click("sbmenu-s-kelp");
    assert!(menu_open(&mut h), "a person's session has its menu:\n{}", h.text_snapshot());
    assert!(!h.has_text(&clear), "…with no row to clear a goal:\n{}", h.text_snapshot());
    h.dispatch(Msg::CloseMenu);
    assert!(!menu_open(&mut h) && h.fake.goal_posts().is_empty(), "and still nothing was asked of the server");

    h.click("sbmenu-s-nightwatch");
    h.click(&clear_row);
    assert_eq!(h.fake.requests().iter().filter(|r| r.ends_with("/goal")).cloned().collect::<Vec<_>>(), vec!["POST /v1/bots/nightwatch/goal"], "clearing is the CLI's route, by the bot's name: {:?}", h.fake.requests());
    assert_eq!(h.fake.goal_posts(), vec![("/v1/bots/nightwatch/goal".to_owned(), json!({"goal": "", "project": "harbor"}))], "with an empty goal and the project, and no actor named");
    assert!(h.read(|s| s.state.menu.is_none()) && !menu_open(&mut h) && !h.has_text(&clear), "the menu closed on the click:\n{}", h.text_snapshot());

    assert!(!h.has_text(goal), "the goal left the header at once:\n{}", h.text_snapshot());
    assert!(h.has_text("bot/nightwatch"), "…and the header keeps the branch alone:\n{}", h.text_snapshot());
    let row = h.bounds("sidebar-row-s-nightwatch");
    assert!(!texts_in(&mut h, row).iter().any(|t| t == goal), "…and it left the sidebar's row: {:?}", texts_in(&mut h, row));
    assert_eq!(h.read(|s| s.state.chat("harbor").bot_goal.clone()), None, "the open chat holds no goal");
    assert_eq!(goal_of(&mut h, "s-nightwatch"), None, "nor its row");
    assert!(h.read(|s| s.state.notice.is_none()) && !h.has_text(strings::t("notice.dismiss")), "the goal leaving the header and the row is the confirmation: no window notice\n{}", h.text_snapshot());

    h.click("sbmenu-s-nightwatch");
    assert!(menu_open(&mut h) && !h.has_text(&clear), "a cleared goal leaves no row to clear again:\n{}", h.text_snapshot());
    h.dispatch(Msg::CloseMenu);

    h.perform_effect(Effect::LoadSessions("harbor".into()));
    assert_eq!(goal_of(&mut h, "s-nightwatch"), None, "the server's own list says the goal is gone");
    h.poll_events();
    assert!(!h.has_text(goal) && h.read(|s| s.state.notice.is_none()), "the event that says the same changes nothing:\n{}", h.text_snapshot());
    assert_eq!(h.fake.goal_posts().len(), 1, "nothing was asked twice");
}
