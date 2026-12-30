#[gpui::test]
fn the_tab_close_control_closes_that_tab_and_the_neighbour_becomes_active(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "tab-close", W, H);
    open_three_tabs(&mut h);
    let tabs = |h: &mut Harness| h.read(|s| s.state.tabs_of("harbor").iter().map(|t| t.key()).collect::<Vec<_>>());
    assert_eq!(tabs(&mut h), vec!["chat", "task:t-waiting", "task:t-running", "file:app:README.txt"]);

    h.click("ctab-task:t-running");
    assert_eq!(h.read(|s| s.state.active_of("harbor").key()), "task:t-running");

    h.click("close-task:t-running");

    assert_eq!(tabs(&mut h), vec!["chat", "task:t-waiting", "file:app:README.txt"], "the tab under the × went; no other did");
    assert_eq!(h.read(|s| s.state.active_of("harbor").key()), "file:app:README.txt", "the neighbour became active");

    h.click("close-task:t-waiting");

    assert_eq!(tabs(&mut h), vec!["chat", "file:app:README.txt"], "the tab under that × went; no other did");
    assert_eq!(h.read(|s| s.state.active_of("harbor").key()), "file:app:README.txt", "the active tab did not move");
}

fn starts_with_minutes(t: &str) -> bool {
    t.ends_with(" s") && t.contains(" m ") && t.starts_with("13 m")
}

fn assert_whole(h: &mut Harness, id: &str, text: &str) {
    let cell = h.bounds(id);
    let need = h.text_width(text, f32::from(sandbar_ui::ui::kit::TYPE_BODY));
    assert!(cell.size.width + px(1.) >= need, "{id} shows {text:?} whole: the cell is {cell:?}, the text needs {need:?}");
}

#[gpui::test]
fn a_running_task_shows_its_step_its_files_and_its_counters(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-live", W, H);
    open_running_task(&mut h);

    let band = h.bounds("task-verdict");
    assert_eq!(band.size.height, px(68.), "a working task with nothing wrong has the quiet band: {band:?}");
    let running = text_in(&mut h, band, "running").unwrap_or_else(|| panic!("the line starts with running:\n{}", h.text_snapshot()));
    let s0 = h.bounds("task-state-0");
    assert!(running.left() >= s0.left() - px(1.) && running.right() <= s0.right() + px(1.), "running is the first segment: {running:?} {s0:?}");
    assert_whole(&mut h, "task-state-2", "nothing is needed from you");
    assert!(h.bounds_or_none("task-state-3").is_none(), "the standing, what it does and what is needed: no fourth segment:\n{}", h.text_snapshot());
    let step = h.bounds("task-state-1");
    assert!(step.size.width < h.text_width("editing ui/src/ui/chat.rs", f32::from(sandbar_ui::ui::kit::TYPE_TITLE)), "between the rail and the actions the step gives way with an ellipsis, whole in the Steps pane: {step:?}");
    assert!(h.bounds_or_none("metric-time").is_none(), "the quiet band carries no figures");

    assert_only_pane(&mut h, TaskPane::Steps);
    let steps = h.bounds("task-pane-steps");
    let said = texts_in(&mut h, steps);
    assert!(said.iter().any(|t| t == "Round 1 · 13 model calls · 17 tool calls"), "the round's calls are in the Steps header: {said:?}");
    assert!(said.iter().any(|t| t.starts_with("on this step for ")), "the step's time is the only live ticker: {said:?}");
    for id in ["task-cost", "steps-metric-time", "steps-metric-model", "steps-metric-tokens", "steps-metric-rounds"] {
        assert!(h.bounds_or_none(id).is_none(), "the Steps pane does not repeat the figures in a cost block: {id}");
    }
    assert!(h.bounds_or_none("task-live-counters").is_none(), "the standalone counters line is gone");

    h.click("task-tab-changes");
    assert_only_pane(&mut h, TaskPane::Changes);
    let changes = h.bounds("task-changes");
    let head = h.texts();
    assert!(head.iter().any(|t| t == "Changes so far"), "the list is titled for what it is: {head:?}");
    assert!(head.iter().any(|t| t == "+130 −43 · 3 files"), "with the totals: {head:?}");
    assert!(!head.iter().any(|t| t == strings::t("tab.menu.repositories")), "a single repository needs no picker: {head:?}");
    for (path, letter, add, del) in [("src/rail.rs", "M", "+10", "−3"), ("src/live.rs", "A", "+120", "−0"), ("src/old.rs", "D", "+0", "−40")] {
        let row = h.bounds(&format!("diff-file-app-{path}"));
        let texts = texts_in(&mut h, row);
        assert!(texts.iter().any(|t| t == path), "{path} is listed: {texts:?}");
        assert!(texts.iter().any(|t| t == letter), "{path} shows its status {letter}: {texts:?}");
        assert!(texts.iter().any(|t| t == add) && texts.iter().any(|t| t == del), "{path} shows its counts {add} {del}: {texts:?}");
        assert!(row.top() >= changes.top() - px(1.) && row.bottom() <= changes.bottom() + px(1.), "{path}'s row is in the changes: {row:?} {changes:?}");
    }
    let list_edge = h.bounds("diff-file-app-src/rail.rs").right();
    let added = h.text_bounds("use crate::live;").unwrap_or_else(|| panic!("the first file's added line is on the right:\n{}", h.text_snapshot()));
    assert!(added.left() >= list_edge, "the diff is to the right of the list: {added:?} list edge {list_edge:?}");
    h.click("diff-file-app-src/live.rs");
    let new_line = h.text_bounds("The step in words.").unwrap_or_else(|| panic!("a click shows the new file's change:\n{}", h.text_snapshot()));
    assert!(new_line.left() >= list_edge, "…on the right too: {new_line:?}");
    assert!(!h.has_text("use crate::live;"), "…and only that one:\n{}", h.text_snapshot());
    assert!(tab_value(&mut h, TaskPane::Changes).is_empty(), "a round's work is not in approval.changes: no tab value, not a zero");

    assert!(h.has_text(strings::t("task.cancel")) && !h.has_text(strings::t("task.approve")), "a running task can only be canceled: {}", h.text_snapshot());
}

#[gpui::test]
fn a_worktree_the_round_has_not_written_to_is_not_an_empty_list_to_pick(cx: &mut TestAppContext) {
    fn two_repos(from: serde_json::Value, lib_files: serde_json::Value) -> serde_json::Value {
        let mut l = from;
        l["elapsed_s"] = serde_json::json!(60.0);
        l["files"] = serde_json::json!([
            {"repo": "app", "additions": 4, "deletions": 1, "files": [{"path": "src/one.rs", "status": "modified", "additions": 4, "deletions": 1}]},
            {"repo": "lib", "additions": 0, "deletions": 0, "files": lib_files}
        ]);
        l
    }
    fn two_repo_task(live: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "id": "t-two", "project": "harbor", "title": "Two repositories", "desc": "One round, two worktrees.",
            "state": "running", "workflow": "quickdev", "created_by": "host",
            "created_at": "2026-01-02T10:00:00Z", "modified_at": "2026-01-02T10:00:00Z",
            "worktrees": [{"repo": "app", "branch": "task/t-two", "base_commit": "b0", "commit": null}, {"repo": "lib", "branch": "task/t-two", "base_commit": "b0", "commit": null}],
            "live": live
        })
    }
    let mut h = Harness::open(cx, "task-live-two-repos", W, H);
    let first = two_repos(h.fake.running_live(60.0, &[]), serde_json::json!([]));
    h.fake.push_task(two_repo_task(first));
    h.tick();
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-two".into())));
    h.pump();
    h.click("task-tab-changes");
    assert_only_pane(&mut h, TaskPane::Changes);

    let texts = h.texts();
    assert!(texts.iter().any(|t| t == "src/one.rs"), "the touched file is listed: {texts:?}");
    assert!(!texts.iter().any(|t| t == strings::t("tab.menu.repositories")), "no picker for a repository with nothing in it: {texts:?}");
    assert!(!texts.iter().any(|t| t == "lib"), "and not its name: {texts:?}");

    let second = two_repos(h.fake.running_live(60.0, &[]), serde_json::json!([{"path": "src/two.rs", "status": "added", "additions": 12, "deletions": 0}]));
    h.fake.update_task("t-two", move |t| t["live"] = second.clone());
    h.tick();
    let texts = h.texts();
    assert!(texts.iter().any(|t| t == strings::t("tab.menu.repositories")), "the picker is above the list: {texts:?}");
    assert!(texts.iter().any(|t| t == "app") && texts.iter().any(|t| t == "lib"), "both repositories are named: {texts:?}");
    let app = h.bounds("diff-repo-app");
    let lib = h.bounds("diff-repo-lib");
    assert!(app.top() <= lib.bottom() && lib.left() >= app.right(), "side by side above the list: {app:?} {lib:?}");
    assert!(texts.iter().any(|t| t == "src/one.rs") && !texts.iter().any(|t| t == "src/two.rs"), "the first one is shown: {texts:?}");
    h.click("diff-repo-lib");
    let texts = h.texts();
    assert!(texts.iter().any(|t| t == "src/two.rs") && texts.iter().any(|t| t == "A"), "a click shows the other worktree's files: {texts:?}");
    assert!(!texts.iter().any(|t| t == "src/one.rs"), "…and only those: {texts:?}");
}

#[gpui::test]
fn the_bands_sentence_keeps_its_words_whole_and_its_figures_where_they_fit(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-live-yield", W, H);
    open_running_task(&mut h);

    assert_whole(&mut h, "task-state-2", "nothing is needed from you");
    assert!(h.bounds_or_none("task-state-3").is_none(), "the sentence keeps what it does and what is needed, not a figure list");
    let band = h.bounds("task-verdict");
    let band_texts = texts_in(&mut h, band);
    assert!(!band_texts.iter().any(|t| starts_with_minutes(t)), "no time in the band: {band_texts:?}");
    assert!(!band_texts.iter().any(|t| t.contains("tokens")), "no tokens in the band: {band_texts:?}");
    let words = h.bounds("task-state-2");
    let cancel = h.bounds("task-cancel");
    assert!(words.right() <= cancel.left() - px(7.), "the sentence stops before the actions: {words:?} {cancel:?}");

    h.resize(1900., 1000.);
    assert_whole(&mut h, "task-state-1", "editing ui/src/ui/chat.rs");
    assert_whole(&mut h, "task-state-2", "nothing is needed from you");
    assert!(h.bounds_or_none("task-state-3").is_none(), "a wide band draws no more segments");

    let mut long = h.fake.running_live(760.0, &[]);
    long["step"] = json!({"number": 15, "phase": "tool", "for_s": 3.0, "tool": {"name": "bash", "command": "cargo test --workspace --locked --features ui-tests 2>&1 | tail -30", "description": "Run the gate"}});
    let said = sandbar_ui::live::step_words(&serde_json::from_value(long["step"].clone()).unwrap());
    assert!(said.starts_with("running cargo test --workspace --locked"), "{said}");
    h.fake.update_task("t-running", move |t| t["live"] = long.clone());
    h.resize(W, H);
    h.tick();
    let words = h.bounds("task-state-1");
    assert!(words.size.width < h.text_width(&said, f32::from(sandbar_ui::ui::kit::TYPE_TITLE)), "a long step is cut: {words:?} for {said:?}");
    assert!(words.right() <= h.bounds("task-cancel").left() - px(7.), "…inside the band: {words:?}");
    assert_whole(&mut h, "task-state-2", "nothing is needed from you");

    assert_only_pane(&mut h, TaskPane::Steps);
    let steps = h.bounds("task-pane-steps");
    let said = texts_in(&mut h, steps);
    assert!(said.iter().any(|t| t == "Round 1 · 13 model calls · 17 tool calls"), "the round's calls are in the Steps header: {said:?}");
    let tokens = h.painted().into_iter().filter(|p| p.bounds.top() >= steps.top() - px(1.) && p.bounds.bottom() <= steps.bottom() + px(1.) && p.text.contains(" in · ")).count();
    assert_eq!(tokens, 1, "the agent's row keeps its tokens, and no cost block repeats them: {said:?}");
}

#[gpui::test]
fn the_tab_values_count_the_work_in_each_pane(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-tab-values", W, H);
    let (ok, bad, warn, muted) = h.read(|s| (s.theme.ok, s.theme.bad, s.theme.warn, s.theme.muted));
    h.fake.push_tabs_task("t-four", "harbor");
    h.fake.push_continued_task("t-continued", "harbor");
    h.fake.push_landed_task("t-landed", "harbor");
    h.tick();

    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-four".into())));
    h.pump();
    assert_eq!(tab_value(&mut h, TaskPane::Changes).join(" "), "6 files · +128 −41", "the changes are summed over every repository");
    assert_eq!(colour_of(&mut h, "6 files"), Some(muted), "the words are muted");
    assert_eq!(colour_of(&mut h, "+128"), Some(ok), "the additions are green");
    assert_eq!(colour_of(&mut h, "−41"), Some(bad), "the removals are red");
    assert_eq!(tab_value(&mut h, TaskPane::Checks).join(" "), "2/3");
    assert_eq!(colour_of(&mut h, "2/3"), Some(bad), "one check failed: the value is red");
    let steps = tab_value(&mut h, TaskPane::Steps).join(" ");
    assert!(steps.starts_with("Checks stopped: "), "a red check is the step that stopped, and the tab names the check: {steps:?}");
    assert_eq!(colour_of(&mut h, &steps), Some(bad), "a stop is red: {steps:?}");
    assert!(tab_value(&mut h, TaskPane::Spec).is_empty(), "no questions is no spec value");

    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-continued".into())));
    h.pump();
    let steps = tab_value(&mut h, TaskPane::Steps).join(" ");
    assert!(steps.starts_with("Worked running"), "the running round's value names the step that runs, in the page's word: {steps:?}");
    assert_eq!(colour_of(&mut h, &steps), Some(warn), "a running step is amber: {steps:?}");

    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-landed".into())));
    h.pump();
    assert_eq!(tab_value(&mut h, TaskPane::Steps).join(" "), "done");
    assert_eq!(colour_of(&mut h, "done"), Some(ok), "a landed task's track is green");

    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-done".into())));
    h.pump();
    assert!(tab_value(&mut h, TaskPane::Changes).is_empty(), "no files is no value");
    assert!(!h.has_text("0 files"), "a zero is never drawn:\n{}", h.text_snapshot());
}

#[gpui::test]
fn clicking_each_tab_draws_its_pane_and_hides_the_other_three(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-tabs-click", W, H);
    h.fake.push_tabs_task("t-four", "harbor");
    h.tick();
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-four".into())));
    h.pump();
    assert_only_pane(&mut h, TaskPane::Changes);

    for pane in TaskPane::ALL {
        h.click(pane.tab_id());
        assert_only_pane(&mut h, pane);
    }
}

#[gpui::test]
fn cmd_1_to_4_switch_the_tab_and_the_choice_survives_a_tick(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-tabs-keys", W, H);
    h.fake.push_tabs_task("t-four", "harbor");
    h.tick();
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-four".into())));
    h.pump();
    assert_only_pane(&mut h, TaskPane::Changes);
    h.click("task-pane-changes");

    h.keys("cmd-1");
    assert_eq!(h.read(|s| s.state.task_tabs["t-four"].pane), Some(TaskPane::Spec), "⌘1 chose the spec pane");
    assert_only_pane(&mut h, TaskPane::Spec);
    h.tick();
    assert_only_pane(&mut h, TaskPane::Spec);

    h.keys("cmd-4");
    assert_only_pane(&mut h, TaskPane::Steps);
    h.tick();
    assert_only_pane(&mut h, TaskPane::Steps);

    h.keys("cmd-2");
    assert_only_pane(&mut h, TaskPane::Changes);
    h.keys("cmd-3");
    assert_only_pane(&mut h, TaskPane::Checks);
}

#[gpui::test]
fn a_working_task_opens_on_its_steps(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-default-working", W, H);
    open_running_task(&mut h);
    assert_only_pane(&mut h, TaskPane::Steps);
}

#[gpui::test]
fn a_waiting_task_with_a_clean_review_opens_on_its_changes(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-default-clean", W, H);
    h.fake.push_clean_task("t-clean", "harbor");
    h.tick();
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-clean".into())));
    h.pump();
    assert_only_pane(&mut h, TaskPane::Changes);
}

#[gpui::test]
fn a_waiting_task_whose_agent_stopped_with_questions_opens_on_its_spec(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-default-questions", W, H);
    h.fake.push_blocked_task("t-blocked", "harbor", "Could not reach the knowledge repository.", &["Which way?"]);
    h.tick();
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-blocked".into())));
    h.pump();
    assert_only_pane(&mut h, TaskPane::Spec);
}

#[gpui::test]
fn a_stop_on_a_red_check_opens_on_its_checks(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-default-red", W, H);
    h.fake.push_red_check_task("t-red", "harbor", "a red check: no-secrets failed");
    h.tick();
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-red".into())));
    h.pump();
    assert_only_pane(&mut h, TaskPane::Checks);
}

#[gpui::test]
fn a_closed_task_that_finished_opens_on_its_changes(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-default-done", W, H);
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-done".into())));
    h.pump();
    assert_only_pane(&mut h, TaskPane::Changes);
}

#[gpui::test]
fn a_closed_task_that_was_canceled_opens_on_its_spec(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-default-closed", W, H);
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-old".into())));
    h.pump();
    assert_only_pane(&mut h, TaskPane::Spec);
}

#[gpui::test]
fn the_tab_bar_does_not_move_when_the_pane_is_scrolled_to_its_end(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-tabs-sticky", W, H);
    open_waiting_task(&mut h);
    h.click("task-tab-spec");
    assert_only_pane(&mut h, TaskPane::Spec);

    let before = h.bounds("task-tabbar");
    let body = h.bounds("task-body");
    h.wheel(body.center(), 40, 10.0);
    let after = h.bounds("task-tabbar");
    assert_eq!(before, after, "the bar stays where it was: before {before:?} after {after:?}");
    assert_eq!(body, h.bounds("task-body"), "the pane itself does not move either");
}

#[gpui::test]
fn the_needs_you_card_is_drawn_above_the_tab_bar_while_the_checks_tab_is_open(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-needs-above-tabs", W, H);
    h.fake.push_red_check_task("t-red", "harbor", "a red check: no-secrets failed");
    h.tick();
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-red".into())));
    h.pump();
    assert_only_pane(&mut h, TaskPane::Checks);
    let band = h.bounds("task-verdict");
    let card = h.bounds("task-needs-checks");
    let tabbar = h.bounds("task-tabbar");
    let pane = h.bounds("task-pane-checks");
    assert!(band.bottom() <= card.top() + px(1.), "the card is under the band: band {band:?} card {card:?}");
    assert!(card.bottom() <= tabbar.top() + px(1.), "the card is above the tab bar: card {card:?} bar {tabbar:?}");
    assert!(tabbar.bottom() <= pane.top() + px(1.), "the Checks pane is under the bar: bar {tabbar:?} pane {pane:?}");
}

#[gpui::test]
fn no_standalone_counters_line_remains(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-no-counters", W, H);
    open_running_task(&mut h);
    assert!(h.bounds_or_none("task-live-counters").is_none(), "the standalone counters row is gone");

    let tabbar = h.bounds("task-tabbar");
    let calls = h.text_bounds("model calls").unwrap_or_else(|| panic!("the Steps pane names the round's calls:\n{}", h.text_snapshot()));
    assert!(calls.top() >= tabbar.bottom() - px(1.), "the words are in the Steps pane, below the tab bar: calls {calls:?} bar {tabbar:?}");

    h.click("task-tab-spec");
    assert!(!h.has_text("model calls"), "with the Steps tab closed the words are not drawn at all:\n{}", h.text_snapshot());
}
