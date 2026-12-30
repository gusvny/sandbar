#[gpui::test]
fn card_pr_chips_open_copy_more_and_detail_section(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "pr-chips-card", W, H);
    open_task_tab(&mut h, "t-waiting");
    let mut row = task_row("t-pr-card", "Deliver five pull requests", "awaiting_ruling", Some("nightwatch"));
    let prs = vec![
        json!({"repo": "app", "number": 201, "url": "https://github.com/acme/app/pull/201", "state": "OPEN", "ci_state": "FAILURE", "review_state": "APPROVED", "merge_state": "CLEAN"}),
        json!({"repo": "api", "number": 202, "url": "https://github.com/acme/api/pull/202", "state": "OPEN", "ci_state": "PENDING", "review_state": "", "merge_state": "CLEAN"}),
        json!({"repo": "web", "number": 203, "url": "https://github.com/acme/web/pull/203", "state": "OPEN", "ci_state": "SUCCESS", "review_state": "CHANGES_REQUESTED", "merge_state": "DIRTY"}),
        json!({"repo": "worker", "number": 204, "url": "https://github.com/acme/worker/pull/204", "state": "MERGED", "ci_state": "SUCCESS", "review_state": "APPROVED", "merge_state": "CLEAN"}),
        json!({"repo": "docs", "number": 205, "url": "https://github.com/acme/docs/pull/205", "state": "MERGED", "ci_state": "SUCCESS", "review_state": "", "merge_state": "CLEAN"}),
    ];
    row["prs"] = json!(prs);
    push_task(&mut h, row);
    h.draw();

    assert!(h.bounds_or_none("task-pr-chip-app").is_some(), "first PR chip drawn");
    assert!(h.bounds_or_none("task-pr-chip-api").is_some(), "second PR chip drawn");
    assert!(h.bounds_or_none("task-pr-chip-web").is_some(), "third PR chip drawn");
    assert!(h.bounds_or_none("task-pr-chip-worker").is_none(), "fourth PR hidden behind +N chip");
    assert!(h.bounds_or_none("task-pr-more").is_some(), "+N chip drawn");

    let app_open_effects_before = open_url_effects(&mut h, "https://github.com/acme/app/pull/201");
    h.click("task-pr-chip-api");
    assert_eq!(
        open_url_effects(&mut h, "https://github.com/acme/api/pull/202"),
        1,
        "clicking chip opens its GitHub PR URL"
    );
    assert_eq!(app_open_effects_before, 0);
    let active_after_chip = h.read(|s| format!("{:?}", s.state.active_of("harbor")));
    assert!(active_after_chip.contains("t-waiting"), "chip click must not bubble into opening card detail: {active_after_chip}");

    h.click("task-pr-copy-app");
    assert_eq!(h.clipboard_text().as_deref(), Some("https://github.com/acme/app/pull/201"), "copy button writes PR URL to clipboard");
    assert_eq!(open_url_effects(&mut h, "https://github.com/acme/app/pull/201"), 0, "copy click neither opens browser nor bubbles");
    let active_after_copy = h.read(|s| format!("{:?}", s.state.active_of("harbor")));
    assert!(active_after_copy.contains("t-waiting"), "copy click must not open card detail: {active_after_copy}");

    h.click("task-pr-more");
    let active_after_more = h.read(|s| format!("{:?}", s.state.active_of("harbor")));
    assert!(active_after_more.contains("t-pr-card"), "+N chip opens task detail: {active_after_more}");
    assert!(h.bounds_or_none("task-pr-section").is_some(), "detail Pull Requests section rendered");
    for repo in ["app", "api", "web", "worker", "docs"] {
        assert!(h.bounds_or_none(&format!("task-pr-open-{repo}")).is_some(), "detail lists PR button for {repo}");
        assert!(h.bounds_or_none(&format!("task-pr-detail-copy-{repo}")).is_some(), "detail lists copy button for {repo}");
    }
    let section_texts = h.texts_within("task-pr-section").join(" | ");
    assert!(section_texts.contains("PR #201") && section_texts.contains("PR #205"), "all 5 PRs listed in detail section: {section_texts}");
    assert!(section_texts.contains(strings::t("task.pr_merged")), "merged rows labelled as merged: {section_texts}");

    h.click("task-pr-detail-copy-web");
    assert_eq!(h.clipboard_text().as_deref(), Some("https://github.com/acme/web/pull/203"), "detail copy button copies URL");
    h.click("task-pr-open-worker");
    assert_eq!(open_url_effects(&mut h, "https://github.com/acme/worker/pull/204"), 1, "detail PR button opens URL");

    let mut h2 = Harness::open(cx, "pr-chips-none", W, H);
    open_task_tab(&mut h2, "t-running");
    h2.draw();
    assert!(h2.bounds_or_none("task-pr-section").is_none(), "task without PRs renders no Pull Requests section");
}

#[gpui::test]
fn pr_chips_merge_ticket_detail_block(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "pr-chips-merge", W, H);
    let mut mt = task_row("m-pr-merge", "Merge app and docs", "awaiting_ruling", Some("nightwatch"));
    mt["workflow"] = json!("merge");
    mt["prs"] = json!([
        {"repo": "app", "number": 31, "url": "https://github.com/acme/app/pull/31", "state": "MERGED", "ci_state": "SUCCESS", "review_state": "APPROVED", "merge_state": "CLEAN"},
        {"repo": "docs", "number": 32, "url": "https://github.com/acme/docs/pull/32", "state": "OPEN", "ci_state": "PENDING", "review_state": "APPROVED", "merge_state": "CLEAN"}
    ]);
    push_task(&mut h, mt);
    open_task_tab(&mut h, "m-pr-merge");
    h.draw();
    assert!(h.bounds_or_none("task-pr-section").is_some());
    assert!(h.bounds_or_none("task-pr-open-app").is_some());
    assert!(h.bounds_or_none("task-pr-open-docs").is_some());
    let texts = h.texts_within("task-pr-section").join(" | ");
    assert!(texts.contains(strings::t("task.pr_merged")) && texts.contains("PR #31") && texts.contains("PR #32"), "{texts}");
    h.click("task-pr-open-docs");
    assert_eq!(open_url_effects(&mut h, "https://github.com/acme/docs/pull/32"), 1);
}

fn open_url_effects(h: &mut Harness, url: &str) -> usize {
    h.effects().into_iter().filter(|e| matches!(e, Effect::OpenExternal(Open::Url(u)) if u == url)).count()
}
