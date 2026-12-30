const EIGHTY: &str = "Bring gateway's rows into the task page: a token names its bot, a round says why";

fn started_ago(secs: i64) -> String {
    (chrono::Utc::now() - chrono::Duration::seconds(secs)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn ledger_row(id: i64, kind: &str, round: i64, status: Option<&str>, elapsed_s: Option<f64>, started_at: &str) -> serde_json::Value {
    json!({"id": id, "task_id": "t", "kind": kind, "round": round, "started_at": started_at, "status": status, "elapsed_s": elapsed_s, "attempt": 1})
}

fn state_words(texts: &[String]) -> usize {
    texts.iter().filter(|t| ["running", "done", "stopped", "skipped"].contains(&t.as_str()) || t.starts_with("running since ")).count()
}

fn copies_whole_title(h: &mut Harness, title: &str, where_: &str) {
    let box_title = h.bounds("task-title");
    h.drag(point(box_title.left() + px(1.), box_title.top() + px(2.)), point(box_title.right() - px(1.), box_title.bottom() - px(2.)));
    h.keys("cmd-c");
    assert_eq!(h.clipboard_text().as_deref(), Some(title), "{where_}: every word of the title is on its lines, and a drag over them takes them all: {box_title:?}");
}

#[gpui::test]
fn a_title_is_shown_whole_wrapped_on_its_own_line_at_every_window_width(cx: &mut TestAppContext) {
    assert_eq!(EIGHTY.chars().count(), 80, "the premise: a title of 80 characters");
    let mut h = Harness::open(cx, "task-title-whole", W, H);
    let id = "261214-GADg";
    let mut row = task_row(id, EIGHTY, "running", Some("Cod"));
    row["resuming"] = json!({"attempt": 3, "limit": 3});
    row["approval"] = json!({"required": true, "waiting": false, "changes": [], "verifications": [{"id": "control-tests", "repo": "sandbar", "status": "red", "round": 1}]});
    push_task(&mut h, row);
    open_task_tab(&mut h, id);

    for (width, wraps) in [(1440., true), (2788., false)] {
        h.resize(width, H);
        h.tick();
        let band = h.bounds("task-verdict");
        let box_title = h.bounds("task-title");
        let box_id = h.bounds("task-id");
        let owner = h.bounds("task-owner");
        let whole = h.text_width(EIGHTY, f32::from(sandbar_ui::ui::kit::TYPE_BODY));
        let needs = if wraps { "needs" } else { "does not need" };
        assert_eq!(whole > box_title.size.width, wraps, "at {width} px the title {needs} a second line: {whole:?} line {box_title:?}");
        let lines = (box_title.size.height / sandbar_ui::ui::kit::LINE_BODY) as u32;
        assert_eq!(lines, if wraps { 2 } else { 1 }, "at {width} px the title takes the lines it needs, whole and never cut: {box_title:?}");
        copies_whole_title(&mut h, EIGHTY, &format!("at {width} px"));
        assert!(box_id.top() >= box_title.bottom() - px(1.) && owner.top() >= box_title.bottom() - px(1.), "the id and the owner are beneath the title's last line: title {box_title:?} id {box_id:?} owner {owner:?}");
        assert!((box_id.left() - box_title.left()).abs() <= px(1.) && owner.left() > box_id.right(), "the id starts where the title starts and the owner follows it: title {box_title:?} id {box_id:?} owner {owner:?}");
        assert!(box_title.right() <= band.right() + px(1.) && box_id.right() <= band.right() + px(1.) && owner.bottom() <= band.bottom() + px(1.), "nothing leaves the band: band {band:?}");
        let tabbar = h.bounds("task-tabbar");
        assert!(tabbar.top() >= band.bottom() - px(1.) && tabbar.bottom() <= px(H), "the tab bar and the pane follow the band's grown height: band {band:?} bar {tabbar:?}");
        assert!(h.bounds("task-state").top() <= box_title.top() - px(1.), "the standing line stays above the title");
    }

    let longest = "Control plane adopts the gateway's rows: a token names its bot, a round's record says which source ran it, totals come from the rows and a disagreement with the agent's usage is recorded";
    h.fake.update_task(id, |t| t["title"] = json!(longest));
    h.resize(1100., H);
    h.tick();
    let box_title = h.bounds("task-title");
    let band = h.bounds("task-verdict");
    assert!(box_title.size.height >= 3 * sandbar_ui::ui::kit::LINE_BODY, "the longest title at the narrowest window wraps to every line it needs: {box_title:?}");
    assert!((box_title.size.width - (band.size.width - sandbar_ui::ui::kit::BAND_TEXT_LEFT - sandbar_ui::ui::kit::SPACE_4)).abs() <= px(1.), "…on the band's whole width beside the mark, under the actions, never on a prefix's width: title {box_title:?} band {band:?}");
    copies_whole_title(&mut h, longest, "at 1100 px with the longest title");
    let box_id = h.bounds("task-id");
    assert!(box_id.top() >= box_title.bottom() - px(1.), "the id is still beneath the title's last line: title {box_title:?} id {box_id:?}");
}

#[gpui::test]
fn a_step_is_its_latest_measuring_and_an_earlier_red_is_history_on_the_tab(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-latest-measuring", W, H);
    let id = "261214-rework";
    let at = "2026-12-14T13:50:00Z";
    let mut row = task_row(id, "A task whose rework turned the checks green", "awaiting_ruling", None);
    row["approval"] = json!({"required": true, "waiting": true, "waiting_for": "approval", "changes": [], "verifications": [
        {"id": "control-tests", "repo": "sandbar", "round": 1, "status": "red"}, {"id": "ui-events", "repo": "sandbar", "round": 1, "status": "green"},
        {"id": "control-tests", "repo": "sandbar", "round": 2, "status": "green"}, {"id": "ui-events", "repo": "sandbar", "round": 2, "status": "green"}
    ]});
    h.fake.push_task(row);
    h.fake.set_activities(id, json!([
        ledger_row(1, "agent", 1, Some("done"), Some(4809.4), at),
        ledger_row(2, "verify:control-tests", 1, Some("red"), Some(253.2), at),
        ledger_row(3, "verify:ui-events", 1, Some("green"), Some(85.1), at),
        ledger_row(4, "review", 1, Some("done"), Some(916.2), at),
        ledger_row(5, "agent", 2, Some("done"), Some(1500.0), at),
        ledger_row(6, "verify:control-tests", 2, Some("green"), Some(350.0), at),
        ledger_row(7, "verify:ui-events", 2, Some("green"), Some(90.0), at),
        ledger_row(8, "review", 2, Some("done"), Some(400.0), at),
        ledger_row(9, "approval", 2, None, None, at)
    ]));
    h.tick();
    open_task_tab(&mut h, id);
    h.click("task-tab-steps");

    let ok = h.read(|s| s.theme.ok);
    let bad = h.read(|s| s.theme.bad);
    let dot = h.painted_marks("timeline-dot-checks").into_iter().next().unwrap_or_else(|| panic!("the Checks node is drawn:\n{}", h.text_snapshot()));
    assert_eq!(dot.colour, Some(ok), "the latest measuring is green, so the Checks node is green whatever the first round held");
    assert_eq!(h.painted_marks("timeline-dot-worked").into_iter().next().and_then(|m| m.colour), Some(ok));
    let row = h.bounds("task-activity-verify");
    let texts = texts_in(&mut h, row);
    assert!(texts.iter().any(|t| t == "done") && !texts.iter().any(|t| t == "stopped" || t == "red"), "the checks' row says done, and nothing of the earlier red: {texts:?}");
    assert_eq!(word_in(&mut h, row, "done"), Some(ok), "in the green");
    assert!(!task_texts(&mut h).iter().any(|t| t == "red" || t.starts_with("verification control-tests: red")), "the first round's red is nowhere on the page's rows: {}", h.text_snapshot());

    assert_eq!(tab_value(&mut h, TaskPane::Checks).join(" "), "2/2 · 2 rounds", "the tab counts the latest measuring");
    assert_eq!(colour_of(&mut h, "2/2"), Some(ok));
    h.click("task-tab-checks");
    assert_only_pane(&mut h, TaskPane::Checks);
    let fold = texts_at(&mut h, "task-checks-earlier");
    assert!(fold.iter().any(|t| t == "Earlier rounds · 1"), "the earlier red is folded as history: {fold:?}");
    h.click("task-checks-earlier");
    let first = texts_at(&mut h, "task-check-round-1-control-tests");
    assert!(first.iter().any(|t| t == "control-tests") && first.iter().any(|t| t == "stopped"), "…and named with its round when the fold opens: {first:?}");
    let first_row = h.bounds("task-check-round-1-control-tests");
    assert_eq!(word_in(&mut h, first_row, "stopped"), Some(bad), "round 1's red is still red where it is history");
    assert!(h.has_text("Round 1") && h.bounds_or_none("task-check-round-2-control-tests").is_none(), "the fold names the round it holds and folds no round that is the latest:\n{}", h.text_snapshot());
}

#[gpui::test]
fn no_row_says_its_state_word_twice(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-resuming-words", W, H);
    let id = "261214-GADg";
    let at = started_ago(125);
    let since = strings::clock(&at);
    let attempt = strings::tf("task.state.resuming_attempt", &[("attempt", "3"), ("limit", "3")]);
    let mut row = task_row(id, "Control plane adopts the gateway's rows", "running", Some("nightwatch"));
    row["resuming"] = json!({"attempt": 3, "limit": 3});
    row["approval"] = json!({"required": true, "waiting": false, "changes": [], "verifications": [{"id": "control-tests", "repo": "sandbar", "status": "red", "round": 1}]});
    h.fake.push_task(row);
    h.fake.set_activities(id, json!([
        ledger_row(1, "agent", 1, Some("done"), Some(4809.4), "2026-12-14T10:00:00Z"),
        ledger_row(2, "verify:control-tests", 1, Some("red"), Some(253.2), "2026-12-14T11:30:00Z"),
        ledger_row(3, "review", 1, Some("done"), Some(916.2), "2026-12-14T11:35:00Z"),
        ledger_row(4, "agent", 2, Some("error"), Some(848.0), "2026-12-14T11:50:00Z"),
        ledger_row(5, "agent", 3, Some("error"), Some(103.0), "2026-12-14T12:10:00Z"),
        ledger_row(6, "agent", 4, None, None, at.as_str())
    ]));
    h.tick();
    open_task_tab(&mut h, id);
    h.click("task-tab-steps");

    let band = h.bounds("task-verdict");
    let state_line = h.bounds("task-state");
    let line: Vec<String> = texts_in(&mut h, state_line).into_iter().filter(|t| t != "·").collect();
    assert_eq!(line, vec!["running".to_owned(), attempt.clone(), strings::t("task.state.needed_nothing").to_owned()], "the header says running once, then the attempt, then what is needed: {line:?}");
    assert!(!texts_in(&mut h, band).iter().any(|t| t.contains("Interrupted")), "nothing beside running says interrupted: {}", h.text_snapshot());

    let pane = h.bounds("task-pane-steps");
    let worked = h.bounds("task-activity-agent");
    let texts = texts_in(&mut h, worked);
    let running_since = strings::tf("review.record.running_since", &[("time", since.as_str())]);
    assert!(texts.iter().any(|t| t == &running_since) && texts.iter().any(|t| t == &attempt), "the worked row says running since when, then the attempt: {texts:?}");
    let accent = h.read(|s| s.theme.accent);
    assert_eq!(word_in(&mut h, worked, &running_since), Some(accent), "in the running colour");
    assert_eq!(state_words(&texts), 1, "the worked row says its state once: {texts:?}");
    for step in ["verify", "review"] {
        let row = h.bounds(&format!("task-activity-{step}"));
        let texts = texts_in(&mut h, row);
        assert!(row.top() >= pane.top() - px(1.) && row.bottom() <= pane.bottom() + px(1.), "{step}'s row is in the pane: {row:?} pane {pane:?}");
        assert!(state_words(&texts) <= 1, "the {step} row says its state once: {texts:?}");
    }
}

#[gpui::test]
fn the_header_shows_the_bots_mark_for_a_bots_task(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-header-mark", W, H);
    push_task(&mut h, task_row("t-watch", "Prune the worktrees", "running", Some("nightwatch")));
    push_task(&mut h, task_row("t-host", "Prune the stashes", "running", None));
    open_task_tab(&mut h, "t-watch");

    let look = bot_look(&mut h, "nightwatch");
    let colour = h.read(|s| s.theme.bot_colour(look.colour));
    let band = h.bounds("task-verdict");
    let slot = h.bounds("task-mark");
    let title = h.bounds("task-title");
    assert!(slot.left() >= band.left() - px(1.) && slot.right() <= title.left() + px(1.) && slot.top() >= band.top() - px(1.), "the mark sits in the band, left of the title: slot {slot:?} band {band:?} title {title:?}");
    let mark = h.painted_marks(&mark_name(look)).into_iter().find(|m| inside(m.bounds, slot)).unwrap_or_else(|| panic!("the header wears nightwatch's own mark ({}) in {:?}:\n{}", look.mark.name(), slot, h.text_snapshot()));
    assert_eq!(mark.colour, Some(colour), "in the bot's own colour");
    assert!(mark.bounds.size.width >= px(12.) && mark.bounds.size.height >= px(12.), "at the glyph's size, not a list row's 8 px: {:?}", mark.bounds);
    assert!(!h.painted().iter().any(|p| inside(p.bounds, slot)), "no state glyph is drawn over a bot's mark: {}", h.text_snapshot());
    assert!(mark_name(look) != mark_name(bot_look(&mut h, "watcher")), "the premise: two bots, two marks");

    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-host".into())));
    h.pump();
    let slot = h.bounds("task-mark");
    let glyph = h.painted().into_iter().find(|p| inside(p.bounds, slot)).unwrap_or_else(|| panic!("a person's task keeps the state glyph in {:?}:\n{}", slot, h.text_snapshot()));
    assert_eq!(glyph.text.trim(), "…", "a task that runs shows the running glyph");
    assert!(h.painted_marks(&mark_name(look)).iter().all(|m| !inside(m.bounds, slot)), "no bot's mark in the glyph's slot for a task no bot holds");
}
