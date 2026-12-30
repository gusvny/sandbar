fn secs(words: &str) -> f64 {
    let (mut total, mut number) = (0.0, 0.0);
    for token in words.split_whitespace() {
        match token.parse::<f64>() {
            Ok(n) => number = n,
            Err(_) => {
                total += match token {
                    "h" => number * 3600.0,
                    "m" => number * 60.0,
                    _ => number,
                };
                number = 0.0;
            }
        }
    }
    total
}

fn word_in(h: &mut Harness, area: Bounds<Pixels>, word: &str) -> Option<Hsla> {
    h.painted().into_iter().find(|p| p.text.trim() == word && p.bounds.top() >= area.top() - px(1.) && p.bounds.bottom() <= area.bottom() + px(1.)).and_then(|p| p.colour)
}

fn verifying_task(id: &str, state: &str, check: serde_json::Value) -> serde_json::Value {
    let mut task = task_row(id, "Keep the task page's states in one vocabulary", state, Some("nightwatch"));
    task["approval"] = json!({
        "required": true, "waiting": state == "awaiting_ruling", "waiting_for": "round",
        "changes": [], "verifications": [{"id": "control-tests", "repo": "sandbar", "status": check["status"]}]
    });
    task["review"] = json!({"rounds": 1, "blocking_now": 0, "findings": [], "notes": []});
    task
}

#[gpui::test]
fn a_review_in_flight_beside_the_suite_is_running_with_a_growing_time_and_the_tab_says_so(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-review-in-flight", W, H);
    let started = (chrono::Utc::now() - chrono::Duration::seconds(125)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let since = strings::clock(&started);
    let open = json!({"id": 2, "task_id": "t-verifying", "kind": "review", "round": 1, "started_at": started});
    let check = json!({"id": 3, "task_id": "t-verifying", "kind": "verify:control-tests", "round": 1, "started_at": started});
    let with_rows = |review: serde_json::Value, check: serde_json::Value| json!([
        {"id": 1, "task_id": "t-verifying", "kind": "agent", "round": 1, "started_at": started, "status": "done", "elapsed_s": 1500.0, "attempt": 1},
        review, check
    ]);
    h.fake.push_task(verifying_task("t-verifying", "verifying", check.clone()));
    h.fake.set_activities("t-verifying", with_rows(open.clone(), check.clone()));
    h.tick();
    open_task_tab(&mut h, "t-verifying");

    let tab = strings::tf("task.tab.steps_running_since", &[("step", strings::t("step.timeline.review")), ("time", since.as_str())]);
    assert_eq!(tab_value(&mut h, TaskPane::Steps).join(" "), tab, "the tab says the review runs, and since when");
    let warn = h.read(|s| s.theme.warn);
    assert_eq!(colour_of(&mut h, &tab), Some(warn), "a running step is amber on the tab");

    let band = h.bounds("task-verdict");
    let running = text_in(&mut h, band, "running").unwrap_or_else(|| panic!("the header's word is running:\n{}", h.text_snapshot()));
    let s0 = h.bounds("task-state-0");
    assert!(running.left() >= s0.left() - px(1.) && running.right() <= s0.right() + px(1.), "it is the first segment: {running:?} {s0:?}");
    let evidence = strings::tf("task.state.review_since", &[("time", since.as_str())]);
    let said = text_in(&mut h, band, evidence.as_str()).unwrap_or_else(|| panic!("the line says what runs, since when:\n{}", h.text_snapshot()));
    assert!(said.left() > running.right(), "the evidence follows the standing: {running:?} {said:?}");
    let needed = text_in(&mut h, band, strings::t("task.state.needed_nothing")).expect("the line ends with what is needed: nothing");
    assert!(needed.left() > said.right(), "what is needed comes last: {said:?} {needed:?}");
    assert_eq!(h.bounds("task-verdict").size.height, px(68.), "a task nothing is wrong with has the quiet band");

    assert_only_pane(&mut h, TaskPane::Steps);
    let pane = h.bounds("task-pane-steps");
    let mark = h.mark_bounds("timeline-current").unwrap_or_else(|| panic!("the current stage's dot is drawn:\n{}", h.text_snapshot()));
    let review = text_in(&mut h, pane, strings::t("step.timeline.review")).expect("Review is on the timeline");
    assert!(mark.right() <= review.left() + px(1.) && (mark.center().y - review.center().y).abs() <= px(3.), "the marker sits on Review, the step that runs: {mark:?} {review:?}");
    let accent = h.read(|s| s.theme.accent);
    let row = h.bounds("task-activity-review");
    let row_texts = texts_in(&mut h, row);
    let since_words = strings::tf("review.record.running_since", &[("time", since.as_str())]);
    assert!(row_texts.iter().any(|t| t == strings::t("step.review")), "the review's row names its step: {row_texts:?}");
    assert!(row_texts.iter().any(|t| t == &since_words) && !row_texts.iter().any(|t| t == "running"), "the review's row says running once, with since when: {row_texts:?}");
    assert_eq!(word_in(&mut h, row, &since_words), Some(accent), "the row's word is in the running colour, the accent");
    let before = row_texts.iter().find_map(|t| t.ends_with(" s").then(|| secs(t))).expect("the row counts its time");
    assert!(before >= 120.0, "its time counts on from the moment its row opened: {row_texts:?}");
    let checks = h.bounds("task-activity-verify");
    let check_texts = texts_in(&mut h, checks);
    assert!(check_texts.iter().any(|t| t == &since_words) && !check_texts.iter().any(|t| t == "running"), "the suite's item beside the review is drawn running too, said once: {check_texts:?}");
    assert_eq!(word_in(&mut h, checks, &since_words), Some(accent));

    h.advance(90_000);
    let row = h.bounds("task-activity-review");
    let row_texts = texts_in(&mut h, row);
    let after = row_texts.iter().find_map(|t| t.ends_with(" s").then(|| secs(t))).expect("the row still counts its time");
    assert!(after >= before + 89.0, "its time grows while it runs: before {before} after {after}: {row_texts:?}");

    let record = h.bounds("review-round-0");
    let record_texts = texts_in(&mut h, record);
    for what in ["Round 1", "running", since_words.as_str()] {
        assert!(record_texts.iter().any(|t| t == what), "the review's record says {what:?}: {record_texts:?}");
    }
    assert!(record_texts.iter().any(|t| t.ends_with(" so far")), "…and for how long, without saying running a second time on that row: {record_texts:?}");
    assert!(!record_texts.iter().any(|t| t == "0 blocking"), "a review still running has counted nothing yet: {record_texts:?}");
    let all = task_texts(&mut h);
    assert!(!all.iter().any(|t| t == "stopped" || t == "in progress" || t == "Working" || t == "finished" || t == "failed"), "one vocabulary on the page: {all:?}");

    let lost = "heartbeat lost: no word from the reviewer for 300 s";
    let mut stopped = open.clone();
    stopped["status"] = json!("failed");
    stopped["elapsed_s"] = json!(95.0);
    stopped["reason"] = json!(lost);
    h.fake.set_activities("t-verifying", with_rows(stopped, check.clone()));
    h.fake.update_task("t-verifying", |t| {
        t["state"] = json!("awaiting_ruling");
        t["reason"] = json!(lost);
        t["approval"]["waiting"] = json!(true);
    });
    h.tick();
    let tab = strings::tf("task.tab.steps_stopped_why", &[("step", strings::t("step.timeline.review")), ("reason", lost)]);
    assert_eq!(tab_value(&mut h, TaskPane::Steps).join(" "), tab, "the tab says the review stopped, and why");
    let bad = h.read(|s| s.theme.bad);
    assert_eq!(colour_of(&mut h, &tab), Some(bad));
    h.click("task-tab-steps");
    assert_only_pane(&mut h, TaskPane::Steps);
    let row = h.bounds("task-activity-review");
    let row_texts = texts_in(&mut h, row);
    assert!(row_texts.iter().any(|t| t == "stopped"), "the review's row says stopped, in the same word as the tab: {row_texts:?}");
    assert_eq!(word_in(&mut h, row, "stopped"), Some(bad));
    assert!(row_texts.iter().any(|t| t == "1 m 35 s"), "a stopped round keeps its own time: {row_texts:?}");
    let record = h.bounds("review-round-0");
    let record_texts = texts_in(&mut h, record);
    assert!(record_texts.iter().any(|t| t == &strings::tf("review.record.stopped_why", &[("reason", lost)])), "the record says why it stopped: {record_texts:?}");
    assert!(record_texts.iter().any(|t| t == strings::tf("review.record.ran_for", &[("time", "1 m 35 s")]).as_str()), "…and for how long: {record_texts:?}");
    assert!(!row_texts.iter().any(|t| t == "running") && !record_texts.iter().any(|t| t == "running"), "neither the review's row nor its record says it runs any more: {row_texts:?} {record_texts:?}");
    let verify = h.bounds("task-activity-verify");
    assert_eq!(word_in(&mut h, verify, since_words.as_str()), Some(accent), "the suite's item beside it still runs, and says so once, since when");
    let band = h.bounds("task-verdict");
    let stop = text_in(&mut h, band, &strings::tf("task.state.stopped", &[("reason", lost)])).expect("the line says the task stopped, with the reason");
    let s0 = h.bounds("task-state-0");
    assert!(stop.left() >= s0.left() - px(1.) && stop.right() <= s0.right() + px(1.), "it is the first segment: {stop:?} {s0:?}");
    assert!(text_in(&mut h, band, strings::t("task.state.needed_continue")).is_some(), "the line names what is needed next: {}", h.text_snapshot());
}

#[gpui::test]
fn a_review_that_ended_and_found_nothing_says_so_on_the_tab_and_in_its_record(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-review-found-none", W, H);
    let started = (chrono::Utc::now() - chrono::Duration::seconds(900)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let done = json!({"id": 3, "task_id": "t-clean", "kind": "review", "round": 1, "started_at": started, "status": "done", "elapsed_s": 284.0, "attempt": 1, "result": {"blocking": 0, "report": {"summary": "Read the change; nothing to block it."}}});
    let green = json!({"id": 2, "task_id": "t-clean", "kind": "verify:control-tests", "round": 1, "started_at": started, "status": "green", "elapsed_s": 169.0, "attempt": 1, "result": {"repo": "sandbar"}});
    let mut task = verifying_task("t-clean", "awaiting_ruling", json!({"status": "green"}));
    task["approval"]["waiting_for"] = json!("approval");
    h.fake.push_task(task);
    h.fake.set_activities("t-clean", json!([
        {"id": 1, "task_id": "t-clean", "kind": "agent", "round": 1, "started_at": started, "status": "done", "elapsed_s": 700.0, "attempt": 1},
        green, done,
        {"id": 4, "task_id": "t-clean", "kind": "approval", "round": 1, "started_at": started, "attempt": 1}
    ]));
    h.tick();
    open_task_tab(&mut h, "t-clean");

    assert_eq!(tab_value(&mut h, TaskPane::Steps).join(" "), strings::t("task.tab.review_found_none"), "the tab says what the review holds: nothing");
    assert_eq!(colour_of(&mut h, strings::t("task.tab.review_found_none")), Some(h.read(|s| s.theme.ok)), "a review that found nothing is green on the tab");
    let band = h.bounds("task-verdict");
    let waiting = text_in(&mut h, band, strings::t("task.state.waiting_for_you")).unwrap_or_else(|| panic!("the wait is the first segment:\n{}", h.text_snapshot()));
    let s0 = h.bounds("task-state-0");
    assert!(waiting.left() >= s0.left() - px(1.) && waiting.right() <= s0.right() + px(1.), "the wait leads: {waiting:?} {s0:?}");
    let none = text_in(&mut h, band, strings::t("task.state.review_none")).expect("the evidence is what the review found");
    let needed = text_in(&mut h, band, strings::t("task.state.needed_approve")).expect("the line names the next thing needed: the approval");
    assert!(none.left() > waiting.right() && needed.left() > none.right(), "the wait, then the evidence, then what is needed: {waiting:?} {none:?} {needed:?}");

    h.click("task-tab-steps");
    assert_only_pane(&mut h, TaskPane::Steps);
    let record = h.bounds("review-round-0");
    let record_texts = texts_in(&mut h, record);
    for what in ["Round 1", strings::t("step.done"), "0 blocking", "4 m 44 s", strings::t("review.record.no_findings")] {
        assert!(record_texts.iter().any(|t| t == what), "the record says {what:?}: {record_texts:?}");
    }
    let row = h.bounds("task-activity-review");
    let row_texts = texts_in(&mut h, row);
    assert!(row_texts.iter().any(|t| t == strings::t("step.done")), "the review's row says done, the record's own word: {row_texts:?}");
    assert_eq!(word_in(&mut h, row, strings::t("step.done")), Some(h.read(|s| s.theme.ok)));
}

#[gpui::test]
fn a_row_with_nothing_in_it_is_not_drawn(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-empty-rows", W, H);
    let mut task = task_row("t-quiet-rows", "A task whose ledger holds only empty rows", "awaiting_ruling", None);
    task["approval"] = json!({"required": true, "waiting": true, "waiting_for": "approval", "changes": [], "verifications": []});
    task["review"] = json!({"rounds": 0, "blocking_now": 0, "findings": [], "notes": []});
    h.fake.push_task(task);
    h.fake.set_activities("t-quiet-rows", json!([
        {"id": 1, "task_id": "t-quiet-rows", "kind": "owner", "started_at": "2026-12-13T16:00:00Z", "status": "changed", "elapsed_s": 0.0, "attempt": 1, "result": {"actor": "host", "from": null, "to": "nightwatch"}},
        {"id": 2, "task_id": "t-quiet-rows", "kind": "changed", "started_at": "2026-12-13T16:01:00Z", "status": "done", "elapsed_s": 0.0, "attempt": 1}
    ]));
    h.tick();
    open_task_tab(&mut h, "t-quiet-rows");
    h.click("task-tab-steps");
    assert_only_pane(&mut h, TaskPane::Steps);
    assert!(h.bounds_or_none("task-activity-other").is_none(), "a row with nothing in it is not drawn:\n{}", h.text_snapshot());
    assert!(h.bounds_or_none("task-activity-changed").is_none(), "…nor one with no time, no usage and no reason:\n{}", h.text_snapshot());
    let pane = h.bounds("task-pane-steps");
    let said = texts_in(&mut h, pane);
    assert!(!said.iter().any(|t| t == strings::t("step.other") || t == "0 s"), "not its name, not its zero: {said:?}");
    assert!(h.has_text(strings::t("task.no_activity")), "the pane says there is nothing to list:\n{}", h.text_snapshot());
    assert!(h.bounds("task-activity").top() >= h.bounds("task-tabbar").bottom() - px(1.), "the rows are a group of the Steps pane, named Activity, without a count");

    open_waiting_task(&mut h);
    h.click("task-tab-steps");
    let pane = h.bounds("task-pane-steps");
    let said = texts_in(&mut h, pane);
    assert!(said.iter().any(|t| t == strings::t("task.activity")) && !said.iter().any(|t| t == "4 steps" || t == "Steps 4"), "the rows are called Activity, and are not counted next to the track called Steps: {said:?}");
    for step in ["agent", "verify", "review", "approval"] {
        assert!(h.bounds_or_none(&format!("task-activity-{step}")).is_some(), "a row with something in it stays: {step}");
    }
}

#[gpui::test]
fn a_check_tried_three_times_is_said_in_the_standing_line_not_at_the_end_of_its_row(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-tried-three-times", W, H);
    let started = (chrono::Utc::now() - chrono::Duration::seconds(600)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    h.fake.push_task(verifying_task("t-tried", "verifying", json!({"status": ""})));
    h.fake.set_activities("t-tried", json!([
        {"id": 1, "task_id": "t-tried", "kind": "agent", "round": 1, "started_at": started, "status": "done", "elapsed_s": 300.0, "attempt": 1},
        {"id": 2, "task_id": "t-tried", "kind": "verify:control-tests", "round": 1, "started_at": started, "status": "red", "elapsed_s": 20.0, "attempt": 1, "reason": "one test failed"},
        {"id": 3, "task_id": "t-tried", "kind": "agent", "round": 2, "started_at": started, "status": "done", "elapsed_s": 200.0, "attempt": 1},
        {"id": 4, "task_id": "t-tried", "kind": "verify:control-tests", "round": 2, "started_at": started, "status": "red", "elapsed_s": 25.0, "attempt": 1, "reason": "the same test failed"},
        {"id": 5, "task_id": "t-tried", "kind": "agent", "round": 3, "started_at": started, "status": "done", "elapsed_s": 100.0, "attempt": 1},
        {"id": 6, "task_id": "t-tried", "kind": "verify:control-tests", "round": 3, "started_at": started, "attempt": 1}
    ]));
    h.tick();
    open_task_tab(&mut h, "t-tried");

    let band = h.bounds("task-verdict");
    let going = "the checks, 1 of 1 still running";
    let evidence = strings::tf("task.state.with_tries", &[("what", going), ("n", "3")]);
    let said = text_in(&mut h, band, evidence.as_str()).unwrap_or_else(|| panic!("the standing line carries the tries:\n{}", h.text_snapshot()));
    let s1 = h.bounds("task-state-1");
    assert!(said.left() >= s1.left() - px(1.) && said.right() <= s1.right() + px(1.), "they are the line's evidence: {said:?} {s1:?}");
    let running = text_in(&mut h, band, "running").expect("the task runs");
    assert!(running.left() < said.left(), "after the standing: {running:?} {said:?}");
    let row = h.bounds("task-activity-verify");
    let row_texts = texts_in(&mut h, row);
    let since = strings::tf("review.record.running_since", &[("time", &strings::clock(&started))]);
    assert!(row_texts.iter().any(|t| t == &since) && !row_texts.iter().any(|t| t == "running"), "the check's row says running once, since when: {row_texts:?}");
    assert!(!row_texts.iter().any(|t| t.contains("tried")), "…and no longer whispers the tries at its end: {row_texts:?}");
    assert_eq!(tab_value(&mut h, TaskPane::Steps).join(" "), strings::tf("task.tab.steps_running", &[("step", strings::t("step.timeline.checks"))]), "the tab says the checks run");
}
