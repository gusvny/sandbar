#[gpui::test]
fn a_task_whose_last_row_is_a_verification_lists_its_worktrees_changes(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-verifying-changes", W, H);
    h.fake.push_task(json!({
        "id": "t-verifying", "project": "harbor", "title": "Checks are running", "desc": "A round that ended and a verification that runs on what it left.",
        "state": "verifying", "workflow": "quickdev", "created_by": "host",
        "created_at": "2026-01-02T10:00:00Z", "modified_at": "2026-01-02T10:10:00Z",
        "worktrees": [{"repo": "app", "branch": "task/t-verifying", "base_commit": "b0", "commit": "c1"}],
        "worktree": [{"repo": "app", "head": "c1", "additions": 4, "deletions": 1, "files": [
            {"path": "src/rail.rs", "status": "modified", "additions": 3, "deletions": 1},
            {"path": "src/live.rs", "status": "added", "additions": 1, "deletions": 0}
        ]}],
        "approval": {"required": true, "waiting": false, "changes": [], "verifications": [{"id": "control-tests", "status": ""}]}
    }));
    h.fake.set_activities("t-verifying", json!([
        {"id": 1, "task_id": "t-verifying", "kind": "agent", "round": 1, "started_at": "2026-01-02T10:00:00Z", "status": "done", "elapsed_s": 600.0, "attempt": 1},
        {"id": 2, "task_id": "t-verifying", "kind": "verify:control-tests", "round": 1, "started_at": "2026-01-02T10:10:00Z", "attempt": 1}
    ]));
    h.tick();
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-verifying".into())));
    h.pump();
    h.click("task-tab-changes");
    assert_only_pane(&mut h, TaskPane::Changes);
    assert!(h.read(|s| s.state.task("t-verifying").unwrap().live.is_none()), "a verification is not a round, so the view carries none");
    let head = h.texts();
    assert!(head.iter().any(|t| t == strings::t("task.changes_so_far")), "the worktree's changes are titled for what they are: {head:?}");
    assert!(head.iter().any(|t| t == "+4 −1 · 2 files"), "with the totals: {head:?}");
    for (path, letter, add, del) in [("src/rail.rs", "M", "+3", "−1"), ("src/live.rs", "A", "+1", "−0")] {
        let row = h.bounds(&format!("diff-file-app-{path}"));
        let texts = texts_in(&mut h, row);
        assert!(texts.iter().any(|t| t == path), "{path} is listed: {texts:?}");
        assert!(texts.iter().any(|t| t == letter), "{path} shows its status {letter}: {texts:?}");
        assert!(texts.iter().any(|t| t == add) && texts.iter().any(|t| t == del), "{path} shows its counts {add} {del}: {texts:?}");
    }
    assert!(!h.has_text(strings::t("task.no_changes")), "the pane is not empty:\n{}", h.text_snapshot());
    assert!(!h.has_text(strings::t("task.changes_moved_on")), "no candidate, so nothing to have moved on from:\n{}", h.text_snapshot());
}

#[gpui::test]
fn an_empty_changes_pane_names_its_reason(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-changes-empty-reason", W, H);
    let mut quiet_live = h.fake.running_live(40.0, &[]);
    quiet_live["step"] = json!({"number": 1, "phase": "thinking", "for_s": 8.0});
    h.fake.push_task(json!({
        "id": "t-quiet", "project": "harbor", "title": "Read first", "desc": "A round that is still reading.",
        "state": "running", "workflow": "quickdev", "created_by": "host",
        "created_at": "2026-01-02T10:00:00Z", "modified_at": "2026-01-02T10:00:00Z",
        "worktrees": [{"repo": "app", "branch": "task/t-quiet", "base_commit": "b0", "commit": null}],
        "worktree": [{"repo": "app", "head": "b0", "additions": 0, "deletions": 0, "files": []}],
        "approval": {"required": true, "waiting": false, "changes": [], "verifications": []},
        "live": quiet_live
    }));
    h.fake.push_task(json!({
        "id": "t-verifying", "project": "harbor", "title": "Checks are running", "desc": "A round that changed nothing and a verification that runs on what it left.",
        "state": "verifying", "workflow": "quickdev", "created_by": "host",
        "created_at": "2026-01-02T10:00:00Z", "modified_at": "2026-01-02T10:10:00Z",
        "worktrees": [{"repo": "app", "branch": "task/t-verifying", "base_commit": "b0", "commit": "b0"}],
        "worktree": [{"repo": "app", "head": "b0", "additions": 0, "deletions": 0, "files": []}],
        "approval": {"required": true, "waiting": false, "changes": [], "verifications": [{"id": "control-tests", "status": ""}]}
    }));
    h.fake.set_activities("t-verifying", json!([
        {"id": 1, "task_id": "t-verifying", "kind": "agent", "round": 1, "started_at": "2026-01-02T10:00:00Z", "status": "done", "elapsed_s": 600.0, "attempt": 1},
        {"id": 2, "task_id": "t-verifying", "kind": "verify:control-tests", "round": 1, "started_at": "2026-01-02T10:10:00Z", "attempt": 1}
    ]));
    h.tick();
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-quiet".into())));
    h.pump();
    h.click("task-tab-changes");
    let texts = h.texts();
    assert!(texts.iter().any(|t| t == strings::t("task.changes_round_not_yet")), "a round that has written nothing says so in words: {texts:?}");
    assert!(!texts.iter().any(|t| t == strings::t("task.changes_candidate_empty")), "and not the other reason: {texts:?}");
    assert!(h.bounds("task-changes").size.height < px(60.), "no empty panel either: {:?}", h.bounds("task-changes"));

    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-verifying".into())));
    h.pump();
    h.click("task-tab-changes");
    let texts = h.texts();
    assert!(texts.iter().any(|t| t == strings::t("task.changes_candidate_empty")), "a verification with nothing in the worktree names the candidate: {texts:?}");
    assert!(!texts.iter().any(|t| t == strings::t("task.changes_round_not_yet")), "and not the round's reason: {texts:?}");
    assert!(!texts.iter().any(|t| t == strings::t("task.no_changes")), "nor the sentence that says nothing about why: {texts:?}");
}

#[gpui::test]
fn a_file_a_round_writes_appears_in_the_changes_pane_on_the_windows_own_refresh(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-live-follows", W, H);
    let mut quiet_live = h.fake.running_live(40.0, &[]);
    quiet_live["step"] = json!({"number": 1, "phase": "thinking", "for_s": 8.0});
    h.fake.push_task(json!({
        "id": "t-follow", "project": "harbor", "title": "Follow the round", "desc": "A round whose first file lands while the pane is open.",
        "state": "running", "workflow": "quickdev", "created_by": "host",
        "created_at": "2026-01-02T10:00:00Z", "modified_at": "2026-01-02T10:00:00Z",
        "worktrees": [{"repo": "app", "branch": "task/t-follow", "base_commit": "b0", "commit": null}],
        "worktree": [{"repo": "app", "head": "b0", "additions": 0, "deletions": 0, "files": []}],
        "approval": {"required": true, "waiting": false, "changes": [], "verifications": []},
        "live": quiet_live
    }));
    h.tick();
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-follow".into())));
    h.pump();
    h.click("task-tab-changes");
    assert!(h.has_text(strings::t("task.changes_round_not_yet")), "the round has written nothing yet:\n{}", h.text_snapshot());

    h.fake.update_task("t-follow", |t| {
        let written = json!([{"repo": "app", "additions": 2, "deletions": 0, "files": [{"path": "src/new.rs", "status": "added", "additions": 2, "deletions": 0}]}]);
        t["live"]["files"] = written.clone();
        t["worktree"] = json!([{"repo": "app", "head": "b0", "additions": 2, "deletions": 0, "files": [{"path": "src/new.rs", "status": "added", "additions": 2, "deletions": 0}]}]);
    });
    h.tick();
    let row = h.bounds("diff-file-app-src/new.rs");
    let texts = texts_in(&mut h, row);
    assert!(texts.iter().any(|t| t == "src/new.rs"), "the file the round wrote is listed, with no click and no key: {texts:?}");
    assert!(texts.iter().any(|t| t == "A") && texts.iter().any(|t| t == "+2"), "with its status and its count: {texts:?}");
    assert!(!h.has_text(strings::t("task.changes_round_not_yet")), "and the pane no longer says nothing was written:\n{}", h.text_snapshot());
}

#[gpui::test]
fn a_candidate_the_worktree_moved_on_from_is_said_so(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-changes-moved-on", W, H);
    h.fake.push_task(json!({
        "id": "t-moved", "project": "harbor", "title": "A candidate and a worktree that moved on", "desc": "A round left work in the worktree on top of what the checks ran on.",
        "state": "awaiting_ruling", "workflow": "quickdev", "created_by": "host",
        "created_at": "2026-01-02T10:00:00Z", "modified_at": "2026-01-02T10:10:00Z",
        "worktrees": [{"repo": "app", "branch": "task/t-moved", "base_commit": "b0", "commit": "c1"}],
        "worktree": [{"repo": "app", "head": "c1", "additions": 5, "deletions": 0, "files": [{"path": "src/extra.rs", "status": "added", "additions": 5, "deletions": 0}]}],
        "checked_commits": {"app": "c1"},
        "approval": {"required": true, "waiting": true, "waiting_for": "round", "changes": [
            {"repo": "app", "branch": "task/t-moved", "base_commit": "b0", "commit": "c1", "additions": 2, "deletions": 0, "files": [{"path": "src/rail.rs", "additions": 2, "deletions": 0}]}
        ], "verifications": [{"id": "tests", "status": "green"}]}
    }));
    h.fake.push_task(json!({
        "id": "t-candidate", "project": "harbor", "title": "A candidate and a clean worktree", "desc": "A verification that runs on what the round committed.",
        "state": "verifying", "workflow": "quickdev", "created_by": "host",
        "created_at": "2026-01-02T10:00:00Z", "modified_at": "2026-01-02T10:10:00Z",
        "worktrees": [{"repo": "app", "branch": "task/t-candidate", "base_commit": "b0", "commit": "c1"}],
        "worktree": [{"repo": "app", "head": "c1", "additions": 0, "deletions": 0, "files": []}],
        "checked_commits": {"app": "c1"},
        "approval": {"required": true, "waiting": false, "changes": [
            {"repo": "app", "branch": "task/t-candidate", "base_commit": "b0", "commit": "c1", "additions": 2, "deletions": 0, "files": [{"path": "src/rail.rs", "additions": 2, "deletions": 0}]}
        ], "verifications": [{"id": "tests", "status": ""}]}
    }));
    h.fake.push_task(json!({
        "id": "t-committed", "project": "harbor", "title": "A candidate the worktree committed past", "desc": "The checks ran on c1; the worktree stands on c2, committed outside a round.",
        "state": "awaiting_ruling", "workflow": "quickdev", "created_by": "host",
        "created_at": "2026-01-02T10:00:00Z", "modified_at": "2026-01-02T10:10:00Z",
        "worktrees": [{"repo": "app", "branch": "task/t-committed", "base_commit": "b0", "commit": "c2"}],
        "worktree": [{"repo": "app", "head": "c2", "additions": 0, "deletions": 0, "files": []}],
        "checked_commits": {"app": "c1"},
        "approval": {"required": true, "waiting": true, "waiting_for": "approval", "changes": [
            {"repo": "app", "branch": "task/t-committed", "base_commit": "b0", "commit": "c2", "additions": 3, "deletions": 0, "files": [{"path": "src/rail.rs", "additions": 2, "deletions": 0}, {"path": "src/extra.rs", "additions": 1, "deletions": 0}]}
        ], "verifications": [{"id": "tests", "status": "green"}]}
    }));
    h.tick();
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-moved".into())));
    h.pump();
    assert_only_pane(&mut h, TaskPane::Changes);
    let texts = h.texts();
    assert!(texts.iter().any(|t| t == strings::t("task.changes_moved_on")), "the pane says the worktree moved on since the candidate was computed: {texts:?}");
    assert!(h.bounds_or_none("diff-file-app-src/extra.rs").is_some(), "the worktree's own file is listed:\n{}", h.text_snapshot());
    assert!(h.bounds_or_none("diff-file-app-src/rail.rs").is_none(), "and not the candidate's:\n{}", h.text_snapshot());

    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-candidate".into())));
    h.pump();
    h.click("task-tab-changes");
    let texts = h.texts();
    assert!(texts.iter().any(|t| t == strings::t("task.changes_candidate_note")), "a clean worktree shows the candidate as the candidate: {texts:?}");
    assert!(!texts.iter().any(|t| t == strings::t("task.changes_moved_on")), "the worktree stands on the commit the checks ran on: {texts:?}");
    assert!(h.bounds_or_none("diff-file-app-src/rail.rs").is_some(), "the candidate's file is listed:\n{}", h.text_snapshot());

    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-committed".into())));
    h.pump();
    h.click("task-tab-changes");
    let texts = h.texts();
    assert!(texts.iter().any(|t| t == strings::t("task.changes_candidate_note")), "the worktree is clean, so the candidate is listed: {texts:?}");
    assert!(texts.iter().any(|t| t == strings::t("task.changes_moved_on")), "and the pane says the worktree moved on since the checks ran on what it now lists past: {texts:?}");
    assert!(h.bounds_or_none("diff-file-app-src/extra.rs").is_some(), "the file committed after the checks is listed:\n{}", h.text_snapshot());
}
