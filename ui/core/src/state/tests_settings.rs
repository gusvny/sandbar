
#[test]
fn the_switch_shows_what_the_control_plane_keeps_and_flipping_it_patches_only_the_switch() {
    let mut s = AppState::default();
    assert_eq!(s.settings, crate::settings::Settings::default(), "off, and half the session budget, until the control plane says otherwise");
    assert!(!s.settings_known, "and not yet read");
    let kept = crate::settings::Settings { bot_auto_reopen: true, bot_reopen_at_tokens: 60_000, ..crate::settings::Settings::default() };
    assert!(reduce(&mut s, Msg::SettingsLoaded(Ok(kept))).is_empty());
    assert_eq!((s.settings.bot_auto_reopen, s.settings_known, s.reopen_at_text()), (true, true, "60000".to_owned()), "the switch's value and the field's text are the control plane's");
    assert_eq!(reduce(&mut s, Msg::SetAutoReopen(false)), vec![Effect::SaveSettings(json!({"bot_auto_reopen": false}))], "the switch patches only itself");
    assert_eq!((s.settings.bot_auto_reopen, s.settings.bot_reopen_at_tokens), (false, 60_000), "the flip shows at once and the threshold is not sent with it");
    assert_eq!(reduce(&mut s, Msg::SetAutoReopen(true)), vec![Effect::SaveSettings(json!({"bot_auto_reopen": true}))]);
    let refused = Err(crate::api::ApiError::Refused { status: 400, code: "settings-refused".into(), message: "the settings cannot be kept".into() });
    assert_eq!(reduce(&mut s, Msg::SettingsKept(refused)), vec![Effect::LoadSettings], "a refused save reads the truth back");
    assert!(s.notice.as_ref().is_some_and(|n| n.text == "the settings cannot be kept"), "{:?}", s.notice);
    reduce(&mut s, Msg::SettingsLoaded(Ok(kept)));
    assert!(s.settings.bot_auto_reopen, "the switch returns to what the control plane keeps");
    reduce(&mut s, Msg::SettingsLoaded(Err(crate::api::ApiError::Refused { status: 404, code: "no-such-route".into(), message: "GET /v1/settings".into() })));
    assert!(!s.settings_known, "a control plane without the settings route says so, and keeps the last word it had");
}

#[test]
fn the_threshold_field_patches_a_whole_number_and_keeps_on_the_page_what_cannot_be_kept() {
    let mut s = AppState::default();
    reduce(&mut s, Msg::SettingsLoaded(Ok(crate::settings::Settings::default())));
    reduce(&mut s, Msg::ReopenAtTyped("87,000".into()));
    assert_eq!(s.reopen_at_text(), "87,000", "while typing, the field shows what was typed");
    assert!(reduce(&mut s, Msg::ReopenAtSet).is_empty(), "a text that is not a number sends nothing");
    assert_eq!((s.reopen_at_problem, s.settings.bot_reopen_at_tokens), (Some("settings.bots.reopen_at_number"), 75_000));
    reduce(&mut s, Msg::ReopenAtTyped("0".into()));
    assert!(reduce(&mut s, Msg::ReopenAtSet).is_empty(), "nor one the control plane would refuse");
    assert_eq!(s.reopen_at_problem, Some("settings.bots.reopen_at_range"));
    reduce(&mut s, Msg::ReopenAtTyped(" 87000 ".into()));
    assert_eq!(s.reopen_at_problem, None, "typing clears the sentence");
    assert_eq!(reduce(&mut s, Msg::ReopenAtSet), vec![Effect::SaveSettings(json!({"bot_reopen_at_tokens": 87000}))], "a number patches the threshold alone");
    assert_eq!((s.settings.bot_auto_reopen, s.settings.bot_reopen_at_tokens, s.reopen_at.clone(), s.reopen_at_problem), (false, 87_000, None, None), "the switch is not sent with it and the field shows the kept value again");
    reduce(&mut s, Msg::ReopenAtTyped("87000".into()));
    assert!(reduce(&mut s, Msg::ReopenAtSet).is_empty(), "the kept value sent again sends nothing");
    reduce(&mut s, Msg::SettingsKept(Ok(crate::settings::Settings { bot_auto_reopen: true, bot_reopen_at_tokens: 87_000, ..crate::settings::Settings::default() })));
    assert_eq!(s.settings, crate::settings::Settings { bot_auto_reopen: true, bot_reopen_at_tokens: 87_000, ..crate::settings::Settings::default() }, "the answer is the settings as kept, switch and all");
    reduce(&mut s, Msg::ReopenAtTyped("abc".into()));
    reduce(&mut s, Msg::ReopenAtSet);
    assert_eq!(s.reopen_at_problem, Some("settings.bots.reopen_at_number"));
    reduce(&mut s, Msg::SetAutoReopen(false));
    assert_eq!((s.reopen_at, s.reopen_at_problem), (None, None), "the switch clears a draft that was refused");
}

#[test]
fn the_auto_approve_switch_patches_only_itself_and_the_window_wears_its_mark_only_while_the_setting_is_on_and_known() {
    let mut s = AppState::default();
    assert!(!s.auto_approve_mark(), "nothing is known yet: no mark");
    reduce(&mut s, Msg::SettingsLoaded(Ok(crate::settings::Settings::default())));
    assert!(!s.auto_approve_mark(), "off, the default: a merge ticket waits for a person, and no mark is worn");
    assert_eq!(reduce(&mut s, Msg::SetAutoApproveMerges(true)), vec![Effect::SaveSettings(json!({"auto_approve_merges": true}))], "the switch patches only itself");
    assert!(s.auto_approve_mark(), "on at once, the mark with it");
    assert_eq!((s.settings.bot_auto_reopen, s.settings.bot_reopen_at_tokens), (false, 75_000), "the other settings are not sent with it, and do not change");
    let refused = Err(crate::api::ApiError::Refused { status: 403, code: "settings-need-a-person".into(), message: "the settings are a person's to change".into() });
    assert_eq!(reduce(&mut s, Msg::SettingsKept(refused)), vec![Effect::LoadSettings], "a refused save reads the truth back");
    assert!(s.notice.as_ref().is_some_and(|n| n.text == "the settings are a person's to change"), "{:?}", s.notice);
    reduce(&mut s, Msg::SettingsLoaded(Ok(crate::settings::Settings::default())));
    assert!(!s.auto_approve_mark(), "and the mark goes with the truth");
    reduce(&mut s, Msg::SettingsLoaded(Ok(crate::settings::Settings { auto_approve_merges: true, ..crate::settings::Settings::default() })));
    assert_eq!(reduce(&mut s, Msg::SetAutoApproveMerges(false)), vec![Effect::SaveSettings(json!({"auto_approve_merges": false}))], "off again is a patch of its own too");
    assert!(!s.auto_approve_mark());
    reduce(&mut s, Msg::SettingsLoaded(Ok(crate::settings::Settings { auto_approve_merges: true, ..crate::settings::Settings::default() })));
    assert!(s.auto_approve_mark());
    reduce(&mut s, Msg::SettingsLoaded(Err(crate::api::ApiError::Refused { status: 404, code: "no-such-route".into(), message: "GET /v1/settings".into() })));
    assert!(!s.auto_approve_mark(), "a control plane that cannot say keeps no mark up: a mark needs the control plane's word");
}

#[test]
fn the_bots_section_of_the_settings_reads_the_settings_again() {
    let mut s = AppState::default();
    s.sheet = Some(Sheet::Settings { section: SettingsSection::Gateway });
    assert_eq!(reduce(&mut s, Msg::SettingsSection(SettingsSection::Bots)), vec![Effect::LoadSettings], "the section shows what the control plane keeps now");
    assert_eq!(s.sheet, Some(Sheet::Settings { section: SettingsSection::Bots }));
    assert!(!reduce(&mut s, Msg::SettingsSection(SettingsSection::Appearance)).contains(&Effect::LoadSettings), "the other sections do not ask");
}

#[test]
fn reopen_is_offered_on_an_open_bot_session_and_enabled_only_while_nothing_runs_in_it() {
    let mut s = AppState::default();
    assert_eq!(s.reopen_action("p"), None, "no session is open");
    s.open_chat("p", "s-bot");
    s.chat_session_mut("s-bot").bot_name = Some("nightwatch".into());
    assert_eq!(s.reopen_action("p"), Some(("s-bot".into(), crate::settings::Reopen { enabled: true })), "a bot's session at rest");
    s.chat_session_mut("s-bot").streaming = true;
    assert_eq!(s.reopen_action("p"), Some(("s-bot".into(), crate::settings::Reopen { enabled: false })), "the action's enabled state follows the turn that runs in it");
    s.chat_session_mut("s-bot").streaming = false;
    s.chat_session_mut("s-bot").ended = true;
    assert_eq!(s.reopen_action("p"), None, "an ended session is not reopened");
    s.chat_session_mut("s-bot").ended = false;
    s.open_chat("q", "s-person");
    assert_eq!(s.reopen_action("q"), None, "a person's own session is not reopened in this version");

    let fx = reduce(&mut s, Msg::ReopenSession("s-bot".into()));
    assert_eq!(fx, vec![Effect::ReopenSession("s-bot".into())], "the action is the server's to do");
    assert_eq!(s.reopen_action("p"), Some(("s-bot".into(), crate::settings::Reopen { enabled: false })), "while the hand-over turn runs elsewhere the action waits");
    assert!(reduce(&mut s, Msg::ReopenSession("s-bot".into())).is_empty(), "and a second click sends nothing");
    let successor: Session = serde_json::from_value(json!({"id":"s-new","project":"p","role":"bot","title":"nightwatch (p)","kind":"bot","bot_name":"nightwatch","bot_goal":"keep the suite green"})).unwrap();
    let fx = reduce(&mut s, Msg::SessionReopened("s-bot".into(), Ok(successor)));
    assert_eq!(fx, vec![Effect::LoadSession("s-new".into()), Effect::LoadSessions("p".into()), Effect::LoadBots("p".into()), Effect::LoadSubscriptions("s-new".into())], "the successor is read where the old one was open, and the lists again");
    assert_eq!(s.chat_open.get("p").map(String::as_str), Some("s-new"), "when the successor answers, the UI opens it");
    assert_eq!((s.chat("s-bot").ended, s.chat("s-bot").streaming), (true, false), "the old session reads as closed where it was open");
    assert!(s.chat("s-bot").hint.as_deref().is_some_and(|h| h == strings::t("chat.reopened")), "{:?}", s.chat("s-bot").hint);
    assert!(s.notice.is_none(), "the successor opening in place is the confirmation: no window notice");
    assert!(s.reopening.is_empty(), "the way is free again");
    assert_eq!(s.sessions["p"][0].id, "s-new", "the successor is listed at once, before the list is read again");

    let busy = Err(crate::api::ApiError::Refused { status: 409, code: "session-busy".into(), message: "a turn of session s-new is already running; wait for it to end or stop it".into() });
    assert!(reduce(&mut s, Msg::SessionReopened("s-new".into(), busy)).is_empty(), "a refusal changes nothing but the notice");
    assert!(s.notice.as_ref().is_some_and(|n| n.text.contains("already running")), "{:?}", s.notice);
    assert_eq!(s.chat_open.get("p").map(String::as_str), Some("s-new"), "and the session that was open stays open");
}

#[test]
fn a_reopen_from_a_session_s_row_whose_chat_is_not_open_still_opens_the_successor_in_its_project() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    let bot: Session = serde_json::from_value(json!({"id":"s-bot","project":"p","role":"bot","title":"nightwatch (p)","kind":"bot","bot_name":"nightwatch","ended":false})).unwrap();
    reduce(&mut s, Msg::SessionsLoaded("p".into(), Ok(vec![bot])));
    assert_eq!(reduce(&mut s, Msg::ReopenSession("s-bot".into())), vec![Effect::ReopenSession("s-bot".into())]);
    let successor: Session = serde_json::from_value(json!({"id":"s-new","project":"p","role":"bot","title":"nightwatch (p)","kind":"bot","bot_name":"nightwatch","ended":false})).unwrap();
    let fx = reduce(&mut s, Msg::SessionReopened("s-bot".into(), Ok(successor)));
    assert_eq!(fx, vec![Effect::LoadSession("s-new".into()), Effect::LoadSessions("p".into()), Effect::LoadBots("p".into()), Effect::LoadSubscriptions("s-new".into())]);
    assert_eq!(s.chat_open.get("p").map(String::as_str), Some("s-new"));
    assert_eq!(s.sessions["p"].iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), vec!["s-new", "s-bot"], "the successor is listed first; the closed one stays until the list is read again");
}
