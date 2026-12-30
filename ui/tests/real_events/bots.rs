fn assert_new_bot_beside_new_session(h: &mut Harness, side: f32) {
    let session = h.bounds("sidebar-new-session");
    let bot = h.bounds("sidebar-new-bot");
    assert!((bot.top() - session.top()).abs() <= px(1.) && (bot.size.height - session.size.height).abs() <= px(1.), "New bot shares New session's row: new session {session:?} new bot {bot:?}");
    assert!(session.right() <= bot.left() + px(1.), "New session is the left one and New bot the right one: {session:?} {bot:?}");
    assert!((session.size.width - bot.size.width).abs() <= px(1.), "each takes half the foot: {session:?} {bot:?}");
    assert!(session.left() >= px(0.) && bot.right() <= px(side) + px(1.), "both are inside the sidebar's {side} px: {session:?} {bot:?}");
    let mut lines = Vec::new();
    for (word, owner) in [(strings::t("sidebar.new_session"), session), (strings::t("bot.new"), bot)] {
        let said = h.painted().into_iter().find(|p| p.text.trim() == word && inside(p.bounds, owner)).unwrap_or_else(|| panic!("the foot says {word} in {owner:?}:\n{}", h.text_snapshot()));
        lines.push(said.bounds.size.height);
    }
    assert!((lines[0] - lines[1]).abs() <= px(1.) && lines[0] <= px(21.), "both labels are one line of the same height: {lines:?}");
}

fn assert_said_whole(h: &mut Harness, owner_id: &str, word: &str) {
    let owner = h.bounds(owner_id);
    let said = h.painted().into_iter().find(|p| p.text.trim() == word && inside(p.bounds, owner)).unwrap_or_else(|| panic!("{owner_id} says {word} in {owner:?}:\n{}", h.text_snapshot()));
    let room = h.text_width(word, 12.5);
    assert!(said.bounds.size.width >= room - px(1.), "{word:?} is on screen whole in {owner_id}: {:?} holds it, the words need {room:?}\n{}", said.bounds, h.text_snapshot());
}

#[gpui::test]
fn new_bot_stands_beside_new_session_and_an_empty_goal_makes_a_bot(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-sheet", W, H);
    let side = h.read(|s| s.state.sidebar_width());
    assert_new_bot_beside_new_session(&mut h, side);
    let wide = 280.;
    h.dispatch(Msg::SidebarResize(wide, W));
    h.dispatch(Msg::SidebarDragEnd);
    assert_new_bot_beside_new_session(&mut h, wide);
    assert_said_whole(&mut h, "sidebar-new-session", strings::t("sidebar.new_session"));
    assert_said_whole(&mut h, "sidebar-new-bot", strings::t("bot.new"));

    let mut branch_task = task_row("t-taken-branch", "A taken branch", "closed", None);
    branch_task["close_state"] = json!("completed");
    branch_task["worktrees"][0]["branch"] = json!("bot/Krill");
    push_task(&mut h, branch_task);

    let bot = h.bounds("sidebar-new-bot");
    h.click_at(point(bot.right() - px(3.), bot.bottom() - px(3.)));
    assert!(h.read(|s| matches!(s.state.sheet, Some(Sheet::NewBot { .. }))), "the sheet is up from a click anywhere in New bot's half");
    let texts = h.texts();
    for word in ["Role", "Model", "Goal", "Name"] {
        assert!(texts.iter().any(|t| t == word), "the sheet has a {word} field: {texts:?}");
    }
    assert!(h.has_text("The bot starts on its own branch"), "the hint says what it will be:\n{}", h.text_snapshot());
    assert!(h.bounds_or_none("bot-role-nightwatch").is_some(), "the project's bot role is offered");
    for role in ["bot", "developer", "reviewer"] {
        assert!(h.bounds_or_none(&format!("bot-role-{role}")).is_none(), "only the bot role is offered, not every declared role: {role}");
    }
    assert!(texts.iter().any(|t| t == "nightwatch"), "the project's bot role is offered: {texts:?}");
    assert!(!texts.iter().any(|t| t == "developer" || t == "reviewer"), "only the bot role is offered, not every role: {texts:?}");
    assert!(h.has_text("Declared by /tmp/sandbar-fixtures/harbor/sandbar.project."), "the sheet says where the bot role came from:\n{}", h.text_snapshot());
    assert!(h.has_text("A bot is created with the bot role"), "the hint says why only the bot role:\n{}", h.text_snapshot());
    assert!(h.has_text("deepseek-v4-flash"), "the model chooser is the app's own:\n{}", h.text_snapshot());
    let taken = ["nightwatch", "watcher", "Orca", "Manta", "Kelp", "Fin", "Krill"];
    let first = h.read(|s| match &s.state.sheet {
        Some(Sheet::NewBot { name, .. }) => name.clone(),
        _ => String::new(),
    });
    assert!(!first.trim().is_empty(), "a name is suggested");
    assert!(taken.iter().all(|t| *t != first), "the suggestion is not one the project already holds: {first}");
    assert!(texts.iter().any(|t| t == &first), "the suggested name is in the field: {texts:?}");
    h.click("sheet-cancel");
    assert!(h.read(|s| s.state.sheet.is_none()), "the first sheet closed");
    h.click("sidebar-new-bot");
    let name = h.read(|s| match &s.state.sheet {
        Some(Sheet::NewBot { name, .. }) => name.clone(),
        _ => String::new(),
    });
    assert_ne!(first, name, "a second opening suggests a different name");
    assert!(taken.iter().all(|t| *t != name), "the fresh suggestion is not one the project already holds: {name}");
    let texts = h.texts();
    assert!(texts.iter().any(|t| t == &name), "the suggested name is in the field: {texts:?}");
    assert!(!h.has_text("A bot needs a one-line goal."), "the sheet asks for no goal:\n{}", h.text_snapshot());

    h.click("sheet-ok");

    let posts = |h: &mut Harness| h.fake.requests().into_iter().filter(|r| r == "POST /v1/bots").collect::<Vec<_>>();
    assert_eq!(posts(&mut h), vec!["POST /v1/bots"], "the sheet asked the control plane once, with no goal asked for");
    assert!(h.read(|s| s.state.sheet.is_none()), "the sheet closed after the bot was made:\n{}", h.text_snapshot());
    assert_eq!(h.read(|s| s.state.chat("harbor").session_id.clone()), Some("s-new-bot".to_owned()), "the bot's session is open");
    assert!(matches!(h.read(|s| s.state.active_of("harbor")), CentreTab::Chat), "the chat tab is the active one");
    assert!(h.has_text(&format!("bot/{name}")), "the bot's own tab says its branch:\n{}", h.text_snapshot());
    assert!(!h.has_text(&format!("· bot/{name}")), "…with no separator in front of it:\n{}", h.text_snapshot());
    let shown = h.read(|s| sandbar_ui::sidebar::fit_title(&name, s.state.sidebar_width()));
    let row = h.bounds(&format!("sidebar-row-s-new-bot"));
    let texts = texts_in(&mut h, row);
    assert!(texts.iter().any(|t| t == &shown), "the sidebar draws its row: {texts:?} shows {shown:?}");
    assert_wears(&mut h, row, &name, "the new bot's card");
}

#[gpui::test]
fn a_taken_bot_name_shows_the_servers_refusal_in_words(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-taken", W, H);
    h.click("sidebar-new-bot");
    h.click("bot-goal");
    h.type_text("keep the log quiet");
    h.click("bot-name");
    h.keys("cmd-a");
    h.type_text("nightwatch");
    h.click("sheet-ok");

    let posts = h.fake.requests().into_iter().filter(|r| r == "POST /v1/bots").collect::<Vec<_>>();
    assert_eq!(posts.len(), 1, "the sheet asked once: {:?}", h.fake.requests());
    assert!(h.read(|s| matches!(s.state.sheet, Some(Sheet::NewBot { .. }))), "the sheet stays up with the words");
    assert!(h.has_text("already exists in project"), "the server's refusal is shown in words:\n{}", h.text_snapshot());
    assert!(h.read(|s| s.state.chat("harbor").session_id.is_none()), "no session was opened");
}

#[gpui::test]
fn a_bot_row_carries_its_mark_its_name_its_waiting_count_and_its_word(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-row", W, H);
    push_task(&mut h, task_row("t-bot-wait", "Prune the worktrees", "awaiting_ruling", Some("nightwatch")));
    h.fake.set_session_busy("s-kelp", true);
    h.tick();

    let nightwatch = bot_look(&mut h, "nightwatch");
    let own = h.read(|s| s.theme.bot_colour(nightwatch.colour));
    let bot = h.bounds("sidebar-row-s-nightwatch");
    assert_wears(&mut h, bot, "nightwatch", "the bot's card");
    let texts = texts_in(&mut h, bot);
    assert!(texts.iter().any(|t| t.starts_with("nightwat")), "…and its name: {texts:?}");
    assert!(texts.iter().any(|t| t == "1"), "…and the count of its tasks that wait for a person: {texts:?}");
    assert!(texts.iter().any(|t| t == "idle"), "…and its own word where a person's row has the dot: {texts:?}");
    let painted = h.painted();
    let count = painted.iter().find(|p| p.text.trim() == "1" && p.bounds.top() >= bot.top() - px(1.) && p.bounds.bottom() <= bot.bottom() + px(1.)).unwrap_or_else(|| panic!("the count is drawn in the row:\n{}", h.text_snapshot()));
    assert_eq!(count.colour, Some(own), "the count is in the bot's colour");
    let word = painted.iter().find(|p| p.text.trim() == "idle").unwrap_or_else(|| panic!("the word is drawn:\n{}", h.text_snapshot()));
    assert_eq!(word.colour, Some(own), "the status word is in the bot's colour");
    assert!(h.bounds_or_none("sb-dot-s-nightwatch").is_none(), "a bot's row has no busy dot");

    assert!(h.bounds_or_none("sb-dot-s-kelp").is_some(), "a working session draws its dot");
    let person = h.bounds("sidebar-row-s-kelp");
    let texts = texts_in(&mut h, person);
    for word in ["working", "idle", "ended"] {
        assert!(!texts.iter().any(|t| t == word), "a person's row says no status word: {texts:?}");
    }
    assert!(!texts.iter().any(|t| t.chars().all(|c| c.is_ascii_digit())), "…and carries no count: {texts:?}");
}

fn bot_work(ahead: u64, uncommitted: u64, tasks: &[(&str, &str, bool)], as_of: &str) -> serde_json::Value {
    let work = sandbar_ui::model::BotWork {
        repos: vec![sandbar_ui::model::BotRepoWork { repo: "app".into(), ahead, behind: 0 }],
        uncommitted,
        uncommitted_task: None,
        tasks: tasks.iter().map(|(id, title, red)| sandbar_ui::model::BotTaskWork { id: (*id).to_owned(), title: (*title).to_owned(), red: *red }).collect(),
        as_of: as_of.to_owned(),
    };
    serde_json::to_value(work).unwrap()
}

#[gpui::test]
fn a_bots_row_draws_the_branch_and_its_lead_whole_under_its_goal_on_the_counts_line(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-work-row", W, H);
    h.fake.set_session_work(
        "s-nightwatch",
        bot_work(
            8,
            0,
            &[("261205-1io6", "Fold a finished turn's step trace into one row", false), ("261208-xvy4", "Disk: worktree build output pruned", true)],
            "2026-12-08T09:05:00Z",
        ),
    );
    h.tick();
    push_task(&mut h, task_row("t-bot-wait-row", "Wait for a person", "awaiting_ruling", Some("nightwatch")));
    h.tick();

    let row = h.bounds("sidebar-row-s-nightwatch");
    let status = text_in(&mut h, row, "idle").unwrap_or_else(|| panic!("the bot's status word is in its row:\n{}", h.text_snapshot()));
    let branch_text = strings::tf("bot.header_branch_ahead", &[("branch", "bot/nightwatch"), ("n", "8")]);
    let muted = h.read(|s| s.theme.muted);
    let painted = h.painted();
    let branch = painted
        .iter()
        .find(|p| p.text.trim() == branch_text && p.bounds.top() >= row.top() - px(1.) && p.bounds.bottom() <= row.bottom() + px(1.))
        .unwrap_or_else(|| panic!("the branch and its lead are drawn in the row:\n{}", h.text_snapshot()));
    assert_eq!(branch.colour, Some(muted), "the branch line is muted, not the status's violet");
    let branch_need = h.text_width(&branch_text, 11.);
    assert!(
        branch.bounds.size.width + px(1.) >= branch_need,
        "the default sidebar is wide enough for the branch and its lead to be painted whole, not cut to a few characters: the line is {:?}, the text needs {branch_need:?}",
        branch.bounds
    );
    assert!(branch.bounds.left() >= row.left() && branch.bounds.right() <= row.right() - px(1.), "the branch line stays in the row: {:?} in {row:?}", branch.bounds);
    let name = painted.iter().find(|p| p.text.trim().starts_with("nightwat") && p.bounds.top() >= row.top() - px(1.) && p.bounds.bottom() <= row.bottom() + px(1.)).expect("the name is drawn");
    assert!(branch.bounds.top() >= name.bounds.bottom() - px(1.), "the branch sits under the name: branch {:?} name {:?}", branch.bounds, name.bounds);
    let goal = h.text_bounds("daily: the whole fault suite green").expect("the goal is drawn");
    assert!((branch.bounds.left() - goal.left()).abs() <= px(1.), "the branch is aligned with the goal, one left edge for the card's secondary lines: branch {:?} goal {:?}", branch.bounds, goal);
    assert!(branch.bounds.top() >= goal.bottom() - px(1.), "the branch sits under the goal: branch {:?} goal {:?}", branch.bounds, goal);
    let count = painted.iter().find(|p| p.text.trim() == "1" && p.bounds.top() >= row.top() - px(1.) && p.bounds.bottom() <= row.bottom() + px(1.)).unwrap_or_else(|| panic!("the waiting count is in the row:\n{}", h.text_snapshot()));
    assert!(count.bounds.right() <= name.bounds.left() + px(1.), "the count stands before the name, far from the status word: count {:?} name {:?}", count.bounds, name.bounds);
    let _ = status;
}

#[gpui::test]
fn hovering_a_bots_row_lists_its_tasks_then_the_counts_and_the_time(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-work-hover", W, H);
    let first = "Fold a finished turn's step trace into one row";
    let second = "Disk: worktree build output pruned";
    h.fake.set_session_work(
        "s-nightwatch",
        bot_work(
            8,
            1,
            &[("261205-1io6", first, false), ("261208-xvy4", second, true)],
            "2026-12-08T09:05:00Z",
        ),
    );
    h.tick();

    let row = h.bounds("sidebar-row-s-nightwatch");
    h.mouse_move(row.center());
    h.pump();
    h.advance(600);
    let texts = h.texts();
    let line = |id: &str, title: &str, red: bool| strings::tf(if red { "bot.work.task_red" } else { "bot.work.task" }, &[("title", title), ("id", id)]);
    let first_line = line("261205-1io6", first, false);
    let second_line = line("261208-xvy4", second, true);
    let repo_line = strings::tf("bot.work.repo", &[("repo", "app"), ("ahead", "8")]);
    let dirty_line = strings::tf("bot.work.uncommitted", &[("n", "1")]);
    let as_of = strings::tf("bot.work.as_of", &[("time", &strings::clock("2026-12-08T09:05:00Z"))]);
    let at = |needle: &str| texts.iter().position(|t| t == needle).unwrap_or_else(|| panic!("the hover shows {needle:?}: {texts:?}"));
    assert!(first_line.contains(first) && first_line.ends_with("261205-1io6"), "the title comes first and the id after: {first_line}");
    assert!(second_line.contains('⚠'), "a carried red is marked: {second_line}");
    assert!(at(&first_line) < at(&second_line), "the task lines keep the control plane's newest-first order: {texts:?}");
    assert!(at(&second_line) < at(&repo_line), "the repository counts come after the tasks: {texts:?}");
    assert!(at(&repo_line) < at(&dirty_line), "the uncommitted count is with the repository counts: {texts:?}");
    assert!(at(&dirty_line) < at(&as_of), "the time comes last: {texts:?}");
}

#[gpui::test]
fn a_bots_hover_with_nothing_ahead_says_so_in_one_line(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-work-empty", W, H);
    h.fake.set_session_work(
        "s-watcher",
        bot_work(0, 0, &[], "2026-12-08T09:05:00Z"),
    );
    h.tick();

    let row = h.bounds("sidebar-row-s-watcher");
    let branch_text = strings::tf("bot.header_branch", &[("branch", "bot/watcher")]);
    let texts = texts_in(&mut h, row);
    assert!(texts.iter().any(|t| t == &branch_text), "the quiet row still names its branch, with no lead: {texts:?}");
    h.mouse_move(row.center());
    h.pump();
    h.advance(600);
    let texts = h.texts();
    assert!(texts.iter().any(|t| t == strings::t("bot.work.no_tasks")), "a bot with nothing ahead and nothing uncommitted still says so on hover, in one line: {texts:?}");
    let repo_line = strings::tf("bot.work.repo", &[("repo", "app"), ("ahead", "0")]);
    assert!(texts.iter().any(|t| t == &repo_line), "the repository counts follow: {texts:?}");
    assert!(!texts.iter().any(|t| t == &strings::tf("bot.work.uncommitted", &[("n", "0")])), "nothing uncommitted is not a line: {texts:?}");
}

#[gpui::test]
fn a_bots_hover_says_so_when_the_branch_leads_with_no_task_named(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-work-unnamed", W, H);
    h.fake.set_session_work("s-nightwatch", bot_work(2, 0, &[], "2026-12-08T09:05:00Z"));
    h.tick();

    let row = h.bounds("sidebar-row-s-nightwatch");
    let branch_text = strings::tf("bot.header_branch_ahead", &[("branch", "bot/nightwatch"), ("n", "2")]);
    let texts = texts_in(&mut h, row);
    assert!(texts.iter().any(|t| t == &branch_text), "the row says the branch leads by two: {texts:?}");
    h.mouse_move(row.center());
    h.pump();
    h.advance(600);
    let texts = h.texts();
    let unnamed = strings::tf("bot.work.no_named_task", &[("n", "2")]);
    assert!(texts.iter().any(|t| t == &unnamed), "two commits ahead with no task named say so: {texts:?}");
    assert!(!texts.iter().any(|t| t == strings::t("bot.work.no_tasks")), "…and never that nothing is ahead while the row says +2: {texts:?}");
    let repo_line = strings::tf("bot.work.repo", &[("repo", "app"), ("ahead", "2")]);
    assert!(texts.iter().any(|t| t == &repo_line), "the repository counts follow: {texts:?}");
}

#[gpui::test]
fn a_bot_tab_opens_with_its_block_folded_and_the_goal_and_branch_are_drawn_once_it_opens(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-line", W, H);
    open_session(&mut h, "s-nightwatch");
    let goal = "daily: the whole fault suite green";
    assert!(h.bounds_or_none("bot-block-row").is_some(), "the bot's name row is the fold row");
    assert!(h.bounds_or_none("bot-block").is_none(), "the block starts folded: nothing of the goal or the wakes is drawn");
    let pane = h.bounds("chat-pane");
    assert!(!texts_in(&mut h, pane).iter().any(|t| t == goal), "…so the goal is not in the pane at launch:\n{}", h.text_snapshot());
    assert!(h.bounds_or_none("bot-block-summary").is_none(), "with no wake the row's right says nothing:\n{}", h.text_snapshot());

    h.click("bot-block-row");
    let block = h.bounds("bot-block");
    let painted = h.painted();
    assert!(h.has_text(strings::t("bot.goal_heading")), "the goal has a small heading:\n{}", h.text_snapshot());
    let text = painted.iter().find(|p| p.text == goal && p.bounds.is_contained_within(&block)).unwrap_or_else(|| panic!("the goal is painted in the block:\n{}", h.text_snapshot()));
    assert_eq!(text.colour, Some(h.read(|s| s.theme.text)), "the goal is body text, not a muted line");
    assert_eq!(text.bounds.size.height, px(18.), "one line at 13/18: {:?}", text.bounds);
    assert!(text.bounds.bottom() <= block.bottom() + px(1.) && text.bounds.top() >= block.top() - px(1.), "…inside the block: text {:?} block {block:?}", text.bounds);
    assert!(h.has_text("bot/nightwatch"), "the branch is drawn under the goal:\n{}", h.text_snapshot());
    assert!(!h.has_text(&format!("{goal} · bot/nightwatch")), "the goal and the branch are two lines, never one:\n{}", h.text_snapshot());
    let composer = h.bounds("chat-box");
    assert!(block.bottom() < composer.top(), "the block is in the header, never in the composer: block {block:?} composer {composer:?}");

    push_task(&mut h, landed_row("t-landed-1", "nightwatch"));
    push_task(&mut h, landed_row("t-landed-2", "nightwatch"));
    assert!(h.has_text(&strings::tf("bot.header_branch_landings", &[("branch", "bot/nightwatch"), ("n", "2")])), "the number says what it counts: the landings the list knows:\n{}", h.text_snapshot());

    open_session(&mut h, "s-kelp");
    let pane = h.bounds("chat-pane");
    let texts = texts_in(&mut h, pane);
    assert!(!texts.iter().any(|t| t == strings::t("bot.goal_heading")), "a person's tab has no block: {texts:?}");
    let pane = h.bounds("chat-pane");
    let texts = texts_in(&mut h, pane);
    assert!(!texts.iter().any(|t| t == "bot/nightwatch"), "a person's tab says no branch: {texts:?}");
    assert!(!texts.iter().any(|t| t == goal), "…and no goal: {texts:?}");
}

#[gpui::test]
fn one_click_on_the_row_shows_the_goal_and_the_wakes_and_turns_the_chevron_and_a_second_click_folds_them(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-fold", W, H);
    h.fake.set_subscriptions("s-nightwatch", vec![
        json!({"id": "sub-landed", "session": "s-nightwatch", "source": {"kind": "task"}, "condition": {"event": "landed", "owned_only": true}, "condition_summary": "a landing completes (my tasks)", "prompt": "check the branch", "active": true}),
        json!({"id": "sub-tick", "session": "s-nightwatch", "source": {"kind": "time"}, "condition": {"mode": "interval", "seconds": 600}, "condition_summary": "every 600 s", "prompt": "run the suite", "active": true}),
    ]);
    open_session(&mut h, "s-nightwatch");
    assert!(h.bounds_or_none("bot-block").is_none(), "collapsed at launch");
    assert!(!h.has_text("a landing completes"), "…with no wake row on screen:\n{}", h.text_snapshot());

    h.click("bot-block-row");
    assert!(h.bounds_or_none("bot-block").is_some(), "one click shows the goal and the wakes");
    assert!(h.has_text("a landing completes (my tasks)") && h.has_text("every 10 minutes") && h.has_text(strings::t("bot.goal_heading")), "…the goal and the wakes are on screen:\n{}", h.text_snapshot());

    assert!(h.read(|s| s.state.bot_block_open()), "open after the first click");
    h.click("bot-block-row");
    assert!(!h.read(|s| s.state.bot_block_open()), "a second click folds the block");
    let pane = h.bounds("chat-pane");
    let texts = texts_in(&mut h, pane);
    assert!(!texts.iter().any(|t| t == "a landing completes (my tasks)" || t == strings::t("bot.goal_heading")), "…and the goal and the wakes are gone from the pane: {texts:?}");
    assert!(!h.has_text("a landing completes"), "…and the wakes are gone:\n{}", h.text_snapshot());

    h.click("bot-block-chevron");
    assert!(h.read(|s| s.state.bot_block_open()), "the chevron opens it too");
    assert!(h.read(|s| s.state.bot_block_open()), "the state says the block is open");
}

#[gpui::test]
fn the_summary_line_is_right_with_no_wake_with_one_and_with_several(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-summary", W, H);
    open_session(&mut h, "s-nightwatch");
    assert!(h.bounds_or_none("bot-block-summary").is_none(), "no wake: the summary line says nothing\n{}", h.text_snapshot());

    let next = local_clock(48, 3, 0);
    let landed = json!({"id": "sub-landed", "session": "s-nightwatch", "source": {"kind": "task"}, "condition_summary": "a landing completes (my tasks)", "prompt": "check the branch", "active": true});
    h.fake.set_subscriptions("s-nightwatch", vec![landed.clone()]);
    h.tick();
    assert!(h.has_text("1 wake"), "one wake, never due: the count alone:\n{}", h.text_snapshot());
    assert!(!h.has_text("next"), "…and no next time:\n{}", h.text_snapshot());
    let row = h.bounds("bot-block-row");
    let summary = h.bounds("bot-block-summary");
    let muted = h.read(|s| s.theme.muted);
    assert!(summary.right() <= row.right() + px(1.) && summary.top() >= row.top() - px(1.) && summary.bottom() <= row.bottom() + px(1.), "the summary sits at the row's right, on the name row: {summary:?} row {row:?}");
    let line = h.painted().into_iter().find(|p| p.text == "1 wake").unwrap();
    assert_eq!(line.colour, Some(muted), "the summary is secondary text");

    let tick = json!({"id": "sub-tick", "session": "s-nightwatch", "source": {"kind": "time"}, "condition": {"mode": "interval", "seconds": 600}, "condition_summary": "every 600 s", "prompt": "run the suite", "active": true, "next_due_at": next.to_rfc3339()});
    h.fake.set_subscriptions("s-nightwatch", vec![tick.clone()]);
    h.tick();
    let one = format!("1 wake · next {} 03:00", next.format("%-d %b"));
    assert!(h.has_text(&one), "one wake with a next time: the count in the singular, and when it fires:\n{}", h.text_snapshot());
    assert!(!h.has_text("1 wakes"), "…never one wakes:\n{}", h.text_snapshot());

    h.fake.set_subscriptions("s-nightwatch", vec![landed, tick]);
    h.tick();
    let want = format!("2 wakes · next {} 03:00", next.format("%-d %b"));
    assert!(h.has_text(&want), "several wakes: the count and when the next one fires:\n{}", h.text_snapshot());
}

#[gpui::test]
fn the_rail_card_shares_its_name_row_with_the_status_and_keeps_its_width(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-card", W, H);
    let card = |h: &mut Harness, word: &str| {
        h.painted();
        let row = h.bounds("sidebar-row-s-nightwatch");
        let painted = h.painted();
        let in_row = |p: &sandbar_ui::ui::record::PaintedText| p.bounds.top() >= row.top() - px(1.) && p.bounds.bottom() <= row.bottom() + px(1.);
        let name = painted.iter().find(|p| in_row(p) && p.text.starts_with("nightwat")).expect("the name is drawn");
        let status = painted.iter().find(|p| in_row(p) && p.text == word).unwrap_or_else(|| panic!("{word:?} is drawn:\n{}", h.text_snapshot()));
        (row, name.bounds, status.bounds)
    };
    let (row, name, idle) = card(&mut h, strings::t("bot.status.idle"));
    let nightwatch = bot_look(&mut h, "nightwatch");
    let own = h.read(|s| s.theme.bot_colour(nightwatch.colour));
    let muted = h.read(|s| s.theme.muted);
    let painted = h.painted();
    let status_text = painted.iter().find(|p| p.text == strings::t("bot.status.idle")).unwrap();
    assert_eq!(status_text.colour, Some(own), "the status keeps the bot's colour");
    assert_eq!(painted.iter().find(|p| inside(p.bounds, row) && p.text.starts_with("nightwat")).unwrap().colour, Some(own), "the name is in the bot's colour");
    assert_eq!(painted.iter().find(|p| p.text.starts_with("nightwat") && p.bounds.top() >= row.top() - px(1.)).unwrap().weight, gpui::FontWeight::NORMAL, "the name is not bold");
    let _ = muted;
    assert!((idle.top() - name.top()).abs() <= px(4.), "the status shares the name row (its top equals the name's within the line): status {idle:?} name {name:?}");
    assert!(idle.right() >= row.right() - px(26.) && idle.right() <= row.right(), "the status sits at the card's right edge: {idle:?} in {row:?}");
    let gem = h.painted_marks(&mark_name(nightwatch)).into_iter().find(|m| inside(m.bounds, row)).unwrap_or_else(|| panic!("the mark is drawn:\n{}", h.text_snapshot()));
    assert!((gem.bounds.top() - name.top()).abs() <= px(8.) && gem.bounds.right() <= name.left() + px(1.), "the gem sits on the name line, before the name: {:?} name {:?}", gem.bounds, name);

    let goal = h.text_bounds("daily: the whole fault suite green").unwrap_or_else(|| panic!("the goal is drawn:\n{}", h.text_snapshot()));
    assert!(goal.top() >= name.bottom() - px(1.), "the goal is under the name: goal {goal:?} name {name:?}");
    assert!(goal.size.height <= px(28.) + px(0.5), "at most two lines at 11/14: {:?}", goal.size);
    assert!(goal.left() >= row.left() && goal.right() <= row.right(), "the goal wraps inside the card: {goal:?} row {row:?}");
    let branch = h.text_bounds("bot/nightwatch").unwrap();
    assert!(branch.top() >= goal.bottom() - px(1.), "the branch line is under the goal: branch {branch:?} goal {goal:?}");
    assert!((branch.left() - goal.left()).abs() <= px(1.), "the branch line lines up with the goal: {:?} goal {:?}", branch, goal);
    assert!(branch.size.height <= px(14.) + px(0.5), "one line: {:?}", branch.size);

    h.fake.push_bot_running_task("harbor", "t-b1", "Fold the step trace", "nightwatch", "2026-12-08T20:00:00Z");
    h.tick();
    let (row2, name2, working) = card(&mut h, strings::t("bot.status.working"));
    assert_eq!(f32::from(row2.size.width), f32::from(row.size.width), "the card's width does not change when the status word changes: {row:?} -> {row2:?}");
    assert!((working.right() - idle.right()).abs() <= px(0.5).into() && (working.top() - name2.top()).abs() <= px(4.), "…and the new word sits at the same place on the name row: {working:?} was {idle:?}");
    let line = h.bounds("sb-branch-line-s-nightwatch");
    let texts = texts_in(&mut h, line);
    assert!(texts.len() == 1 && texts[0].contains(strings::t("bot.row.running").replace("{n}", "1").as_str()), "the branch and the counts are one secondary line: {texts:?}");
}

#[gpui::test]
fn a_goal_set_elsewhere_reaches_an_open_bots_row_and_header_and_clearing_it_returns_the_branch_alone(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-goal-event", W, H);
    open_session(&mut h, "s-nightwatch");
    h.click("bot-block-row");
    let old = "daily: the whole fault suite green";
    assert!(h.bounds("bot-goal").size.height > px(0.) && h.has_text(old), "the open block starts with the stored goal:\n{}", h.text_snapshot());

    let new = "Get the phone app's timing-only mode working";
    h.fake.set_bot_goal("s-nightwatch", new);
    h.poll_events();
    assert!(h.has_text(new), "the open block follows the event without a reload:\n{}", h.text_snapshot());
    assert!(!h.has_text(old), "…and the old goal is gone:\n{}", h.text_snapshot());
    let row = h.bounds("sidebar-row-s-nightwatch");
    let texts = texts_in(&mut h, row);
    assert!(texts.iter().any(|t| t.contains("Get the phone app")), "the row shows the bot's own words: {texts:?}");

    h.fake.set_bot_goal("s-nightwatch", "");
    h.poll_events();
    assert!(h.has_text("bot/nightwatch"), "clearing falls back to the branch alone:\n{}", h.text_snapshot());
    assert!(!h.has_text(new), "…and the old goal is gone:\n{}", h.text_snapshot());
    let pane = h.bounds("chat-pane");
    assert!(!texts_in(&mut h, pane).iter().any(|t| t == old || t == new), "no goal, no goal text in the pane: only the branch under the heading: {:?}", texts_in(&mut h, pane));
    let row = h.bounds("sidebar-row-s-nightwatch");
    let texts = texts_in(&mut h, row);
    assert!(!texts.iter().any(|t| t.contains("Get the phone app")), "the row shows no goal: {texts:?}");
}

#[gpui::test]
fn the_block_stays_as_the_person_left_it_across_sessions(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-fold-kept", W, H);
    open_session(&mut h, "s-nightwatch");
    assert!(h.bounds_or_none("bot-block").is_none(), "folded at launch");
    h.click("bot-block-row");
    assert!(h.read(|s| s.state.bot_block_open()), "the choice is the state's");
    open_session(&mut h, "s-kelp");
    open_session(&mut h, "s-nightwatch");
    assert!(h.bounds_or_none("bot-block").is_some(), "the block does not pop open again unasked: the person's choice is kept");
    assert!(h.read(|s| s.state.cfg.bot_block_open), "…in the config the app saves with its other view choices");
    h.click("bot-block-row");
    assert!(!h.read(|s| s.state.bot_block_open()), "and folds again on the next click");
}

#[gpui::test]
fn a_bots_row_counts_its_running_and_queued_tasks_and_its_hover_lists_the_queue(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-queue-row", W, H);
    h.fake.push_bot_running_task("harbor", "t-b1", "Fold the step trace", "nightwatch", "2026-12-08T20:00:00Z");
    h.fake.push_queued_task("harbor", "t-b3", "Prune the disk", "nightwatch", 2, 1, 1, "2026-12-08T20:14:00Z");
    h.fake.push_queued_task("harbor", "t-b2", "Sort the rail", "nightwatch", 1, 1, 1, "2026-12-08T20:14:00Z");
    h.tick();

    let row = h.bounds("sidebar-row-s-nightwatch");
    let texts = texts_at(&mut h, "sidebar-row-s-nightwatch");
    let running_line = strings::tf("bot.row.running", &[("n", "1")]);
    let queued_line = strings::tf("bot.row.queued", &[("n", "2")]);
    let line = h.bounds("sb-branch-line-s-nightwatch");
    let line_texts = texts_in(&mut h, line);
    assert!(line_texts.len() == 1 && line_texts[0].contains(&running_line) && line_texts[0].contains(&queued_line), "the branch and the counts are one secondary line: {line_texts:?}");
    assert!(line_texts[0].find(&running_line) < line_texts[0].find(&queued_line), "what runs, then what waits: {line_texts:?}");
    assert!(texts.iter().any(|t| t == strings::t("bot.status.working")), "the status word is still there: {texts:?}");
    assert!(line.size.height <= px(14.) + px(0.5), "the line is one line at 11/14: {:?}", line.size);
    assert!(line.bottom() <= row.bottom() + px(1.) && line.top() >= row.top(), "…inside the bot's row: {line:?} row {row:?}");

    h.mouse_move(row.center());
    h.pump();
    h.advance(600);
    let hovered = h.texts();
    let head = strings::tf("bot.queue.head", &[("n", "2")]);
    let at = |needle: &str| hovered.iter().position(|t| t == needle).unwrap_or_else(|| panic!("the hover shows {needle:?}: {hovered:?}"));
    let second = strings::tf("bot.work.task", &[("title", "Sort the rail"), ("id", "t-b2")]);
    let third = strings::tf("bot.work.task", &[("title", "Prune the disk"), ("id", "t-b3")]);
    assert!(at(&head) < at(&second), "the hover names the queue first: {hovered:?}");
    assert!(at(&second) < at(&third), "its tasks are listed in the order they will start, by title and id: {hovered:?}");
}
