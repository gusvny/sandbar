#[gpui::test]
fn the_bots_section_shows_the_auto_approve_switch_beside_the_reopen_one_it_saves_at_once_and_the_window_wears_its_mark_only_while_the_setting_is_on(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "auto-approve-mark", W, H);
    let mark = strings::t("settings.auto_approve_mark");
    assert!(!h.has_text(mark), "nothing is known yet: no mark:\n{}", h.text_snapshot());
    let off = sandbar_ui::settings::Settings::default();
    h.dispatch(Msg::SettingsLoaded(Ok(off)));
    assert!(!h.has_text(mark), "off, the default: no mark, a merge ticket waits for a person:\n{}", h.text_snapshot());
    let on = sandbar_ui::settings::Settings { auto_approve_merges: true, ..off };
    h.dispatch(Msg::SettingsLoaded(Ok(on)));
    h.pump();
    let at = h.bounds("auto-approve-mark");
    assert!(at.right() <= px(W) && at.right() >= px(W - 220.) && at.top() >= px(0.) && at.bottom() <= px(40.), "the mark sits at the top-right of the window, in its top bar: {at:?}");
    assert_eq!(texts_in(&mut h, at), vec![mark.to_owned()], "and says what is on:\n{}", h.text_snapshot());
    assert_eq!(colour_of(&mut h, mark), Some(h.read(|s| s.theme.warn)), "in the colour of a warning");
    h.dispatch(Msg::SettingsLoaded(Ok(off)));
    assert!(!h.has_text(mark), "off again: the mark goes at once:\n{}", h.text_snapshot());

    let mut h = Harness::open(cx, "auto-approve-switch", W, H);
    let mark = strings::t("settings.auto_approve_mark");
    h.click("open-settings");
    h.click("settings-seg-settings.bots");
    h.dispatch(Msg::SettingsLoaded(Ok(off)));
    for word in [strings::t("settings.bots.auto_approve"), strings::t("settings.bots.auto_approve_why")] {
        assert!(h.has_text(word), "the section shows {word:?}:\n{}", h.text_snapshot());
    }
    let (reopen, approve) = (h.bounds("settings-auto-reopen"), h.bounds("settings-auto-approve"));
    assert!(approve.top() > reopen.bottom() && (approve.left() - reopen.left()).abs() <= px(1.), "the switch stands beside the reopen one, on the same line of the section: {reopen:?} {approve:?}");
    assert!(!h.read(|s| s.state.settings.auto_approve_merges), "off until the switch is flipped");
    let patches = |h: &mut Harness| {
        h.effects()
            .into_iter()
            .filter_map(|e| match e {
                Effect::SaveSettings(patch) => Some(patch),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    h.click("settings-auto-approve");
    assert_eq!(patches(&mut h), vec![json!({"auto_approve_merges": true})], "the switch saves at once, and only itself");
    assert!(!h.read(|s| s.state.settings_known) && !h.read(|s| s.state.auto_approve_mark()) && !h.has_text(mark), "the fake control plane refused the save, and the truth was read back: nothing is known, so no mark is worn:\n{}", h.text_snapshot());
    h.dispatch(Msg::SettingsLoaded(Ok(on)));
    assert!(h.has_text(mark), "the window wears the mark while the sheet is open too:\n{}", h.text_snapshot());
    h.click("settings-auto-approve");
    assert_eq!(patches(&mut h), vec![json!({"auto_approve_merges": true}), json!({"auto_approve_merges": false})], "one patch per flip, off again a patch of its own");
    assert!(!h.read(|s| s.state.auto_approve_mark()) && !h.has_text(mark), "the mark goes with it:\n{}", h.text_snapshot());
    assert!(!patches(&mut h).iter().any(|p| p.get("bot_auto_reopen").is_some() || p.get("bot_reopen_at_tokens").is_some()), "the other settings are not sent with it");
}
