fn local_clock(hours: i64, hour: u32, minute: u32) -> chrono::DateTime<chrono::Local> {
    let day = (chrono::Local::now() + chrono::TimeDelta::hours(hours)).date_naive();
    let at = day.and_hms_opt(hour, minute, 0).expect("a clock time");
    chrono::Local.from_local_datetime(&at).single().expect("a local time")
}

fn open_bot_block(h: &mut Harness) {
    if h.bounds_or_none("bot-block").is_none() {
        h.click("bot-block-row");
    }
}

#[gpui::test]
fn a_bots_header_says_what_wakes_it_and_a_deleted_wake_leaves_without_a_reload(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-wakes", W, H);
    let fired = local_clock(-24, 19, 40);
    let next = local_clock(48, 3, 0);
    let rows = vec![
        json!({"id": "sub-waiting", "session": "s-nightwatch", "source": {"kind": "task"}, "condition": {"event": "waiting", "owned_only": true}, "condition_summary": "a task stops and waits (my tasks)", "prompt": "answer it", "active": true, "last_fired_at": fired.to_rfc3339()}),
        json!({"id": "sub-red", "session": "s-nightwatch", "source": {"kind": "task"}, "condition": {"event": "verification_red", "owned_only": true}, "condition_summary": "a verification goes red (my tasks)", "prompt": "read the receipt", "active": true}),
        json!({"id": "sub-landed", "session": "s-nightwatch", "source": {"kind": "task"}, "condition": {"event": "landed", "owned_only": true}, "condition_summary": "a landing completes (my tasks)", "prompt": "check the branch", "active": true}),
        json!({"id": "sub-tick", "session": "s-nightwatch", "source": {"kind": "time", "name": "fault suite"}, "condition": {"mode": "interval", "seconds": 600}, "condition_summary": "every 600 s", "prompt": "run the suite", "active": true, "next_due_at": next.to_rfc3339()}),
    ];
    h.fake.set_subscriptions("s-nightwatch", rows.clone());
    open_session(&mut h, "s-nightwatch");
    open_bot_block(&mut h);

    let waiting = format!("last {} 19:40", fired.format("%-d %b"));
    let tick = format!("next {} 03:00", next.format("%-d %b"));
    let wakes = h.bounds("bot-wakes");
    let texts = texts_in(&mut h, wakes);
    assert!(texts.iter().any(|t| t == "a task stops and waits (my tasks)") && texts.iter().any(|t| t == &waiting), "the fired wake, and when it last fired as its row's second part: {texts:?}");
    assert!(texts.iter().any(|t| t == "a verification goes red (my tasks)") && texts.iter().any(|t| t == "not fired yet"), "a wake that has not fired says so: {texts:?}");
    assert!(texts.iter().any(|t| t == &tick), "the interval says when it next fires, in the reader's clock: {texts:?}");
    assert!(texts.iter().any(|t| t == strings::t("bot.wake.group.time")) && texts.iter().any(|t| t == strings::t("bot.wake.group.task")), "one heading per kind: {texts:?}");
    assert!(texts.iter().any(|t| t == "1") && texts.iter().any(|t| t == "3"), "each group carries its count: {texts:?}");
    let goal = h.bounds("bot-goal");
    assert!(goal.bottom() <= wakes.top() + px(1.), "the wakes sit under the goal, never over it: goal {goal:?} wakes {wakes:?}");
    let composer = h.bounds("chat-box");
    assert!(wakes.bottom() < composer.top(), "the wakes are in the header, never in the composer: wakes {wakes:?} composer {composer:?}");
    assert_columns_line_up(&mut h);

    h.fake.set_subscriptions("s-nightwatch", vec![rows[3].clone()]);
    h.tick();
    assert!(!h.has_text("a task stops and waits"), "a deleted subscription leaves the header without a reload:\n{}", h.text_snapshot());
    assert!(h.has_text(&tick), "the deletions leave the rest alone:\n{}", h.text_snapshot());

    h.fake.set_subscriptions("s-nightwatch", Vec::new());
    h.tick();
    assert!(h.has_text("this bot only runs when a person talks to it"), "a bot with no wake says why it is quiet:\n{}", h.text_snapshot());
    assert!(!h.has_text("every 10 minutes"), "…and nothing else:\n{}", h.text_snapshot());

    h.fake.set_messages(
        "s-nightwatch",
        vec![
            json!({"id": 1, "at": "2026-12-09T03:00:00Z", "role": "user", "text": "⏰ fault suite", "source": {"kind": "time", "subscription": "261208-sub1", "condition": "interval", "coalesced": 3}}),
            json!({"id": 2, "at": "2026-12-09T03:01:00Z", "role": "assistant", "text": "the suite is green", "status": "done"}),
        ],
    );
    open_session(&mut h, "s-nightwatch");
    open_bot_block(&mut h);
    let block = h.bounds("bot-block");
    let wakes = h.bounds("bot-wakes");
    let texts = texts_in(&mut h, wakes);
    assert!(texts.iter().any(|t| t == "woken by time · interval · 3 fires"), "the header names the wake that started the round, without its id: {texts:?}");
    let round = h.text_bounds("woken by time · interval · 3 fires").unwrap();
    assert!(round.right() <= block.right() + px(0.5) && round.size.width <= sandbar_ui::ui::markdown::PROSE_MEASURE + px(0.5), "the round-wake line keeps the measure, like every other row of the block: {round:?} block {block:?}");
    assert!(!texts.iter().any(|t| t.contains("261208-sub1")), "the raw subscription id stays out of the panel: {texts:?}");

    h.fake.set_subscriptions("s-kelp", rows.clone());
    open_session(&mut h, "s-kelp");
    assert!(h.has_text("Kelp"), "a person's session is on screen:\n{}", h.text_snapshot());
    let texts = h.texts();
    assert!(!texts.iter().any(|t| t.contains("only runs") || t.contains("woken by") || t.contains("every 10 minutes")), "a person's session shows none of it: {texts:?}");
    assert!(!texts.iter().any(|t| t.contains("a task stops and waits")), "…not one of the server's rows either: {texts:?}");
}

fn assert_columns_line_up(h: &mut Harness) {
    let painted = h.painted();
    let x_of = |needle: &str| painted.iter().find(|p| p.text.trim() == needle).map(|p| p.bounds.left()).unwrap_or_else(|| panic!("the row is drawn: {needle:?}\n{}", painted.iter().map(|p| format!("{:?} {:?}", p.bounds, p.text)).collect::<Vec<_>>().join("\n")));
    let conditions = ["a task stops and waits (my tasks)", "a verification goes red (my tasks)", "a landing completes (my tasks)"];
    let whens = [format!("last {} 19:40", local_clock(-24, 19, 40).format("%-d %b")), "not fired yet".to_owned(), format!("next {} 03:00", local_clock(48, 3, 0).format("%-d %b"))];
    let left = x_of(conditions[0]);
    for c in &conditions[1..] {
        assert!((x_of(c) - left).abs() <= px(0.5), "every condition starts at the column's left edge: {c:?} starts at {:?}, the first at {left:?}", x_of(c));
    }
    let when = x_of(&whens[0]);
    for w in &whens[1..] {
        assert!((x_of(w) - when).abs() <= px(0.5), "every when starts at the same x, whatever its words: {w:?} starts at {:?}, the first at {when:?}", x_of(w));
    }
    assert!(when > left + px(100.), "the when column stands apart from the conditions: conditions at {left:?}, when at {when:?}");
}

#[gpui::test]
fn the_goal_and_the_wakes_wrap_in_the_readable_column_and_the_pane_never_overflows_at_either_window_width(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-measure-1440", W, H);
    let long_goal = "Make the quickdev workflow run the order its spec now states (knowledge/internal/spec/quickdev.md, probes/notes/build-record/2026-12/quickdev-order.md) and keep the whole fault suite green while the three other tasks run beside it";
    h.fake.set_bot_goal("s-nightwatch", long_goal);
    let long_wake = "a landing completes on a branch whose worktree still carries uncommitted changes and whose base commit is older than the last release (my tasks)";
    h.fake.set_subscriptions("s-nightwatch", vec![
        json!({"id": "sub-long", "session": "s-nightwatch", "source": {"kind": "task"}, "condition_summary": long_wake, "prompt": "p", "active": true}),
        json!({"id": "sub-tick", "session": "s-nightwatch", "source": {"kind": "time"}, "condition": {"mode": "interval", "seconds": 600}, "condition_summary": "every 600 s", "prompt": "p", "active": true}),
    ]);
    open_session(&mut h, "s-nightwatch");
    open_bot_block(&mut h);
    let assert_measure = |h: &mut Harness, where_: &str| {
        h.painted();
        let pane = h.bounds("chat-pane");
        let column = h.bounds("chat-column");
        let block = h.bounds("bot-block");
        let goal = h.bounds("bot-goal");
        assert!(goal.size.width <= sandbar_ui::ui::markdown::PROSE_MEASURE + px(0.5), "{where_}: the goal wraps at the chat column's measure: {:?}", goal.size);
        assert!((goal.left() - column.left()).abs() <= px(0.5), "{where_}: …left-aligned at the column's left edge: goal {goal:?} column {column:?}", );
        assert!(goal.size.height > px(18.), "{where_}: a long goal wraps to several lines: {:?}", goal.size);
        assert!(goal.right() <= block.right() + px(0.5) && block.right() <= pane.right() + px(0.5), "{where_}: nothing reaches past the pane: goal {goal:?} block {block:?} pane {pane:?}", );
        let wake = h.text_bounds(long_wake).unwrap_or_else(|| panic!("{where_}: the long wake is drawn:\n{}", h.text_snapshot()));
        assert!(wake.right() <= block.right() + px(0.5), "{where_}: the wake wraps inside the column: {wake:?} block {block:?}", );
        assert!(wake.size.width <= sandbar_ui::ui::markdown::PROSE_MEASURE + px(0.5), "{where_}: the wake keeps the prose measure: {:?}", wake.size);
        let texts = h.painted();
        let past = texts.iter().filter(|p| p.bounds.left() >= pane.left() && p.bounds.left() < pane.right() && p.bounds.right() > pane.right() + px(0.5) && p.bounds.top() >= block.top() - px(1.) && p.bounds.bottom() <= block.bottom() + px(1.)).map(|p| format!("{:?} {:?}", p.text, p.bounds)).collect::<Vec<_>>();
        assert!(past.is_empty(), "{where_}: no text of the block is painted past the pane's right edge: {past:?} (pane {pane:?}, block {block:?}, column {column:?})");
        let wakes_box = h.bounds("bot-wakes");
        assert!(wakes_box.right() <= pane.right() + px(0.5), "{where_}: the wake list ends inside the pane: {wakes_box:?} pane {pane:?}");
        use sandbar_ui::ui::chat::{COLUMN_MAX, GUTTER_LEFT, GUTTER_RIGHT};
        let room = f32::from(pane.size.width) - GUTTER_LEFT - GUTTER_RIGHT;
        assert!((f32::from(column.size.width) - room.min(COLUMN_MAX)).abs() <= 0.5, "{where_}: the column is the transcript's own: {column:?} pane {pane:?}");
        assert!(goal.size.width <= column.size.width + px(0.5), "{where_}: the goal wraps at the column when the column is narrower than the measure: {:?} {:?}", goal.size, column.size);
    };
    assert_measure(&mut h, "at 1440 × 900");
    let narrow_goal = h.bounds("bot-goal").size.height;

    h.resize(2800., 1600.);
    assert_measure(&mut h, "at 2800 wide");
    let wide_goal = h.bounds("bot-goal").size.height;
    assert!((wide_goal - narrow_goal).abs() <= px(0.5), "the goal wraps the same way however wide the window is: {narrow_goal:?} -> {wide_goal:?}");
    let wide_wake = h.text_bounds(long_wake).unwrap();
    assert!(wide_wake.size.width <= sandbar_ui::ui::markdown::PROSE_MEASURE + px(0.5), "the wake keeps the measure on the wide window: {:?}", wide_wake.size);
}

#[gpui::test]
fn a_task_a_bot_owns_carries_its_mark_in_the_header_and_the_prefix_in_the_rail(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-owner", W, H);
    push_task(&mut h, task_row("t-bot-own", "Prune the worktree output", "running", Some("nightwatch")));

    let row = h.bounds("task-t-bot-own");
    let texts = texts_in(&mut h, row);
    assert!(texts.iter().any(|t| t == "nightwatch ·"), "the rail's row leads with the owner: {texts:?}");
    assert!(texts.iter().any(|t| t == "Prune the worktree output"), "…then the title: {texts:?}");

    open_task_tab(&mut h, "t-bot-own");
    let owner = h.bounds("task-owner");
    assert_wears(&mut h, owner, "nightwatch", "the header");
    let band = h.bounds("task-verdict");
    assert!(inside(owner, band), "the owner's mark and name sit in the band: {owner:?} in {band:?}");

    open_task_tab(&mut h, "t-running");
    let band = h.bounds("task-verdict");
    assert!(!texts_in(&mut h, band).iter().any(|t| t == "nightwatch"), "a person's task says nobody owns it:\n{}", h.text_snapshot());
    wears_no_look(&mut h, band, "a person's task page");
    let row = h.bounds("task-t-running");
    let texts = texts_in(&mut h, row);
    assert!(!texts.iter().any(|t| t.contains("nightwatch")), "…and its rail row has no prefix: {texts:?}");
}

#[gpui::test]
fn a_merge_ticket_says_whose_branch_it_is_and_how_much_it_brings(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-merge", W, H);
    for n in 1..=25 {
        h.fake.push_task(landed_row(&format!("t-landed-{n}"), "nightwatch"));
    }
    let mut merge = task_row("t-merge", "bot/nightwatch", "awaiting_ruling", Some("nightwatch"));
    merge["workflow"] = json!("merge");
    merge["worktrees"] = json!([{"repo": "app", "branch": "main", "merge_source": "bot/nightwatch", "commit": null}]);
    merge["approval"] = json!({
        "required": true, "waiting": true,
        "verifications": [{"id": "fault", "status": "green"}, {"id": "tests", "status": "green"}]
    });
    merge["merge"] = json!({
        "source": "bot/nightwatch", "target": "main", "level": false, "ready": true,
        "commits": 18, "files": 48,
        "repos": [
            {"repo": "app", "ahead": 16, "behind": 0, "level": false},
            {"repo": "logic", "ahead": 2, "behind": 0, "level": false},
            {"repo": "knowledge", "ahead": 0, "behind": 0, "level": true}
        ]
    });
    merge["distance"] = json!([{"repo": "app", "target": "main", "source": "bot/nightwatch", "ahead": 2, "behind": 0}]);
    merge["commits"] = json!(["70c321b ticket 261213-Owq2: one", "15f7405 ticket 261213-ti3X: two"]);
    push_task(&mut h, merge);

    let row = h.bounds("task-t-merge");
    let texts = texts_in(&mut h, row);
    assert!(texts.iter().any(|t| t == "nightwatch ·"), "the row leads with the bot: {texts:?}");
    assert!(texts.iter().any(|t| t == "2 commits into main"), "…and says what this merge brings and where, never the bot's twenty-five landings: {texts:?}");
    assert!(!texts.iter().any(|t| t.contains("25 tasks") || t.contains("tasks into")), "no lifetime count survives on the row: {texts:?}");

    open_task_tab(&mut h, "t-merge");
    let band = h.bounds("task-verdict");
    let painted = texts_in(&mut h, band);
    assert!(painted.iter().any(|t| t == "nightwatch"), "the ticket's page says whose it is:\n{}", h.text_snapshot());
    assert!(painted.iter().any(|t| t == "18") && painted.iter().any(|t| t == "3") && painted.iter().any(|t| t == "48"), "the header counts the commits it brings, its files and its repositories: {painted:?}");
    assert!(!painted.iter().any(|t| t == "—"), "a merge ticket's figures are counts, never a dash: {painted:?}");
    assert!(h.bounds_or_none("metric-commits").is_some() && h.bounds_or_none("metric-files").is_some() && h.bounds_or_none("metric-repositories").is_some(), "the band draws the commits, the files and the repositories:\n{}", h.text_snapshot());
    for absent in ["metric-model", "metric-tokens", "metric-rounds"] {
        assert!(h.bounds_or_none(absent).is_none(), "a merge ticket has no {absent} of its own:\n{}", h.text_snapshot());
    }
    h.click("task-tab-steps");
    let texts = h.texts();
    assert!(h.bounds_or_none("task-cost").is_none() && h.bounds_or_none("steps-metric-time").is_none(), "the Steps pane repeats no figures: the band's counts are said once:\n{}", h.text_snapshot());
    assert_eq!(texts.iter().filter(|t| t.as_str() == "18").count(), 1, "the commit count is said once, in the band: {texts:?}");
    let checks = tab_value(&mut h, TaskPane::Checks).join(" ");
    assert!(!checks.trim().is_empty(), "…and carries its checks: {checks:?}");

    let mut level = task_row("t-level", "bot/nightwatch", "awaiting_ruling", Some("nightwatch"));
    level["workflow"] = json!("merge");
    level["worktrees"] = json!([{"repo": "app", "branch": "main", "merge_source": "bot/nightwatch", "commit": null}]);
    level["approval"] = json!({"required": true, "waiting": true, "verifications": [{"id": "tests", "status": "green"}]});
    level["merge"] = json!({
        "source": "bot/nightwatch", "target": "main", "level": true, "ready": true,
        "commits": 0, "files": 0,
        "repos": [{"repo": "app", "ahead": 0, "behind": 0, "level": true}]
    });
    push_task(&mut h, level);
    open_task_tab(&mut h, "t-level");
    assert!(h.has_text("nothing to merge: the branch is level with main"), "the Changes tab names the level branch instead of an empty list:\n{}", h.text_snapshot());

    let mut behind = task_row("t-behind", "bot/nightwatch", "awaiting_ruling", Some("nightwatch"));
    behind["workflow"] = json!("merge");
    behind["worktrees"] = json!([{"repo": "app", "branch": "main", "merge_source": "bot/nightwatch", "commit": null}]);
    behind["approval"] = json!({"required": true, "waiting": true, "verifications": [{"id": "tests", "status": "green"}]});
    behind["merge"] = json!({
        "source": "bot/nightwatch", "target": "main", "level": false, "ready": true,
        "commits": 0, "files": 0,
        "repos": [{"repo": "app", "ahead": 0, "behind": 1, "level": false}]
    });
    push_task(&mut h, behind);
    open_task_tab(&mut h, "t-behind");
    assert!(h.has_text("nothing to merge: the branch is 1 behind main"), "a branch main has moved past says it has nothing to merge without calling itself level:\n{}", h.text_snapshot());
    assert!(!h.has_text("nothing to merge: the branch is level with main"), "and does not say it is level:\n{}", h.text_snapshot());
}

#[gpui::test]
fn a_merge_ticket_that_carries_commits_in_two_repositories_states_both_in_the_rail(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-merge-repos", W, H);
    let mut merge = task_row("t-merge-repos", "bot/watcher", "awaiting_ruling", Some("watcher"));
    merge["workflow"] = json!("merge");
    merge["worktrees"] = json!([
        {"repo": "app", "branch": "main", "merge_source": "bot/watcher", "commit": null},
        {"repo": "logic", "branch": "main", "merge_source": "bot/watcher", "commit": null},
        {"repo": "knowledge", "branch": "main", "merge_source": "bot/watcher", "commit": null}
    ]);
    merge["approval"] = json!({"required": true, "waiting": true, "verifications": [{"id": "tests", "status": "green"}]});
    merge["distance"] = json!([
        {"repo": "app", "target": "main", "source": "bot/watcher", "ahead": 16, "behind": 0},
        {"repo": "logic", "target": "main", "source": "bot/watcher", "ahead": 2, "behind": 0},
        {"repo": "knowledge", "target": "main", "source": "bot/watcher", "ahead": 0, "behind": 0}
    ]);
    push_task(&mut h, merge);

    let row = h.bounds("task-t-merge-repos");
    let texts = texts_in(&mut h, row);
    assert!(texts.iter().any(|t| t == "watcher ·"), "the row leads with the bot: {texts:?}");
    assert!(texts.iter().any(|t| t == "18 commits into main (app 16, logic 2)"), "…and states what each repository carries, leaving out the level one: {texts:?}");
}

#[gpui::test]
fn a_merge_ticket_still_being_verified_says_the_diff_is_not_ready(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-merge-verifying", W, H);
    let mut merge = task_row("t-verifying", "bot/nightwatch", "awaiting_ruling", Some("nightwatch"));
    merge["workflow"] = json!("merge");
    merge["worktrees"] = json!([{"repo": "app", "branch": "main", "merge_source": "bot/nightwatch", "commit": null}]);
    merge["approval"] = json!({"required": true, "waiting": true, "verifications": [{"id": "tests", "status": ""}]});
    merge["merge"] = json!({
        "source": "bot/nightwatch", "target": "main", "level": false, "ready": false,
        "commits": 4, "files": 0,
        "repos": [{"repo": "app", "ahead": 4, "behind": 0, "level": false}]
    });
    push_task(&mut h, merge);
    open_task_tab(&mut h, "t-verifying");
    assert!(h.has_text("the diff is not ready yet"), "a candidate still being verified says why it has no files yet:\n{}", h.text_snapshot());
    assert!(h.bounds_or_none("metric-files").is_none(), "an unfinished verification has no file count to draw:\n{}", h.text_snapshot());
    let band = h.bounds("task-verdict");
    let painted = texts_in(&mut h, band);
    assert!(painted.iter().any(|t| t == "4"), "the header still counts its commits: {painted:?}");
}

#[gpui::test]
fn hand_to_bot_lists_the_projects_bots_and_the_call_carries_the_owner(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-hand", W, H);
    open_task_tab(&mut h, "t-running");

    h.click("task-more");
    let texts = h.texts();
    assert!(texts.iter().any(|t| t == "Hand to bot…"), "the menu offers the hand-over: {texts:?}");
    let area = h.bounds("task-hand-nightwatch");
    assert_wears(&mut h, area, "nightwatch", "the hand-over menu");
    let area = h.bounds("task-hand-watcher");
    assert_wears(&mut h, area, "watcher", "the hand-over menu");
    let (nightwatch, watcher) = (bot_look(&mut h, "nightwatch"), bot_look(&mut h, "watcher"));
    assert_ne!((nightwatch.colour, nightwatch.mark), (watcher.colour, watcher.mark), "the menu tells the two bots apart by look: {nightwatch:?} {watcher:?}");
    assert!(!texts.iter().any(|t| t.contains("drifter")), "…and no other project's: {texts:?}");
    assert!(!texts.iter().any(|t| t == "Take back"), "a person's task has nothing to take back: {texts:?}");

    h.click("task-hand-nightwatch");
    let patches = |h: &mut Harness| h.fake.requests().into_iter().filter(|r| r == "PATCH /v1/tasks/t-running").collect::<Vec<_>>();
    assert_eq!(patches(&mut h), vec!["PATCH /v1/tasks/t-running"], "the assign call went out once");
    let row = h.bounds("task-t-running");
    assert!(texts_in(&mut h, row).iter().any(|t| t == "nightwatch ·"), "the rail's row follows the server's answer:\n{}", h.text_snapshot());
    assert_wears(&mut h, row, "nightwatch", "the rail's row follows the hand-over");
    let area = h.bounds("task-owner");
    assert_wears(&mut h, area, "nightwatch", "…and so does the header");

    h.click("task-more");
    assert!(h.has_text("Take back"), "a bot's task can be taken back:\n{}", h.text_snapshot());
    h.click("task-take-back");
    assert_eq!(patches(&mut h).len(), 2, "the take-back went out: {:?}", h.fake.requests());
    let row = h.bounds("task-t-running");
    assert!(!texts_in(&mut h, row).iter().any(|t| t.contains("nightwatch")), "the row has its owner back to nobody:\n{}", h.text_snapshot());
}

#[gpui::test]
fn a_refused_hand_over_shows_the_reason_in_words(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-refused", W, H);
    h.fake.refuse_assign("t-running", "not-yours", "watcher already owns this task, so nightwatch cannot take it");
    open_task_tab(&mut h, "t-running");
    h.click("task-more");
    h.click("task-hand-nightwatch");

    assert!(h.has_text("watcher already owns this task, so nightwatch cannot take it"), "the refusal is shown in words:\n{}", h.text_snapshot());
    let row = h.bounds("task-t-running");
    assert!(!texts_in(&mut h, row).iter().any(|t| t.contains("nightwatch")), "the task kept the owner it had:\n{}", h.text_snapshot());
}

#[gpui::test]
fn the_steps_say_a_bot_took_the_task_and_when(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-steps", W, H);
    open_task_tab(&mut h, "t-running");
    h.click("task-more");
    h.click("task-hand-nightwatch");

    let steps = h.bounds("task-pane-steps");
    let texts = texts_in(&mut h, steps);
    assert!(texts.iter().any(|t| t.starts_with("nightwatch took this task, ")), "the Steps carry the owner change: {texts:?}");
}

#[gpui::test]
fn a_bots_signature_and_hand_back_are_named_in_the_task_view(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-bot-signed", W, H);
    h.fake.update_task("t-done", |t| {
        t["approval"] = json!({"required": true, "waiting": false, "decision": "approve", "actor": "nightwatch", "changes": [], "verifications": []});
    });
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-done".into())));
    h.pump();
    let band = h.bounds("task-verdict");
    text_in(&mut h, band, "Approved by nightwatch").unwrap_or_else(|| panic!("the band names the bot that signed:\n{}", h.text_snapshot()));
    assert!(text_in(&mut h, band, "Approved by you").is_none(), "a bot's signature is not called yours:\n{}", h.text_snapshot());
    h.fake.update_task("t-done", |t| {
        t["approval"]["actor"] = json!("host");
    });
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-done".into())));
    h.pump();
    let band = h.bounds("task-verdict");
    text_in(&mut h, band, "Approved by you").unwrap_or_else(|| panic!("a person's signature is yours:\n{}", h.text_snapshot()));

    h.fake.set_activities("t-running", json!([
        {"id": 1, "task_id": "t-running", "kind": "agent", "round": 1, "started_at": "2026-12-05T19:30:00Z", "status": "finished", "elapsed_s": 3.0, "attempt": 1},
        {"id": 2, "task_id": "t-running", "kind": "owner", "started_at": "2026-12-05T19:31:00Z", "status": "changed", "elapsed_s": 0.0, "attempt": 1, "result": {"actor": "nightwatch", "from": "nightwatch", "to": null, "why": "a design decision"}}
    ]));
    open_task_tab(&mut h, "t-running");
    let steps = h.bounds("task-pane-steps");
    let texts = texts_in(&mut h, steps);
    assert!(texts.iter().any(|t| t.starts_with("nightwatch gave this task back, ")), "the Steps carry the bot's own hand-back: {texts:?}");
}

#[gpui::test]
fn no_new_bot_and_no_hand_over_when_the_control_plane_cannot_answer(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-gated", W, H);
    assert!(h.has_text("New bot"), "the bot list answered, so New bot is offered:\n{}", h.text_snapshot());
    let half = h.bounds("sidebar-new-session").size.width;

    h.fake.without_bots();
    h.perform_effect(Effect::LoadBots("harbor".into()));
    assert!(!h.read(|s| s.state.bots_supported("harbor")), "the project's bots are not known");
    assert!(!h.has_text("New bot"), "a control plane without the bots route shows no New bot:\n{}", h.text_snapshot());
    let alone = h.bounds("sidebar-new-session");
    assert!(alone.size.width >= half * 2. - px(1.), "with New bot gone New session alone spans the whole foot, not its left half: {alone:?} against the half {half:?}");

    h.fake.without_owner_change();
    h.perform_effect(Effect::ProbeOwnerChange);
    assert_eq!(h.read(|s| s.state.owner_change), Some(false), "the probe found no hand-over call");
    open_task_tab(&mut h, "t-running");
    assert!(h.bounds_or_none("task-more").is_none(), "…so the task page draws no ⋯");
    assert!(!h.texts().iter().any(|t| t == "Hand to bot…"), "…and no hand-over anywhere:\n{}", h.text_snapshot());
}
