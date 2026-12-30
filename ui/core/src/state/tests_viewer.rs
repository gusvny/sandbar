#[test]
fn a_page_saying_ready_again_is_told_the_wire_choice_the_toolbar_still_shows() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    let path = "/data/attachments/part.3mf";
    reduce(&mut s, Msg::OpenViewer { project: "p".into(), path: path.into() });
    assert!(reduce(&mut s, Msg::ViewerReady { path: path.into(), pages: 1, page: 0 }).is_empty(), "a page nobody wired is told nothing");
    assert_eq!(reduce(&mut s, Msg::ViewerWire { path: path.into(), on: true }), vec![Effect::ViewerWire { path: path.into(), on: true }]);
    s.open_tab("p", CentreTab::Chat);
    s.open_tab("p", CentreTab::Viewer { path: path.into() });
    assert_eq!(reduce(&mut s, Msg::ViewerReady { path: path.into(), pages: 1, page: 0 }), vec![Effect::ViewerWire { path: path.into(), on: true }], "the fresh page of the tab come back to is wired again, as the toolbar's Solid says");
    assert_eq!(reduce(&mut s, Msg::ViewerWire { path: path.into(), on: false }), vec![Effect::ViewerWire { path: path.into(), on: false }]);
    assert!(reduce(&mut s, Msg::ViewerReady { path: path.into(), pages: 1, page: 0 }).is_empty(), "a solid page is told nothing");
    reduce(&mut s, Msg::ViewerWire { path: path.into(), on: true });
    reduce(&mut s, Msg::CloseTab("p".into(), CentreTab::Viewer { path: path.into() }.key()));
    assert!(s.viewer.wire.is_empty(), "closing the tab forgets the choice");
    reduce(&mut s, Msg::OpenViewer { project: "p".into(), path: path.into() });
    assert!(reduce(&mut s, Msg::ViewerReady { path: path.into(), pages: 1, page: 0 }).is_empty(), "a closed tab's choice does not survive into the next open");
}

#[test]
fn a_table_page_says_how_many_rows_it_shows_and_the_tab_forgets_it_with_the_rest() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    let path = "/data/attachments/rows.csv";
    reduce(&mut s, Msg::OpenViewer { project: "p".into(), path: path.into() });
    assert!(s.viewer.rows.is_empty(), "nothing is said of the rows until the page has shown them");
    assert!(reduce(&mut s, Msg::ViewerRows { path: path.into(), shown: 500, total: 20_000 }).is_empty());
    assert_eq!(s.viewer.rows.get(path), Some(&ViewerRows { shown: 500, total: 20_000 }));
    assert_eq!(crate::strings::rows_line(500, 20_000).as_deref(), Some("first 500 rows of 20000"));
    assert_eq!(crate::strings::rows_line(2, 2), None, "a whole sheet has no line");
    reduce(&mut s, Msg::ViewerFailed { path: path.into(), why: "not a table".into() });
    assert!(s.viewer.rows.is_empty(), "a page that failed shows no rows");
    reduce(&mut s, Msg::ViewerRows { path: path.into(), shown: 500, total: 20_000 });
    reduce(&mut s, Msg::OpenViewer { project: "p".into(), path: path.into() });
    assert!(s.viewer.rows.is_empty(), "opening the file again starts a fresh page, with no rows said of it yet");
}

#[test]
fn a_markdown_viewer_tab_opens_once_roundtrips_and_closes() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    let path = "/data/attachments/notes.md";
    reduce(&mut s, Msg::OpenViewer { project: "p".into(), path: path.into() });
    reduce(&mut s, Msg::OpenViewer { project: "p".into(), path: path.into() });
    let tab = CentreTab::Viewer { path: path.into() };
    let tabs = s.tabs.get("p").expect("project tabs");
    assert_eq!(tabs.iter().filter(|t| **t == tab).count(), 1, "opening the same markdown path twice activates the one tab: {tabs:?}");
    assert_eq!(s.active_of("p"), tab);
    assert_eq!(tab.key(), format!("viewer:{path}"));
    assert_ne!(crate::strings::t("file.open_external"), crate::strings::MISSING, "file.open_external is in the table");
    assert_ne!(crate::strings::t("file.kind.markdown"), crate::strings::MISSING, "file.kind.markdown is in the table");
    reduce(&mut s, Msg::CloseTab("p".into(), tab.key()));
    assert!(s.tabs.get("p").map(|tabs| !tabs.contains(&tab)).unwrap_or(true), "closing removes the markdown viewer tab");
}
