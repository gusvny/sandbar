#[gpui::test]
fn the_bots_section_shows_the_switch_and_the_threshold_and_the_switch_saves_at_once(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bots-section", W, H);
    h.click("open-settings");
    h.click("settings-seg-settings.bots");
    assert!(h.has_text(strings::t("settings.bots")), "Bots is a section of Settings:\n{}", h.text_snapshot());
    assert!(h.has_text(strings::t("settings.bots.unavailable")), "a control plane that keeps no settings says so:\n{}", h.text_snapshot());
    let kept = sandbar_ui::settings::Settings { bot_auto_reopen: false, bot_reopen_at_tokens: 60_000, ..sandbar_ui::settings::Settings::default() };
    h.dispatch(Msg::SettingsLoaded(Ok(kept)));
    for word in [strings::t("settings.bots.auto_reopen"), strings::t("settings.bots.reopen_at"), strings::t("settings.bots.tokens"), "60000"] {
        assert!(h.has_text(word), "the section shows {word:?}:\n{}", h.text_snapshot());
    }
    assert!(!h.has_text(strings::t("settings.bots.unavailable")), "once the settings are read:\n{}", h.text_snapshot());

    let patches = |h: &mut Harness| h.effects().into_iter().filter_map(|e| match e {
        Effect::SaveSettings(patch) => Some(patch),
        _ => None,
    }).collect::<Vec<_>>();
    h.click("settings-reopen-at");
    h.keys("cmd-a");
    h.type_text("87000");
    h.keys("enter");
    assert_eq!(patches(&mut h), vec![json!({"bot_reopen_at_tokens": 87000})], "a threshold typed and entered is saved on its own");
    assert!(h.has_text("PATCH /v1/settings"), "the fake control plane refused the save, and the refusal is said in words:\n{}", h.text_snapshot());
    assert!(h.has_text(strings::t("settings.bots.unavailable")), "a refused save reads the truth back, and a control plane that keeps no settings says so:\n{}", h.text_snapshot());

    h.dispatch(Msg::SettingsLoaded(Ok(kept)));
    h.click("settings-auto-reopen");
    assert!(patches(&mut h).contains(&json!({"bot_auto_reopen": true})), "the switch saves at once, and only itself: {:?}", patches(&mut h));
    assert!(h.read(|s| s.state.settings.bot_auto_reopen), "and shows on at once");
}

#[gpui::test]
fn the_bot_block_offers_reopen_and_it_waits_while_a_turn_runs(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-reopen", W, H);
    open_session(&mut h, "s-nightwatch");
    h.click("bot-block-row");
    assert!(h.bounds_or_none("bot-reopen").is_some(), "a bot's block offers Reopen beside the goal:\n{}", h.text_snapshot());
    assert!(h.has_text(strings::t("bot.reopen")), "{}", h.text_snapshot());
    h.click("bot-reopen");
    assert!(h.effects().iter().any(|e| matches!(e, Effect::ReopenSession(id) if id == "s-nightwatch")), "the click asks the control plane: {:?}", h.effects());

    let mut h = Harness::open(cx, "bot-reopen-busy", W, H);
    open_session(&mut h, "s-nightwatch");
    h.click("bot-block-row");
    h.dispatch(Msg::TurnStarted("s-nightwatch".into()));
    assert!(h.has_text(strings::t("bot.reopen")), "offered still while a turn runs:\n{}", h.text_snapshot());
    let before = h.effects().len();
    h.click("bot-reopen");
    assert!(!h.effects()[before..].iter().any(|e| matches!(e, Effect::ReopenSession(_))), "but a click on it asks nothing: {:?}", &h.effects()[before..]);

    open_session(&mut h, "s-kelp");
    assert!(!h.has_text(strings::t("bot.reopen")), "a person's own session has no reopen:\n{}", h.text_snapshot());
}
