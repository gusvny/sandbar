const SEVEN_CHECKS: [&str; 7] = ["control-tests", "ui-events", "gateway-tests", "no-secrets", "no-comments", "frontmatter", "docs-tests"];

fn task_of_rounds(h: &mut Harness, id: &str, rounds: &[(i64, &str)]) {
    let mut verifications = Vec::new();
    let mut activities = Vec::new();
    let mut next = 1;
    for (round, status) in rounds {
        activities.push(json!({"id": next, "task_id": id, "kind": "agent", "round": round, "started_at": "2026-12-11T10:00:00Z", "status": "done", "attempt": 1}));
        next += 1;
        for name in SEVEN_CHECKS {
            verifications.push(json!({"id": name, "repo": "sandbar", "round": round, "status": status}));
            activities.push(json!({"id": next, "task_id": id, "kind": format!("verify:{name}"), "round": round, "started_at": "2026-12-11T10:01:00Z", "status": status, "elapsed_s": 12.0, "attempt": 1, "result": {"repo": "sandbar"}}));
            next += 1;
        }
    }
    h.fake.push_task(json!({
        "id": id, "project": "harbor", "title": "The checks of three rounds", "desc": "The change the checks judged.",
        "state": "closed", "close_state": "failed", "workflow": "quickdev", "created_by": "host",
        "created_at": "2026-12-11T10:00:00Z", "modified_at": "2026-12-11T11:00:00Z",
        "reason": "a red check: no-secrets failed",
        "approval": {"required": true, "waiting": false, "changes": [], "verifications": verifications}
    }));
    h.fake.set_activities(id, json!(activities));
}

#[gpui::test]
fn a_task_of_three_rounds_shows_seven_rows_and_folds_two_earlier_rounds(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-check-rounds", W, H);
    task_of_rounds(&mut h, "t-rounds", &[(1, "red"), (2, "red"), (3, "red")]);
    task_of_rounds(&mut h, "t-one-round", &[(1, "red")]);
    h.tick();
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-rounds".into())));
    h.pump();
    assert_only_pane(&mut h, TaskPane::Checks);

    let pane = h.bounds("task-pane-checks");
    for name in SEVEN_CHECKS {
        let row = h.bounds(&format!("task-check-{name}"));
        assert!(row.top() >= pane.top() - px(1.) && row.bottom() <= pane.bottom() + px(1.), "the latest round's {name} is a row of the pane: {row:?} pane {pane:?}");
    }
    let texts = texts_in(&mut h, pane);
    assert_eq!(texts.iter().filter(|t| SEVEN_CHECKS.contains(&t.as_str())).count(), 7, "seven rows at the top level, and nothing of the earlier rounds: {texts:?}");
    assert!(texts.iter().any(|t| t == "3 rounds"), "the pane says how many rounds ran: {texts:?}");
    let fold_words = texts_at(&mut h, "task-checks-earlier");
    assert!(fold_words.iter().any(|t| t == "Earlier rounds · 2"), "the fold names the two earlier rounds: {fold_words:?}");
    assert!(h.bounds_or_none("task-check-round-1-control-tests").is_none(), "the fold is closed by default:\n{}", h.text_snapshot());
    assert_eq!(tab_value(&mut h, TaskPane::Checks).join(" "), "0/7 · 3 rounds", "the tab says how many rounds ran");

    let card = texts_at(&mut h, "task-needs-checks");
    assert!(card.iter().any(|t| t == "7 declared"), "the declared count is the latest round's seven checks: {card:?}");
    assert_eq!(card.iter().filter(|t| SEVEN_CHECKS.contains(&t.as_str())).count(), 7, "and the card lists those seven, not every row the task wrote: {card:?}");

    h.click("task-checks-earlier");
    for round in [1, 2] {
        for name in SEVEN_CHECKS {
            assert!(h.bounds_or_none(&format!("task-check-round-{round}-{name}")).is_some(), "round {round}'s {name} is drawn when the fold is open:\n{}", h.text_snapshot());
        }
        assert!(h.has_text(&format!("Round {round}")), "round {round} is named:\n{}", h.text_snapshot());
    }

    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-one-round".into())));
    h.pump();
    h.click("task-tab-checks");
    assert_only_pane(&mut h, TaskPane::Checks);
    assert!(!h.has_text("Earlier rounds"), "a task of one round has no fold:\n{}", h.text_snapshot());
    let one_pane = h.bounds("task-pane-checks");
    let one = texts_in(&mut h, one_pane);
    assert!(!one.iter().any(|t| t == "1 round"), "…and says nothing of rounds: {one:?}");
    assert_eq!(tab_value(&mut h, TaskPane::Checks).join(" "), "0/7", "nor does its tab");
}

#[gpui::test]
fn the_checks_pane_says_where_each_check_ran_on_the_host_or_in_the_container(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-checks-runtime", W, H);
    h.fake.push_task(json!({
        "id": "t-runtime", "project": "harbor", "title": "A task whose checks ran in two places", "desc": "The change the agent made.",
        "state": "closed", "close_state": "completed", "workflow": "quickdev", "created_by": "host",
        "created_at": "2026-12-11T09:00:00Z", "modified_at": "2026-12-11T10:00:00Z",
        "approval": {"required": true, "waiting": false, "decision": "approve", "changes": [], "verifications": [
            {"id": "control-tests", "repo": "sandbar", "status": "green", "runtime": "host", "sandbox": {"profile": "/runs/t-runtime/run/state/verify-control-tests-control/sandbox.sb", "permission": "workspace-write", "launcher": "/usr/bin/sandbox-exec"}},
            {"id": "gateway-tests", "repo": "sandbar-gateway", "status": "green", "runtime": "container", "sandbox": null},
            {"id": "no-secrets", "repo": "sandbar", "status": "green"},
            {"id": "lint", "repo": "sandbar", "status": "not-run", "runtime": "host", "sandbox": null, "reason": "not run: /usr/bin/sandbox-exec is not available on this host"}
        ]},
    }));
    open_task_tab(&mut h, "t-runtime");
    h.click("task-tab-checks");
    assert_only_pane(&mut h, TaskPane::Checks);
    let pane = h.bounds("task-pane-checks");
    let host = text_in(&mut h, pane, strings::t("task.check.ran_host_sandbox")).unwrap_or_else(|| panic!("the host run says it ran on the host in a sandbox profile:\n{}", h.text_snapshot()));
    let container = text_in(&mut h, pane, strings::t("task.check.ran_container")).unwrap_or_else(|| panic!("the declared container run says it ran in the container:\n{}", h.text_snapshot()));
    let control = text_in(&mut h, pane, "control-tests").expect("the host run has a row");
    let gateway = text_in(&mut h, pane, "gateway-tests").expect("the container run has a row");
    assert!(host.top() >= control.top() - px(1.) && host.bottom() <= control.bottom() + px(1.), "the words sit on the check's own row: {host:?} {control:?}");
    assert!(container.top() >= gateway.top() - px(1.) && container.bottom() <= gateway.bottom() + px(1.), "the words sit on the check's own row: {container:?} {gateway:?}");
    assert!(host.left() > control.left() && container.left() > gateway.left(), "where it ran follows the check's name: {host:?} {control:?} {container:?} {gateway:?}");
    assert_eq!(text_in(&mut h, pane, strings::t("task.check.ran_host")), None, "a check that could not run says nothing about where it ran");
    let rows = h.painted().into_iter().filter(|p| p.bounds.top() >= pane.top() - px(1.) && p.bounds.bottom() <= pane.bottom() + px(1.) && (p.text.trim() == "host · sandboxed" || p.text.trim() == "container")).count();
    assert_eq!(rows, 2, "exactly the two rows that ran carry the words:\n{}", h.text_snapshot());
}
