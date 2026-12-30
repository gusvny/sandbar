fn nothing_runs(h: &mut Harness) {
    h.dispatch(Msg::TasksLoaded("harbor".into(), Ok(Vec::new())));
    h.dispatch(Msg::TasksLoaded("driftwood".into(), Ok(Vec::new())));
    h.pump();
}

fn a_bundle_cli(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("sandbar-ui-quit-{name}"));
    std::fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
    path
}

#[gpui::test]
fn the_application_menu_quit_dispatches_quitapp_and_the_quit_path_runs(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "quit-menu", W, H);
    let menu = ui_app::menus().into_iter().next().expect("the application menu");
    assert_eq!(menu.name.as_str(), strings::t("app.name"), "the application menu is the app's own");
    let quit = menu.items.into_iter().find_map(|item| match item {
        gpui::MenuItem::Action { name, action, .. } => Some((name, action)),
        _ => None,
    }).expect("the application menu offers Quit");
    assert_eq!(quit.0.as_str(), strings::t("app.quit"), "the item is the menu bar's Quit");
    assert!(quit.1.as_any().downcast_ref::<QuitApp>().is_some(), "the item dispatches QuitApp, not the system's own terminate");

    nothing_runs(&mut h);
    h.dispatch_app_action(QuitApp);
    assert_eq!(h.quit_log(), vec!["quit".to_owned()], "the menu's road ran the quit path once");
}

#[gpui::test]
fn a_quit_while_a_round_and_a_turn_run_asks_first_naming_them_then_stops_the_stack_and_goes(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "quit-asks", W, H);
    let cli = a_bundle_cli("asks");
    h.owns_stack(cli.clone());
    h.fake.set_session_busy("s-orca", true);
    h.tick();
    let effects_before = h.effects().len();

    h.dispatch_app_action(QuitApp);
    assert!(h.quit_log().is_empty(), "nothing stops before the person answers: {:?}", h.quit_log());
    let inside = h.texts_within("quit-in-flight");
    let line = inside.join(" ");
    assert!(line.contains(&strings::t("quit.title")) || h.has_text(strings::t("quit.title")), "the confirmation is on screen: {}", h.text_snapshot());
    assert!(line.contains("Sort the rail"), "the line names the running task: {line}");
    assert!(line.contains("t-running"), "{line}");
    assert!(line.contains("Orca"), "the line names the session mid-turn: {line}");
    assert!(!line.contains("Make the divider drag land"), "a task waiting for the person is not stopped mid-round: {line}");
    assert_eq!(h.effects().len(), effects_before, "the window asks the control plane nothing new for a quit");

    h.click("sheet-ok");
    assert_eq!(h.quit_log(), vec![format!("down {}", cli.display()), "quit".to_owned()], "down runs before the window goes");
}

#[gpui::test]
fn the_window_close_is_the_same_act_as_quit(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "quit-close", W, H);
    let cli = a_bundle_cli("close");
    h.owns_stack(cli.clone());

    assert!(!h.close_window(), "the window does not go before the person answers");
    assert!(h.quit_log().is_empty());
    assert!(h.has_text("Sort the rail"), "the close control asks the same question: {}", h.text_snapshot());

    h.click("sheet-cancel");
    assert_eq!(h.read(|s| s.state.quit), sandbar_ui::state::Quit::Idle);
    assert!(h.quit_log().is_empty(), "cancelling leaves the window open and the engine running");

    assert!(!h.close_window());
    h.click("sheet-ok");
    assert_eq!(h.quit_log(), vec![format!("down {}", cli.display()), "quit".to_owned()], "the close control stops what the launch started, then goes");
}

#[gpui::test]
fn a_window_that_started_no_stack_quits_without_stopping_anything(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "quit-bare", W, H);
    h.dispatch_app_action(QuitApp);
    assert_eq!(h.quit_log(), vec!["quit".to_owned()], "a bare launch owns nothing to stop");
    assert!(h.read(|s| s.state.notice.is_none()), "the closing window is its own confirmation: the way out raises no notice");
    assert!(h.bounds_or_none("app-notice").is_none(), "and no card is drawn on the way out");
}

#[gpui::test]
fn the_quit_key_binding_still_names_quitapp(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "quit-keys", W, H);
    let cmd_q = gpui::KeybindingKeystroke::from_keystroke(gpui::Keystroke::parse("cmd-q").unwrap());
    assert_eq!(h.bindings_for(&QuitApp), vec![cmd_q], "⌘Q is still the QuitApp binding");
}
