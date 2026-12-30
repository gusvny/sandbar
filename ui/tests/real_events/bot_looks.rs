fn new_bot(h: &mut Harness, name: &str) {
    h.click("sidebar-new-bot");
    h.click("bot-name");
    h.keys("cmd-a");
    h.type_text(name);
    h.click("sheet-ok");
}

fn wears_no_look(h: &mut Harness, area: Bounds<Pixels>, whose: &str) {
    for mark in sandbar_ui::botlook::Mark::ALL {
        let drawn = h.painted_marks(&format!("bot-mark-{}", mark.name())).into_iter().find(|m| inside(m.bounds, area));
        assert!(drawn.is_none(), "{whose} wears no bot's mark, and {} is drawn in {:?}:\n{}", mark.name(), area, h.text_snapshot());
    }
}

#[gpui::test]
fn two_bots_at_work_wear_a_colour_and_a_mark_each_on_the_rows_the_cards_and_the_task_page(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "bot-looks", W, H);
    new_bot(&mut h, "Cod");
    new_bot(&mut h, "Otter");
    push_task(&mut h, task_row("t-cod", "Prune the worktrees", "running", Some("Cod")));
    push_task(&mut h, task_row("t-otter", "Sort the rail", "running", Some("Otter")));
    push_task(&mut h, task_row("t-otter-wait", "Answer the reviewer", "awaiting_ruling", Some("Otter")));

    let names: Vec<String> = h.read(|s| s.state.bot_names("harbor").into_iter().collect());
    let (cod, otter) = (bot_look(&mut h, "Cod"), bot_look(&mut h, "Otter"));
    assert_eq!(names, vec!["Cod", "Otter", "nightwatch", "watcher"], "the two new bots are the project's, beside its two fixture bots");
    let rule = sandbar_ui::botlook::assign(names.iter().map(String::as_str));
    assert_eq!((cod, otter), (rule["Cod"], rule["Otter"]), "the window wears what the rule gives the project's bots");
    assert_ne!(cod.colour, otter.colour, "a colour each");
    assert_ne!(cod.mark, otter.mark, "a mark each");
    let (cod_colour, otter_colour) = (h.read(|s| s.theme.bot_colour(cod.colour)), h.read(|s| s.theme.bot_colour(otter.colour)));
    assert_ne!(cod_colour, otter_colour, "the two colours are two colours on screen");

    for (id, name, where_) in [
        ("task-t-cod", "Cod", "a running row of the list"),
        ("task-t-otter", "Otter", "a running row of the list"),
        ("task-t-otter-wait", "Otter", "a waiting row of the pinned group"),
        ("sidebar-row-s-new-bot", "Cod", "Cod's card"),
        ("sidebar-row-s-new-bot-2", "Otter", "Otter's card"),
    ] {
        let area = h.bounds(id);
        assert_wears(&mut h, area, name, where_);
    }
    for (id, word) in [("sidebar-row-s-new-bot", strings::t("bot.status.working")), ("sidebar-row-s-new-bot-2", strings::t("bot.status.working"))] {
        let card = h.bounds(id);
        assert!(texts_in(&mut h, card).iter().any(|t| t == word), "a bot with a task at work says so on its card:\n{}", h.text_snapshot());
    }
    let (persons_row, persons_card) = (h.bounds("task-t-running"), h.bounds("sidebar-row-s-orca"));
    wears_no_look(&mut h, persons_row, "a person's row");
    wears_no_look(&mut h, persons_card, "a person's card");

    h.click("task-t-otter-wait");
    let area = h.bounds("task-t-otter-wait");
    assert_wears(&mut h, area, "Otter", "the selected waiting row");
    let area = h.bounds("task-owner");
    assert_wears(&mut h, area, "Otter", "its task page");
    h.click("task-more");
    let area = h.bounds("task-hand-Cod");
    assert_wears(&mut h, area, "Cod", "the hand-over menu");
    let area = h.bounds("task-hand-Otter");
    assert_wears(&mut h, area, "Otter", "the hand-over menu");
    assert_ne!(bot_look(&mut h, "Cod"), bot_look(&mut h, "Otter"), "the menu lists the two in two looks");

    let fake = h.fake.clone();
    drop(h);
    let mut h = Harness::reopen(cx, "bot-looks-again", W, H, fake, |_| {});
    assert_eq!((bot_look(&mut h, "Cod"), bot_look(&mut h, "Otter")), (cod, otter), "a window opened afresh gives each bot the look it had");
    let area = h.bounds("task-t-cod");
    assert_wears(&mut h, area, "Cod", "after a restart, the row");
    let area = h.bounds("sidebar-row-s-new-bot-2");
    assert_wears(&mut h, area, "Otter", "after a restart, the card");
}
