fn open_remove_sheet(h: &mut Harness, project: &str) {
    h.right_click(&format!("ptab-{project}"));
    h.click("tab-menu-remove");
    assert!(h.has_text("Remove project?"), "the confirmation sheet is open:\n{}", h.text_snapshot());
}

#[gpui::test]
fn the_remove_project_sheet_cancels_without_calling_the_api(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "remove-cancel", W, H);
    open_remove_sheet(&mut h, "harbor");
    assert!(h.has_text("Project: harbor"), "the sheet names the project:\n{}", h.text_snapshot());
    assert!(h.has_text("Make the divider drag land"), "the sheet names its waiting task:\n{}", h.text_snapshot());
    assert!(h.has_text("Sort the rail"), "and its running one:\n{}", h.text_snapshot());
    assert!(h.has_text("also close its open tasks without history"), "the force box is there:\n{}", h.text_snapshot());

    h.click("sheet-cancel");

    assert!(!h.fake.requests().iter().any(|r| r.starts_with("DELETE ")), "Cancel called no delete: {:?}", h.fake.requests());
    assert!(!h.has_text("Remove project?"), "the sheet closed:\n{}", h.text_snapshot());
}

#[gpui::test]
fn the_remove_project_call_carries_force_only_when_the_checkbox_is_ticked(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "remove-force", W, H);
    open_remove_sheet(&mut h, "harbor");

    h.click("sheet-ok");
    let deletes = |h: &mut Harness| h.fake.requests().into_iter().filter(|r| r.starts_with("DELETE /v1/projects/harbor")).collect::<Vec<_>>();
    assert_eq!(deletes(&mut h), vec!["DELETE /v1/projects/harbor"], "the first call carries no force");
    assert!(h.has_text("open task(s)"), "the refusal is shown in the sheet:\n{}", h.text_snapshot());

    h.click("remove-force");
    h.click("sheet-ok");
    assert_eq!(deletes(&mut h), vec!["DELETE /v1/projects/harbor", "DELETE /v1/projects/harbor?force=true"], "force goes only on the ticked call");
    assert!(!h.has_text("Remove project?"), "the sheet closed after the removal:\n{}", h.text_snapshot());
    let texts = h.texts();
    assert!(!texts.iter().any(|t| t == "harbor"), "the removed project's tab went: {texts:?}");
    assert_eq!(h.read(|s| s.state.selected_id()).as_deref(), Some("driftwood"), "the neighbour is selected");
}

#[gpui::test]
fn a_folder_on_the_way_to_a_change_is_tinted_and_one_without_is_not(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "files-tint", W, H);
    h.dispatch(Msg::ShowRail(RailTab::Files));

    let (warn, text) = h.read(|s| (s.theme.warn, s.theme.text));
    let painted = h.painted();
    let src = painted.iter().find(|p| p.text == "src").unwrap_or_else(|| panic!("the src folder is drawn:\n{}", h.text_snapshot()));
    let docs = painted.iter().find(|p| p.text == "docs").unwrap_or_else(|| panic!("the docs folder is drawn:\n{}", h.text_snapshot()));

    assert_eq!(src.colour, Some(warn), "a folder on the path to the changed file is tinted amber");
    assert_eq!(docs.colour, Some(text), "a folder with no change under it keeps the plain text colour");
}

#[gpui::test]
fn the_changed_only_toggle_hides_the_unchanged_files(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "files-changed-only", W, H);
    h.dispatch(Msg::ShowRail(RailTab::Files));

    let texts = h.texts();
    assert!(texts.iter().any(|t| t == "README.txt"), "the whole tree first, unchanged file: {texts:?}");
    assert!(texts.iter().any(|t| t == "docs"), "…and the folder without a change: {texts:?}");

    h.click("changed-only");

    let texts = h.texts();
    assert!(h.read(|s| s.state.files_changed_only), "the toggle is on");
    assert!(!texts.iter().any(|t| t == "README.txt"), "the unchanged file is hidden: {texts:?}");
    assert!(!texts.iter().any(|t| t == "docs"), "the folder without a change is hidden: {texts:?}");
    assert!(texts.iter().any(|t| t == "src"), "the folder on the way to the change stays: {texts:?}");
    assert!(texts.iter().any(|t| t == "rail.rs"), "and the changed file is listed under it: {texts:?}");
    assert!(!texts.iter().any(|t| t == "lib.rs"), "the unchanged file beside it is hidden: {texts:?}");
}

#[gpui::test]
fn the_repository_header_reads_the_name_and_the_branch(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "files-header", W, H);
    h.dispatch(Msg::ShowRail(RailTab::Files));

    let head = h.bounds("repo-app");
    let painted = h.painted();
    let name = painted.iter().find(|p| p.text == "app").unwrap_or_else(|| panic!("the repository name is drawn:\n{}", h.text_snapshot()));
    let branch = painted.iter().find(|p| p.text == "feature/rail").unwrap_or_else(|| panic!("the branch is drawn:\n{}", h.text_snapshot()));

    assert!(name.bounds.is_contained_within(&head), "the name is in the header row: name {:?} header {head:?}", name.bounds);
    assert!(branch.bounds.is_contained_within(&head), "so is the branch: branch {:?} header {head:?}", branch.bounds);
    assert!(name.bounds.right() < branch.bounds.left(), "the branch follows the name: name {:?} branch {:?}", name.bounds, branch.bounds);
}

#[gpui::test]
fn clicking_the_repository_badge_switches_the_tree_to_changed_only(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "files-badge", W, H);
    h.dispatch(Msg::ShowRail(RailTab::Files));

    assert!(!h.read(|s| s.state.files_changed_only), "the tree starts on every file");
    assert!(h.has_text("README.txt"), "the unchanged file is on screen");

    h.click("badge-app");

    assert!(h.read(|s| s.state.files_changed_only), "a click on the badge turned Changed only on");
    assert!(!h.has_text("README.txt"), "the unchanged file is gone behind the badge's count");
    assert!(h.has_text("rail.rs"), "the changed file is what the badge led to");
}

#[gpui::test]
fn the_task_view_says_in_amber_what_its_declaration_names_that_this_control_plane_does_not_know(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-warnings", W, H);
    let sentence = "verification no-comments: not known to this control plane (0.3.17); needs a newer release";
    h.fake.push_task(json!({
        "id": "t-newer", "project": "harbor", "title": "A task whose checks name a newer built-in", "desc": "The change the agent made.",
        "state": "closed", "close_state": "completed", "workflow": "quickdev", "created_by": "host",
        "created_at": "2026-12-05T09:00:00Z", "modified_at": "2026-12-05T10:00:00Z",
        "approval": {"required": true, "waiting": false, "decision": "approve", "changes": [], "verifications": [
            {"id": "control-tests", "repo": "app", "status": "green"},
            {"id": "no-comments", "repo": "app", "status": "not-run", "reason": "not run: unknown to this control plane"}
        ]},
        "warnings": [sentence],
    }));
    open_task_tab(&mut h, "t-newer");
    let warn = h.read(|s| s.theme.warn);
    let painted = h.painted();
    let line = painted.iter().find(|p| p.text.contains("needs a newer release")).unwrap_or_else(|| panic!("the sentence is on the task's view:\n{}", h.text_snapshot()));
    assert_eq!(line.colour, Some(warn), "amber: the task landed, and the person reads why a check did not run");
    assert!(line.bounds.bottom() <= h.bounds("task-tab-checks").top(), "above the tab bar, so every pane keeps it: {:?} {:?}", line.bounds, h.bounds("task-tab-checks"));
    h.click("task-tab-checks");
    assert_only_pane(&mut h, TaskPane::Checks);
    assert_eq!(h.painted().into_iter().find(|p| p.text.contains("needs a newer release")).and_then(|p| p.colour), Some(warn), "the Checks pane keeps the line");
    assert_eq!(h.painted().into_iter().find(|p| p.text.trim() == strings::t("step.not_run")).and_then(|p| p.colour), Some(warn), "the item itself is amber, never red");
    assert!(h.bounds_or_none("task-needs-checks").is_none(), "a not-run item is not the red checks card");

    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-waiting".into())));
    h.pump();
    assert!(!h.has_text("needs a newer release"), "a task with nothing to say draws no line:\n{}", h.text_snapshot());
}
