fn scratch_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("sandbar-previews-events-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

fn write_dated(path: &std::path::Path, bytes: &[u8], secs: u64) -> std::time::SystemTime {
    std::fs::write(path, bytes).unwrap();
    let mtime = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
    std::fs::OpenOptions::new().write(true).open(path).unwrap().set_modified(mtime).unwrap();
    mtime
}

fn cache_picture(home: &std::path::Path, file: &std::path::Path, mtime: std::time::SystemTime, png: &[u8]) -> std::path::PathBuf {
    let key = sandbar_ui::previews::key(&file.to_string_lossy(), std::fs::metadata(file).unwrap().len(), sandbar_ui::previews::stamp(mtime));
    let cache = sandbar_ui::previews::cached(home, &key);
    std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
    std::fs::write(&cache, png).unwrap();
    cache
}

fn within(a: Pixels, b: f32) -> bool {
    (a - px(b)).abs() <= px(1.)
}

#[gpui::test]
fn a_card_with_a_cached_picture_shows_the_picture_and_a_card_without_one_the_icon(cx: &mut TestAppContext) {
    let dir = scratch_dir("cards");
    let home = dir.join("home");
    let paper = dir.join("paper.pdf");
    let mtime = write_dated(&paper, b"%PDF-1.4 test", 1_700_000_000);
    let png = sandbar_ui::attach::unbase64(&orca_base64()).unwrap();
    let cache = cache_picture(&home, &paper, mtime, &png);
    let draft = dir.join("draft.docx");
    write_dated(&draft, b"PK\x03\x04 a draft Quick Look never sees in a test build", 1_700_000_000);
    let (paper, draft) = (paper.to_string_lossy().to_owned(), draft.to_string_lossy().to_owned());
    let mut h = open_orca(cx, "card-previews", W, H);
    h.set_preview_home(home.clone());
    send_turn(&mut h, "s-orca", &[
        sent("att-1", "paper.pdf", "application/pdf", 14, "the paper", &paper),
        sent("att-2", "draft.docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document", 52, "no picture yet", &draft),
    ]);
    wait_until(&mut h, "the cached picture is on its card", |h| !h.painted_marks("file-thumb-att-1").is_empty());
    let thumb = h.bounds("file-thumb-att-1");
    assert!(within(thumb.size.height, sandbar_ui::ui::previews::HEIGHT as f32), "the picture is drawn 96 px tall, its border inside: {thumb:?}");
    assert!(h.painted_marks("file-badge-att-1").is_empty(), "the icon gives way to the picture: {}", h.text_snapshot());
    assert!(cache.is_file(), "the cached picture is read where it is, not made again");
    assert!(h.painted_marks("file-thumb-att-2").is_empty(), "a card without a picture has no picture slot: {}", h.text_snapshot());
    let badge = h.bounds("file-badge-att-2");
    assert!(within(badge.size.width, 40.) && within(badge.size.height, 40.), "the icon is the 40 px badge: {badge:?}");
    seat_in_chat(&mut h, "file-thumb-att-1");
    h.click("file-thumb-att-1");
    assert!(matches!(h.read(|s| s.state.active_of("harbor")), CentreTab::Viewer { path } if path == paper), "the picture opens the viewer, as the name does: {:?}", h.read(|s| s.state.active_of("harbor").key()));
    h.click("viewer-close");
    for _ in 0..3 {
        h.pump();
        h.tick();
    }
    assert_eq!(h.preview_runs(), 1, "one generation was asked for the card without a picture, and its failure is not retried frame after frame");
    assert!(!h.painted_marks("file-badge-att-2").is_empty() && h.painted_marks("file-thumb-att-2").is_empty(), "the failed card fell back to the icon");
    assert!(!h.painted_marks("file-thumb-att-1").is_empty() && h.painted_marks("file-badge-att-1").is_empty(), "and the loaded one still shows its picture, not the icon");
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn a_file_above_the_preview_cap_shows_its_size_and_the_reason_and_opens_no_viewer(cx: &mut TestAppContext) {
    let mut h = open_orca(cx, "card-cap", W, H);
    let bytes = sandbar_ui::previews::CAP + 1;
    send_turn(&mut h, "s-orca", &[
        sent("att-9", "huge.pdf", "application/pdf", bytes, "the paper", "/data/attachments/att-9.pdf"),
        sent("att-8", "huge.zip", "application/zip", bytes, "the dump", "/data/attachments/att-8.zip"),
    ]);
    let reason = sandbar_ui::previews::refusal(bytes).unwrap();
    let card = h.texts_within("file-card-att-9");
    assert!(card.iter().any(|t| t == &reason), "the card's message says why there is no preview: {card:?}");
    assert!(card.iter().any(|t| t == &sandbar_ui::strings::big(bytes)), "the card shows the file's size: {card:?}");
    assert!(h.bounds_or_none("file-view-att-9").is_none() && h.painted_marks("file-thumb-att-9").is_empty(), "nothing previews it: {}", h.text_snapshot());
    assert!(!h.painted_marks("file-badge-att-9").is_empty(), "the icon stays");
    assert_eq!(h.preview_runs(), 0, "and nothing is generated for it");
    let card = h.texts_within("file-card-att-8");
    assert!(card.iter().all(|t| t != &reason), "a kind that never had a preview says nothing of the limit: {card:?}");
    assert!(card.iter().any(|t| t == &sandbar_ui::strings::big(bytes)), "but shows its size like any card: {card:?}");
    assert!(!h.painted_marks("file-badge-att-8").is_empty() && h.painted_marks("file-thumb-att-8").is_empty(), "and keeps its icon: {}", h.text_snapshot());
}

#[gpui::test]
fn a_long_text_preview_is_cut_at_the_lines_with_the_count_of_the_rest(cx: &mut TestAppContext) {
    let fake = sandbar_ui_core::fixtures::Fake::start();
    fake.set_listing("harbor", "app", "", json!([{"name": "long.txt", "kind": "file", "size": 9000}, {"name": "long.md", "kind": "file", "size": 8000}, {"name": "short.txt", "kind": "file", "size": 12}]));
    let lines = |n: usize| (1..=n).map(|n| format!("line {n}")).collect::<Vec<_>>().join("\n");
    let cut = sandbar_ui::previews::TEXT_LINES;
    fake.set_doc("harbor", "app", "long.txt", &format!("{}\n", lines(cut + 500)));
    fake.set_doc("harbor", "app", "long.md", &format!("# Long\n\n{}\n", lines(cut + 1)));
    fake.set_doc("harbor", "app", "short.txt", "line 1\nline 2\n");
    let mut h = Harness::reopen(cx, "text-cut", W, H, fake, |_| {});
    h.dispatch(Msg::ShowRail(RailTab::Files));
    h.pump();

    h.click("file-app-long.txt");
    assert_eq!(h.read(|s| s.state.active_of("harbor").key()), "file:app:long.txt", "a text file opens in the text preview: {:?}", h.read(|s| s.state.active_of("harbor").key()));
    let cut_line = sandbar_ui::strings::count("file.text_cut", 500, "line", "lines");
    assert!(!h.texts_within("file-body").iter().any(|t| t == &cut_line), "the count is the last line of the shown text, below the fold of a long file");
    let at = h.bounds("file-body").center();
    h.wheel_pixels(at, -1_000_000.);
    assert!(h.texts_within("file-body").iter().any(|t| t == &cut_line), "and the rest is counted at the end: {}", h.text_snapshot());
    assert!(h.has_text(&format!("line {}", cut + 1)) == false, "the lines past the cut are never drawn: {}", h.text_snapshot());
    assert!(h.has_text(&format!("line {cut}")), "the last shown line is drawn above the count: {}", h.text_snapshot());

    h.click("file-app-long.md");
    let at = h.bounds("file-body").center();
    h.wheel_pixels(at, -1_000_000.);
    assert!(!h.painted_marks("file-cut").is_empty(), "a markdown file is cut by the same lines: {}", h.text_snapshot());
    let said = strings::count("file.text_cut", 3, "line", "lines");
    assert!(h.texts_within("file-body").iter().any(|t| t == &said), "the heading and the blank line count as lines: {said:?}");

    h.click("file-app-short.txt");
    wait_until(&mut h, "the short file is shown whole", |h| h.has_text("line 2"));
    assert!(h.painted_marks("file-cut").is_empty(), "a text within the lines is shown whole: {}", h.text_snapshot());
    assert!(h.has_text("line 2"), "{}", h.text_snapshot());
}

#[gpui::test]
fn a_card_of_the_files_tab_shows_the_size_of_the_file_on_disk(cx: &mut TestAppContext) {
    let workspace = scratch_dir("rail");
    std::fs::create_dir_all(workspace.join("app")).unwrap();
    std::fs::write(workspace.join("app").join("blob.bin"), vec![0u8; 3000]).unwrap();
    let fake = sandbar_ui_core::fixtures::Fake::start();
    fake.set_binary("harbor", "app", "blob.bin");
    let mut h = Harness::open(cx, "rail-size", W, H);
    h.dispatch(Msg::ShowRail(RailTab::Files));
    h.fake.set_workspace("harbor", &workspace.to_string_lossy());
    h.fake.set_listing("harbor", "app", "", json!([{"name": "blob.bin", "kind": "file", "size": 3000}]));
    h.tick();
    let entries = [sandbar_ui::model::FileEntry { name: "blob.bin".to_owned(), kind: "file".to_owned(), size: Some(3000), ..Default::default() }];
    h.dispatch(Msg::DirListed("harbor".to_owned(), "app".to_owned(), String::new(), Ok(entries.to_vec())));
    h.click("file-app-blob.bin");
    let size = sandbar_ui::strings::big(3000);
    wait_until(&mut h, "the card shows the file's size", |h| h.texts_within("file-card").iter().any(|t| t == &size));
    assert!(!h.painted_marks("file-badge-harbor:app:blob.bin").is_empty(), "a file of no preview kind keeps its icon: {}", h.text_snapshot());
    assert_eq!(h.preview_runs(), 0, "and generates nothing");
    let _ = std::fs::remove_dir_all(&workspace);
}

#[gpui::test]
fn a_csv_opens_as_a_table_with_the_line_of_how_many_rows_are_shown(cx: &mut TestAppContext) {
    let workspace = scratch_dir("csv-table");
    std::fs::create_dir_all(workspace.join("app")).unwrap();
    let mut text = String::from("id,note\n");
    for n in 0..20_000 {
        text.push_str(&format!("{n},\"row, {n}\"\n"));
    }
    let (long, short) = (workspace.join("app").join("rows.csv"), workspace.join("app").join("tiny.csv"));
    std::fs::write(&long, &text).unwrap();
    std::fs::write(&short, "a,b\n1,2\n").unwrap();
    let fake = sandbar_ui_core::fixtures::Fake::start();
    fake.set_listing("harbor", "app", "", json!([{"name": "rows.csv", "kind": "file", "size": text.len()}, {"name": "tiny.csv", "kind": "file", "size": 8}]));
    let mut h = Harness::open(cx, "csv-table", W, H);
    h.dispatch(Msg::ShowRail(RailTab::Files));
    h.fake.set_workspace("harbor", &workspace.to_string_lossy());
    h.tick();
    let entries = [("rows.csv", text.len()), ("tiny.csv", 8)].map(|(name, size)| sandbar_ui::model::FileEntry { name: name.to_owned(), kind: "file".to_owned(), size: Some(size as u64), ..Default::default() });
    h.dispatch(Msg::DirListed("harbor".to_owned(), "app".to_owned(), String::new(), Ok(entries.to_vec())));
    let (long, short) = (long.to_string_lossy().into_owned(), short.to_string_lossy().into_owned());

    h.click("file-app-rows.csv");
    assert_eq!(h.read(|s| s.state.active_of("harbor").key()), format!("viewer:{long}"), "a csv opens in the viewer, not as text: {:?}", h.read(|s| s.state.active_of("harbor").key()));
    let frame = sandbar_ui::ui::live::viewer_last().unwrap_or_else(|| panic!("the window asked for the page of the csv"));
    assert_eq!(frame.target.kind, sandbar_ui::viewer::Kind::Csv, "the page is asked for a table");
    let page = h.mark_bounds("viewer-page").unwrap();
    let words = h.texts_within("viewer-toolbar");
    assert!(words.iter().any(|w| w == strings::t("file.kind.csv")), "the toolbar names the kind: {words:?}");
    assert!(words.iter().all(|w| w != strings::t("rail.loading")), "a table has no pager: {words:?}");
    assert!(h.mark_bounds("viewer-rows").is_none(), "and no line of rows until the page has drawn its table: {}", h.text_snapshot());

    let sheet = sandbar_ui::viewer::sheet::table(&std::fs::read(&long).unwrap());
    assert_eq!((sheet.header.len(), sheet.rows.len(), sheet.total), (2, sandbar_ui::viewer::sheet::ROWS, 20_000), "the table the page is served is cut at the rows, and the rest is counted");
    let line = strings::rows_line(sheet.rows.len(), sheet.total).unwrap();
    assert_eq!(line, "first 500 rows of 20000");
    h.dispatch(Msg::ViewerRows { path: long.clone(), shown: sheet.rows.len(), total: sheet.total });
    assert_eq!(h.texts_within("viewer-rows"), vec![line.clone()], "the toolbar says how many rows are shown of how many: {}", h.text_snapshot());
    let rows = h.mark_bounds("viewer-rows").unwrap();
    let bar = h.bounds("viewer-toolbar");
    assert!(rows.top() >= bar.top() && rows.bottom() <= bar.bottom() && rows.bottom() <= page.top(), "the line sits in the toolbar, above the table: {rows:?} {bar:?} {page:?}");

    h.click("file-app-tiny.csv");
    assert_eq!(h.read(|s| s.state.active_of("harbor").key()), format!("viewer:{short}"), "a short csv opens in the viewer too");
    let sheet = sandbar_ui::viewer::sheet::table(&std::fs::read(&short).unwrap());
    assert_eq!((sheet.rows.len(), sheet.total), (1, 1));
    h.dispatch(Msg::ViewerRows { path: short.clone(), shown: sheet.rows.len(), total: sheet.total });
    assert!(h.mark_bounds("viewer-rows").is_none(), "a whole sheet has no line to say what is shown: {}", h.text_snapshot());
    assert!(h.mark_bounds("viewer-page").is_some(), "but its page is there");

    h.click("file-app-rows.csv");
    assert!(h.mark_bounds("viewer-rows").is_none(), "the long one comes back as a fresh page, with no line until it says its rows: {}", h.text_snapshot());
    h.dispatch(Msg::ViewerRows { path: long.clone(), shown: sandbar_ui::viewer::sheet::ROWS, total: 20_000 });
    assert_eq!(h.texts_within("viewer-rows"), vec![line], "and says it again: {}", h.text_snapshot());
    h.dispatch(Msg::ViewerFailed { path: long.clone(), why: "not a table".to_owned() });
    assert!(h.mark_bounds("viewer-rows").is_none() && h.has_text("not a table"), "a page that failed shows its reason and no rows: {}", h.text_snapshot());
    let _ = std::fs::remove_dir_all(&workspace);
}
