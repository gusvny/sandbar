const PNG_1X1: &str = "89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d49444154789c63fcffff3f0303053705000c2a027b0000000049454e44ae426082";

fn bytes_of_hex(hex: &str) -> Vec<u8> {
    (0..hex.len()).step_by(2).map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap()).collect()
}

fn workspace_with_every_kind(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("sandbar-viewer-events-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("app")).unwrap();
    std::fs::write(dir.join("app").join("photo.png"), bytes_of_hex(PNG_1X1)).unwrap();
    dir.canonicalize().unwrap()
}

fn listing() -> serde_json::Value {
    json!([
        {"name": "README.txt", "kind": "file", "size": 46},
        {"name": "blob.bin", "kind": "file", "size": 8},
        {"name": "books.xlsx", "kind": "file", "size": 9000},
        {"name": "deck.pptx", "kind": "file", "size": 8000},
        {"name": "paper.pdf", "kind": "file", "size": 7000},
        {"name": "part.stl", "kind": "file", "size": 6000},
        {"name": "photo.png", "kind": "file", "size": 70},
        {"name": "rows.csv", "kind": "file", "size": 5000}
    ])
}

fn files_tab_with_every_kind(h: &mut Harness, workspace: &std::path::Path) {
    h.dispatch(Msg::ShowRail(RailTab::Files));
    h.fake.set_workspace("harbor", &workspace.to_string_lossy());
    h.fake.set_listing("harbor", "app", "", listing());
    h.tick();
    let entries = ["README.txt", "blob.bin", "books.xlsx", "deck.pptx", "paper.pdf", "part.stl", "photo.png", "rows.csv"].map(|name| sandbar_ui::model::FileEntry { name: name.to_owned(), kind: "file".to_owned(), size: Some(70), ..Default::default() });
    h.dispatch(Msg::DirListed("harbor".to_owned(), "app".to_owned(), String::new(), Ok(entries.to_vec())));
    assert!(h.bounds_or_none("file-app-paper.pdf").is_some(), "the repository's files are listed:\n{}", h.text_snapshot());
}

fn active_viewer(h: &mut Harness) -> String {
    h.read(|s| match s.state.active_of("harbor") {
        CentreTab::Viewer { path } => path,
        other => panic!("the viewer tab is active, not {other:?}"),
    })
}

fn toolbar_words(h: &mut Harness) -> Vec<String> {
    h.texts_within("viewer-toolbar")
}

fn seat_in_chat(h: &mut Harness, id: &str) {
    let pane = h.bounds("chat-pane");
    let at = point(pane.right() - px(12.), pane.top() + px(100.));
    for _ in 0..16 {
        let list = h.bounds("chat-list");
        if h.bounds_or_none(id).is_some_and(|b| b.top() >= list.top() && b.bottom() <= list.bottom()) {
            return;
        }
        h.wheel(at, 2, 12.);
    }
    panic!("{id} never came inside the chat list: {:?} {:?}", h.bounds_or_none(id), h.bounds("chat-list"));
}

#[gpui::test]
fn a_file_of_the_files_tab_opens_the_viewer_by_its_kind(cx: &mut TestAppContext) {
    let workspace = workspace_with_every_kind("kinds");
    let file = |name: &str| workspace.join("app").join(name);
    let mut h = Harness::open(cx, "viewer-kinds", W, H);
    files_tab_with_every_kind(&mut h, &workspace);

    h.click("file-app-photo.png");
    assert_eq!(h.read(|s| s.state.active_of("harbor")), CentreTab::File { repo: "app".into(), path: "photo.png".into() }, "a picture stays in the file tab, drawn inline there (ticket ①), not in the viewer");
    assert!(h.mark_bounds("viewer-page").is_none(), "and no page is made for it");
    for (name, kind, word) in [("paper.pdf", sandbar_ui::viewer::Kind::Pdf, strings::t("file.kind.pdf")), ("part.stl", sandbar_ui::viewer::Kind::Model(sandbar_ui::viewer::Model::Stl), strings::t("file.kind.stl")), ("deck.pptx", sandbar_ui::viewer::Kind::Office(sandbar_ui::viewer::Office::Pptx), strings::t("file.kind.pptx")), ("books.xlsx", sandbar_ui::viewer::Kind::Office(sandbar_ui::viewer::Office::Xlsx), strings::t("file.kind.xlsx")), ("rows.csv", sandbar_ui::viewer::Kind::Csv, strings::t("file.kind.csv"))] {
        h.click(&format!("file-app-{name}"));
        assert_eq!(active_viewer(&mut h), file(name).to_string_lossy().to_string(), "{name} opens the viewer tab");
        let page = h.mark_bounds("viewer-page").unwrap();
        let frame = sandbar_ui::ui::live::viewer_last().unwrap_or_else(|| panic!("the window asked for the page of {name}"));
        assert_eq!((frame.target.path.clone(), frame.target.kind), (file(name), kind), "the page is asked for the file and its kind");
        assert_eq!(frame.bounds, page, "the page's webview goes where the pane's canvas is: {:?} vs {page:?}", frame.bounds);
        assert_eq!(frame.theme, "light", "the page follows the window's theme");
        assert!(!frame.covered, "nothing covers it");
        let words = toolbar_words(&mut h);
        assert!(words.iter().any(|w| w == word), "the toolbar names the kind {word:?}: {words:?}");
        let paged = matches!(kind, sandbar_ui::viewer::Kind::Pdf | sandbar_ui::viewer::Kind::Office(sandbar_ui::viewer::Office::Docx | sandbar_ui::viewer::Office::Pptx));
        assert_eq!(words.iter().any(|w| w == strings::t("rail.loading")), paged, "{name} has a pager, counting, only when it is paged: {words:?}");
        assert_eq!(words.iter().any(|w| w == strings::t("file.reset_view")), matches!(kind, sandbar_ui::viewer::Kind::Model(_)), "{name} has model controls only for a model: {words:?}");
    }

    h.click("file-app-part.stl");
    let before = h.effects().len();
    h.click("viewer-reset");
    assert!(h.effects()[before..].contains(&Effect::ViewerReset { path: file("part.stl").to_string_lossy().to_string() }), "Reset view asks the page for its first view: {:?}", h.effects());
    let before = h.effects().len();
    h.click("viewer-wire");
    assert!(h.effects()[before..].contains(&Effect::ViewerWire { path: file("part.stl").to_string_lossy().to_string(), on: true }), "Wireframe asks the page for wireframe: {:?}", h.effects());
    assert!(h.read(|s| s.state.viewer.wire.contains(&file("part.stl").to_string_lossy().to_string())), "the toggle is on");
    assert!(toolbar_words(&mut h).iter().any(|w| w == strings::t("file.solid")), "the control now offers to go back to solid");

    h.click("file-app-blob.bin");
    assert_eq!(h.read(|s| s.state.active_of("harbor")), CentreTab::File { repo: "app".into(), path: "blob.bin".into() }, "a file of no viewer kind opens the file tab");
    assert!(h.mark_bounds("viewer-page").is_none(), "and no viewer with it");
    assert!(h.bounds_or_none("file-open-harbor:app:blob.bin").is_some(), "the file tab draws the card (ticket ①):\n{}", h.text_snapshot());
    let words = h.texts();
    assert!(words.iter().any(|w| w == strings::t("rail.unreadable")), "the card says the file cannot be shown: {words:?}");
    assert!(words.iter().any(|w| w == strings::t("file.open")) && words.iter().any(|w| w == strings::t("file.reveal")), "the card offers the default app and Finder: {words:?}");
    let before = h.effects().len();
    h.click("file-open-harbor:app:blob.bin");
    assert!(h.effects()[before..].contains(&Effect::OpenExternal(Open::Path(file("blob.bin")))), "Open hands the file to the default app: {:?}", h.effects());
    let before = h.effects().len();
    h.click("file-reveal-harbor:app:blob.bin");
    assert!(h.effects()[before..].contains(&Effect::OpenExternal(Open::Reveal(file("blob.bin")))), "Reveal hands it to Finder: {:?}", h.effects());
    h.click("file-copy-path-harbor:app:blob.bin");
    assert_eq!(h.clipboard_text(), Some(file("blob.bin").to_string_lossy().to_string()), "Copy path puts the path on the clipboard");

    h.click("file-app-README.txt");
    assert_eq!(h.read(|s| s.state.active_of("harbor")), CentreTab::File { repo: "app".into(), path: "README.txt".into() }, "plain text stays in the text preview");
    assert!(h.has_text("A file at the root of the application repository."), "its text is shown:\n{}", h.text_snapshot());

    let _ = std::fs::remove_dir_all(&workspace);
}

#[gpui::test]
fn the_viewer_toolbar_drives_the_pages_and_the_actions_name_the_file(cx: &mut TestAppContext) {
    let workspace = workspace_with_every_kind("pager");
    let file = |name: &str| workspace.join("app").join(name).to_string_lossy().to_string();
    let mut h = Harness::open(cx, "viewer-pager", W, H);
    h.dispatch(Msg::OpenViewer { project: "harbor".into(), path: workspace.join("app").join("paper.pdf") });
    assert_eq!(active_viewer(&mut h), file("paper.pdf"), "the entry point a chat card shares opens the tab for a file by its path");
    assert_eq!(h.texts_within("viewer-page-no"), vec![strings::t("rail.loading").to_owned()], "until the page says how many pages it has");
    assert!(h.mark_bounds("viewer-page").unwrap().size.height > px(300.), "the page fills the pane under the toolbar: {:?}", h.mark_bounds("viewer-page"));

    h.dispatch(Msg::ViewerReady { path: file("paper.pdf"), pages: 3, page: 0 });
    assert_eq!(h.texts_within("viewer-page-no"), vec![strings::tf("file.page", &[("n", "1"), ("of", "3")])], "the pager counts the pages the page reported");
    let before = h.effects().len();
    h.click("viewer-prev");
    assert!(!h.effects()[before..].iter().any(|e| matches!(e, Effect::ViewerGo { .. })), "before the first page there is nowhere to go: {:?}", h.effects());
    let before = h.effects().len();
    h.click("viewer-next");
    assert!(h.effects()[before..].contains(&Effect::ViewerGo { path: file("paper.pdf"), page: 1 }), "Next asks the page for the next page: {:?}", h.effects());
    assert_eq!(h.texts_within("viewer-page-no"), vec![strings::tf("file.page", &[("n", "2"), ("of", "3")])], "the pager follows the window's count");
    h.dispatch(Msg::ViewerPage { path: file("paper.pdf"), page: 3 });
    assert_eq!(h.texts_within("viewer-page-no"), vec![strings::tf("file.page", &[("n", "3"), ("of", "3")])], "what the page reports is kept within its pages");
    let before = h.effects().len();
    h.click("viewer-next");
    assert!(!h.effects()[before..].iter().any(|e| matches!(e, Effect::ViewerGo { .. })), "past the last page there is nowhere to go: {:?}", h.effects());

    let before = h.effects().len();
    h.click("viewer-open");
    assert!(h.effects()[before..].contains(&Effect::OpenExternal(Open::Path(workspace.join("app").join("paper.pdf")))), "Open hands the file to the default app: {:?}", h.effects());
    let before = h.effects().len();
    h.click("viewer-reveal");
    assert!(h.effects()[before..].contains(&Effect::OpenExternal(Open::Reveal(workspace.join("app").join("paper.pdf")))), "Reveal hands it to Finder: {:?}", h.effects());
    h.click("viewer-copy-path");
    assert_eq!(h.clipboard_text(), Some(file("paper.pdf")), "Copy path puts the path on the clipboard");
    assert!(toolbar_words(&mut h).iter().any(|w| w == strings::t("file.close")), "the toolbar offers Close: {:?}", toolbar_words(&mut h));
    let (bar, close) = (h.bounds("viewer-toolbar"), h.bounds("viewer-close"));
    assert!(close.right() <= bar.right() && close.bottom() <= bar.bottom(), "Close is drawn within the toolbar, whatever the pane's width: {bar:?} {close:?}");

    h.dispatch(Msg::ViewerFailed { path: file("paper.pdf"), why: "not a pdf".to_owned() });
    assert!(h.mark_bounds("viewer-page").is_none(), "a page that cannot show the file gives way to the card:\n{}", h.text_snapshot());
    assert!(h.has_text(strings::t("file.not_shown")) && h.has_text("not a pdf"), "the card says why:\n{}", h.text_snapshot());
    assert!(toolbar_words(&mut h).iter().any(|w| w == strings::t("file.open")), "and the toolbar still offers the file to the default app");
    assert!(h.read(|s| s.state.viewer.pages.is_empty()), "with no pages to turn");

    h.dispatch(Msg::ViewerReset { path: file("paper.pdf") });
    h.click("viewer-close");
    assert!(matches!(h.read(|s| s.state.active_of("harbor")), CentreTab::Chat), "the toolbar's Close closes the tab and leaves the viewer");
    assert!(h.mark_bounds("viewer-page").is_none(), "and nothing of it stays on screen");
    let _ = std::fs::remove_dir_all(&workspace);
}

fn send_turn(h: &mut Harness, key: &str, files: &[sandbar_ui::sent::SentFile]) {
    let summary = format!("Sent to the chat: {}.", files.iter().map(|f| format!("{} ({})", f.name, f.media_type)).collect::<Vec<_>>().join("; "));
    h.send(Msg::TurnStarted(key.into()));
    h.send(Msg::ChatEvent(key.into(), sandbar_ui::model::StreamEvent::Tool { phase: "end".into(), name: "send".into(), summary: summary.into(), description: None, arguments: None }));
    for file in files {
        h.send(Msg::ChatEvent(key.into(), sandbar_ui::model::StreamEvent::Attachment(file.clone())));
    }
    h.send(Msg::ChatEvent(key.into(), sandbar_ui::model::StreamEvent::Text("Here it is.".into())));
    h.send(Msg::ChatEvent(key.into(), sandbar_ui::model::StreamEvent::Done(json!({"status": "done", "usage": {"input": 10, "output": 5, "cached": 0}}))));
    h.pump();
}

fn opens_the_viewer(h: &mut Harness, id: &str, path: &str, kind: sandbar_ui::viewer::Kind) {
    seat_in_chat(h, &format!("file-view-{id}"));
    h.click(&format!("file-view-{id}"));
    assert!(matches!(h.read(|s| s.state.active_of("harbor")), CentreTab::Viewer { path: open } if open == path), "{id}: the card's name opens the viewer for the stored copy; active {:?}", h.read(|s| s.state.active_of("harbor").key()));
    let frame = sandbar_ui::ui::live::viewer_last().unwrap_or_else(|| panic!("the window asked for the page of {id}"));
    assert_eq!((frame.target.path.clone(), frame.target.kind), (std::path::PathBuf::from(path), kind), "the page is asked for the file and its kind");
    assert!(h.texts_within("viewer-toolbar").iter().any(|w| *w == kind.word()), "the toolbar names the kind: {:?}", h.texts_within("viewer-toolbar"));
    h.click("viewer-close");
    assert!(matches!(h.read(|s| s.state.active_of("harbor")), CentreTab::Chat), "and the toolbar's Close comes back to the chat");
    h.pump();
}

#[gpui::test]
fn a_chat_card_opens_the_viewer_by_its_kind(cx: &mut TestAppContext) {
    let mut h = open_orca(cx, "viewer-card", W, H);
    h.fake.set_sent_files("s-orca", vec![sent_row("att-1", "render.png", "image/png", 11_706, "the render", "/data/attachments/att-1.png", Some(orca_base64()))]);
    let key = "s-orca";
    send_turn(&mut h, key, &[
        sent("att-1", "render.png", "image/png", 11_706, "the render", "/data/attachments/att-1.png"),
        sent("att-2", "Widget.3mf", "model/3mf", 2048, "the lid, as asked", "/data/attachments/att-2.3mf"),
    ]);
    wait_until(&mut h, "the picture is decoded at the height it is drawn", |h| picture_held(h, key, "att-1", sandbar_ui::pictures::BUBBLE_HEIGHT));
    seat_in_chat(&mut h, "sent-picture-att-1");
    h.click("sent-picture-att-1");
    assert!(h.read(|s| matches!(&s.state.sheet, Some(Sheet::Picture { .. }))), "a picture is ①'s tile: it opens the picture view, not the viewer");
    h.click("sheet-close");
    opens_the_viewer(&mut h, "att-2", "/data/attachments/att-2.3mf", sandbar_ui::viewer::Kind::Model(sandbar_ui::viewer::Model::ThreeMf));

    send_turn(&mut h, key, &[sent("att-3", "paper.pdf", "application/pdf", 7000, "the paper", "/data/attachments/att-3.pdf")]);
    opens_the_viewer(&mut h, "att-3", "/data/attachments/att-3.pdf", sandbar_ui::viewer::Kind::Pdf);

    send_turn(&mut h, key, &[sent("att-5", "rows.csv", "text/csv", 5000, "the table", "/data/attachments/att-5.csv")]);
    opens_the_viewer(&mut h, "att-5", "/data/attachments/att-5.csv", sandbar_ui::viewer::Kind::Csv);

    send_turn(&mut h, key, &[sent("att-4", "blob.bin", "application/octet-stream", 8, "the rest", "/data/attachments/att-4.bin")]);
    seat_in_chat(&mut h, "file-open-att-4");
    assert!(h.bounds_or_none("file-view-att-4").is_none(), "a kind without a viewer keeps its card, and its name is no click");
    assert!(h.bounds_or_none("file-card-att-4").is_some(), "the card is there");
    h.click("file-open-att-4");
    assert!(h.effects().contains(&Effect::OpenExternal(Open::Path("/data/attachments/att-4.bin".into()))), "and its Open hands the file to the default app: {:?}", h.effects());
}

#[gpui::test]
fn a_sheet_covers_the_viewer_and_the_tab_strip_and_the_rail_reopen_it(cx: &mut TestAppContext) {
    let workspace = workspace_with_every_kind("cover");
    let file = |name: &str| workspace.join("app").join(name);
    let mut h = Harness::open(cx, "viewer-cover", W, H);
    files_tab_with_every_kind(&mut h, &workspace);
    h.click("file-app-part.stl");
    assert!(!sandbar_ui::ui::live::viewer_last().unwrap().covered, "nothing covers the page at first");

    h.dispatch(Msg::OpenSheet(Sheet::NewTask { title: String::new(), desc: String::new(), workflow: Some("quickdev".into()), error: None }));
    assert!(sandbar_ui::ui::live::viewer_last().unwrap().covered, "a sheet is GPUI's content: the page is told it is covered");
    h.dispatch(Msg::CloseSheet);
    assert!(!sandbar_ui::ui::live::viewer_last().unwrap().covered, "and back once the sheet is gone");

    h.click(&format!("ctab-viewer:{}", file("part.stl").display()));
    assert!(matches!(h.read(|s| s.state.active_of("harbor")), CentreTab::Viewer { .. }), "the tab strip's tab opens the viewer again by its key");
    h.click("file-app-README.txt");
    assert!(matches!(h.read(|s| s.state.active_of("harbor")), CentreTab::File { .. }), "the text preview replaces it");
    let _ = std::fs::remove_dir_all(&workspace);
}

#[gpui::test]
fn a_markdown_card_opens_the_native_reader_and_only_external_open_leaves(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().join(format!("sandbar-md-reader-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let md_text = "# Harbor heading\n\nReadable paragraph body.\n\n```rust\nlet answer = 42;\n```\n";
    let md_path = dir.join("notes.md");
    std::fs::write(&md_path, md_text).unwrap();
    let md = md_path.to_string_lossy().into_owned();
    let mk_path = dir.join("guide.MARKDOWN");
    std::fs::write(&mk_path, "# Second guide\n").unwrap();
    let mk = mk_path.to_string_lossy().into_owned();
    let zip_path = dir.join("bundle.zip");
    std::fs::write(&zip_path, b"PK\x03\x04").unwrap();
    let zip = zip_path.to_string_lossy().into_owned();
    let pdf_path = dir.join("paper.pdf");
    std::fs::write(&pdf_path, b"%PDF-1.4\n").unwrap();
    let pdf = pdf_path.to_string_lossy().into_owned();

    let mut h = open_orca(cx, "md-card-reader", W, H);
    send_turn(&mut h, "s-orca", &[
        sent("md-1", "notes.md", "text/markdown", md_text.len() as u64, "notes", &md),
        sent("mk-2", "guide.MARKDOWN", "text/markdown", 18, "guide", &mk),
        sent("zip-1", "bundle.zip", "application/zip", 4, "archive", &zip),
        sent("pdf-1", "paper.pdf", "application/pdf", 9, "paper", &pdf),
    ]);

    seat_in_chat(&mut h, "file-open-md-1");
    assert!(h.bounds_or_none("file-view-md-1").is_some(), "an md card's title is clickable");
    h.click("file-open-md-1");
    assert_eq!(h.read(|s| s.state.active_of("harbor")), CentreTab::Viewer { path: md.clone() }, "Open on an md card opens the internal viewer tab");
    assert!(h.bounds_or_none("md-view-page").is_some(), "the markdown page is shown");
    assert!(h.texts_within("md-view-body").iter().any(|w| w == "Harbor heading"), "the markdown heading renders: {:?}", h.texts_within("md-view-body"));
    assert!(h.texts_within("md-view-body").iter().any(|w| w == "Readable paragraph body."), "the paragraph renders");
    assert!(!h.effects().contains(&Effect::OpenExternal(Open::Path(md.clone().into()))), "opening internally never hands the file to an external app");
    assert!(toolbar_words(&mut h).iter().any(|w| w == strings::t("file.open_external")), "the toolbar labels external open explicitly: {:?}", toolbar_words(&mut h));

    h.click("md-view-copy-path");
    assert_eq!(h.clipboard_text(), Some(md.clone()), "Copy path copies the markdown path");
    h.click("md-view-copy");
    assert_eq!(h.clipboard_text().as_deref(), Some(md_text), "Copy without a selection copies the document text");

    h.dispatch(Msg::OpenViewer { project: "harbor".into(), path: md.clone().into() });
    h.pump();
    assert_eq!(h.read(|s| s.state.tabs_of("harbor").iter().filter(|t| matches!(t, CentreTab::Viewer { path } if path.as_str() == md)).count()), 1, "re-opening the same path keeps one tab");
    h.click("md-view-open-external");
    assert!(h.effects().contains(&Effect::OpenExternal(Open::Path(md.clone().into()))), "the explicit Open externally button hands the file to the OS: {:?}", h.effects());
    assert!(h.bounds_or_none("md-view-page").is_some(), "and the reader stays open");

    h.click("viewer-close");
    assert!(matches!(h.read(|s| s.state.active_of("harbor")), CentreTab::Chat), "Close returns to chat");
    seat_in_chat(&mut h, "file-view-md-1");
    h.click("file-view-md-1");
    assert_eq!(active_viewer(&mut h), md, "the card title opens the same reader");
    assert!(h.bounds_or_none("md-view-page").is_some());
    h.click("viewer-close");

    seat_in_chat(&mut h, "file-view-mk-2");
    assert!(h.bounds_or_none("file-view-mk-2").is_some(), "an uppercase .markdown card has an internal view");
    h.click("file-open-mk-2");
    assert_eq!(active_viewer(&mut h), mk);
    assert!(h.texts_within("md-view-body").iter().any(|w| w == "Second guide"), "uppercase extension renders markdown");
    h.click("viewer-close");

    seat_in_chat(&mut h, "file-open-pdf-1");
    h.click("file-open-pdf-1");
    assert_eq!(active_viewer(&mut h), pdf, "Open on a PDF card opens the internal viewer, matching its title");
    assert!(h.bounds_or_none("viewer-open").is_some(), "the PDF viewer toolbar still offers its open-in-default-app control");
    h.click("viewer-close");

    seat_in_chat(&mut h, "file-open-zip-1");
    assert!(h.bounds_or_none("file-view-zip-1").is_none(), "a zip card has no internal view");
    h.click("file-open-zip-1");
    assert_eq!(h.read(|s| s.state.active_of("harbor")), CentreTab::Chat, "Open on a zip card stays on chat and goes to the OS");
    assert!(h.effects().contains(&Effect::OpenExternal(Open::Path(zip.clone().into()))), "zip Open falls back to external open: {:?}", h.effects());

    let _ = std::fs::remove_dir_all(&dir);
}
