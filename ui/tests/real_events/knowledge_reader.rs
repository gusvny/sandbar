#[gpui::test]
fn the_knowledge_reader_scrolls_three_wheel_ticks_to_the_last_paragraph(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "reader-scroll", W, H);
    h.dispatch(Msg::ShowRail(RailTab::Knowledge));
    h.click("know-app:knowledge/scroll.md");
    assert!(h.has_text("Reader Scroll Spec"), "the reader tab is open:\n{}", h.text_snapshot());

    let reader = h.bounds("know-body");
    let last = h.text_bounds("last paragraph of the reader").expect("the last paragraph is in the document");
    assert!(last.top() >= reader.bottom() - px(1.), "before scrolling it is below the reader's fold: last {last:?} reader {reader:?}");

    h.wheel(reader.center(), 3, 10.0);

    let reader = h.bounds("know-body");
    let last = h.text_bounds("last paragraph of the reader").expect("the last paragraph is still there");
    assert!(last.top() >= reader.top() - px(1.), "three ticks scrolled it up into the reader: last {last:?} reader {reader:?}");
    assert!(last.bottom() <= reader.bottom() + px(2.), "…and it is on screen, not scrolled past: last {last:?} reader {reader:?}");
}

#[gpui::test]
fn typing_review_narrows_the_knowledge_list_to_a_title_a_tag_or_a_body(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "knowledge-search", W, H);
    h.dispatch(Msg::ShowRail(RailTab::Knowledge));
    assert!(h.has_text("Unrelated notes"), "the opened folder lists every document:\n{}", h.text_snapshot());

    h.click("know-search");
    h.type_text("review");

    assert!(h.has_text("Unrelated notes"), "the list has not followed yet:\n{}", h.text_snapshot());
    h.advance(knowledge::SETTLE_MS);

    let texts = h.texts();
    assert!(texts.iter().any(|t| t == "Review the landing"), "the title's match is listed: {texts:?}");
    assert!(texts.iter().any(|t| t == "Tag rule"), "the tag's match is listed: {texts:?}");
    assert!(texts.iter().any(|t| t == "A body note"), "the body's match is listed: {texts:?}");
    assert!(texts.iter().any(|t| t == "Closed the old parser"), "a history match is listed too, though history is folded: {texts:?}");
    assert!(texts.iter().any(|t| t == "history/202612/old-parser.md"), "a match in a folded folder is shown with its path: {texts:?}");
    assert!(!texts.iter().any(|t| t == "Unrelated notes"), "a document with no match in title, tag or body is gone: {texts:?}");
    assert!(!texts.iter().any(|t| t == "Reader Scroll Spec"), "so is one whose body holds nothing of the word: {texts:?}");
    assert!(texts.iter().any(|t| t == "4 matches"), "the box says how many documents matched: {texts:?}");
}

#[gpui::test]
fn typing_one_letter_into_the_knowledge_filter_keeps_the_window_up(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "knowledge-one-letter", W, H);
    h.dispatch(Msg::ShowRail(RailTab::Knowledge));
    assert!(h.has_text("Unrelated notes"), "the opened folder lists every document:\n{}", h.text_snapshot());

    h.click("know-search");
    let field = h.read(|shell| shell.knowledge_field.clone());
    let marked = |h: &mut Harness| h.with_window(|window, cx| field.update(cx, |f, cx| f.replace_and_mark_text_in_range(None, "r", None, window, cx)));
    let committed = |h: &mut Harness| h.with_window(|window, cx| field.update(cx, |f, cx| f.replace_text_in_range(None, "r", window, cx)));
    marked(&mut h);
    h.pump();
    marked(&mut h);
    h.pump();
    committed(&mut h);
    h.pump();

    let draft = h.read(|s| s.state.knowledge.draft.clone());
    assert_eq!(draft, "r", "the field took the letter the input method marked and then committed: {draft:?}");
    assert!(h.has_text("Unrelated notes"), "the list still paints (it follows only after the pause):\n{}", h.text_snapshot());

    h.type_text("eview");
    h.advance(knowledge::SETTLE_MS);
    let texts = h.texts();
    assert!(texts.iter().any(|t| t == "4 matches"), "the settle narrowed the list as before: {texts:?}");
    assert!(!texts.iter().any(|t| t == "Unrelated notes"), "a document with no match is gone: {texts:?}");
}

#[gpui::test]
fn the_knowledge_tree_draws_two_nested_folders_and_the_filter_finds_a_file_in_a_folded_one(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "knowledge-tree", W, H);
    h.dispatch(Msg::ShowRail(RailTab::Knowledge));
    assert!(h.has_text("knowledge"), "the tree is rooted at the knowledge directory:\n{}", h.text_snapshot());
    assert!(h.has_text("history"), "its folders are rows:\n{}", h.text_snapshot());
    assert!(!h.has_text("Closed the old parser"), "the history folder is folded by default:\n{}", h.text_snapshot());
    let drawn = h.texts();
    assert!(!drawn.iter().any(|t| t == "src" || t == "docs" || t == "README.txt"), "the repository's own folders and files are not knowledge rows: {drawn:?}");

    h.click("kdir-app:history");
    assert!(h.has_text("202612"), "the first level opens:\n{}", h.text_snapshot());
    assert!(!h.has_text("Closed the old parser"), "the folder inside it is still folded:\n{}", h.text_snapshot());
    h.click("kdir-app:history/202612");
    assert!(h.has_text("Closed the old parser"), "both levels of the tree are drawn:\n{}", h.text_snapshot());
    assert!(h.has_text("History"), "the category is a quiet mark on the row:\n{}", h.text_snapshot());

    h.click("kdir-app:history/202612");
    assert!(!h.has_text("Closed the old parser"), "folded again:\n{}", h.text_snapshot());
    h.click("know-search");
    h.type_text("parser");
    h.advance(knowledge::SETTLE_MS);
    let texts = h.texts();
    assert!(texts.iter().any(|t| t == "Closed the old parser"), "the filter finds a file in a folded folder: {texts:?}");
    assert!(texts.iter().any(|t| t == "history/202612/old-parser.md"), "…and shows it with its path: {texts:?}");
}

#[gpui::test]
fn a_file_added_to_the_knowledge_directory_appears_after_a_refresh(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "knowledge-refresh", W, H);
    h.dispatch(Msg::ShowRail(RailTab::Knowledge));
    assert!(h.has_text("Unrelated notes"), "the folder is open:\n{}", h.text_snapshot());

    h.fake.push_knowledge_entry("harbor", json!({"id": "fresh", "repo": "app", "path": "knowledge/fresh.md", "title": "A fresh note", "category": "note", "status": "draft", "updated": "2026-12-11", "tags": []}));
    h.fake.set_listing("harbor", "app", "knowledge", json!([
        {"name": "body-note.md", "kind": "file", "size": 60},
        {"name": "diagram.png", "kind": "file", "size": 2048},
        {"name": "fresh.md", "kind": "file", "size": 40},
        {"name": "review.md", "kind": "file", "size": 80},
        {"name": "scroll.md", "kind": "file", "size": 900},
        {"name": "tag-rule.md", "kind": "file", "size": 70},
        {"name": "unrelated.md", "kind": "file", "size": 50}
    ]));
    h.tick();

    assert!(h.has_text("A fresh note"), "the file added to the knowledge directory is there after a refresh:\n{}", h.text_snapshot());
    assert!(h.has_text("diagram.png"), "and so is a file the page cannot read as knowledge:\n{}", h.text_snapshot());
    assert!(!h.has_text("could not be read"), "the page says nothing about the file it cannot read:\n{}", h.text_snapshot());
}

#[gpui::test]
fn page_down_moves_the_knowledge_reader(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "reader-page", W, H);
    h.dispatch(Msg::ShowRail(RailTab::Knowledge));
    h.click("know-app:knowledge/scroll.md");

    let reader = h.bounds("know-body");
    let before = h.text_bounds("last paragraph of the reader").expect("the last paragraph is in the document");
    assert!(before.top() >= reader.bottom() - px(1.), "before the key it is below the reader's fold: last {before:?} reader {reader:?}");

    h.keys("pagedown");

    let reader = h.bounds("know-body");
    let after = h.text_bounds("last paragraph of the reader").expect("the last paragraph is still there");
    assert!(after.top() < before.top(), "Page Down moved the document up: before {before:?} after {after:?}");
    assert!(after.top() >= reader.top() - px(1.) && after.bottom() <= reader.bottom() + px(2.), "…until the last line is on screen: last {after:?} reader {reader:?}");

    h.keys("home");
    let reader = h.bounds("know-body");
    let back = h.text_bounds("last paragraph of the reader").expect("the last paragraph is still there");
    assert!(back.top() >= reader.bottom() - px(1.), "Home went back to the top: last {back:?} reader {reader:?}");
}

#[gpui::test]
fn cmd_w_closes_the_knowledge_reader_and_returns_to_the_previous_pane(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "reader-close", W, H);
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-waiting".into())));
    h.dispatch(Msg::ShowRail(RailTab::Knowledge));
    h.click("know-app:knowledge/scroll.md");
    assert!(h.has_text("The reader must scroll with the wheel."), "the document is open:\n{}", h.text_snapshot());
    assert_eq!(h.read(|s| s.state.active_of("harbor").key()), "know:app:knowledge/scroll.md");

    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-running".into())));
    h.click("ctab-know:app:knowledge/scroll.md");
    assert_eq!(h.read(|s| s.state.active_of("harbor").key()), "know:app:knowledge/scroll.md");

    h.keys("cmd-w");

    let tabs = h.read(|s| s.state.tabs_of("harbor").iter().map(|t| t.key()).collect::<Vec<_>>());
    assert_eq!(tabs, vec!["chat", "task:t-waiting", "task:t-running"], "the reader tab went; the tasks stayed");
    assert_eq!(h.read(|s| s.state.active_of("harbor").key()), "task:t-waiting", "back to the pane the reader was opened from");
    assert!(!h.has_text("The reader must scroll with the wheel."), "the document is no longer drawn:\n{}", h.text_snapshot());
}
