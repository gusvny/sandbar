#[gpui::test]
fn the_status_bar_leads_with_what_needs_the_person(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "rail-status", W, H);
    assert!(h.has_text("1 need you · 1 running"), "the waiting count leads, the running one follows:\n{}", h.text_snapshot());
    h.fake.push_running_task("harbor", "t-extra", "Another running task", "2026-01-03T10:00:00Z");
    h.tick();
    assert!(h.has_text("1 need you · 2 running"), "the running count follows the list:\n{}", h.text_snapshot());
}

#[gpui::test]
fn when_the_round_ends_the_screen_switches_to_the_review_screen(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-live-ends", W, H);
    open_running_task(&mut h);
    assert!(h.has_text("editing ui/src/ui/chat.rs") && h.has_text("Round 1 · 13 model calls · 17 tool calls"), "the round's work is on screen:\n{}", h.text_snapshot());

    h.fake.update_task("t-running", |t| {
        t["approval"] = json!({
            "required": true, "waiting": true,
            "changes": [{"repo": "app", "branch": "task/t-running", "commit": "c9", "additions": 130, "deletions": 43,
                         "files": [{"path": "src/rail.rs", "additions": 10, "deletions": 3}, {"path": "src/live.rs", "additions": 120, "deletions": 0}, {"path": "src/old.rs", "additions": 0, "deletions": 40}]}],
            "verifications": [{"id": "tests", "status": "green"}]
        });
        t["review"] = json!({
            "rounds": 1, "blocking_now": 1,
            "findings": [{"blocking": true, "file": "src/rail.rs", "line": 42, "title": "The step line is not truncated", "detail": "A long path runs past the row.", "spec_quote": "The step in words fits the row.", "reproduction": "Open a task whose step names a long path."}]
        });
    });
    h.fake.set_activities("t-running", json!([
        {"id": 7, "task_id": "t-running", "kind": "agent", "started_at": "2026-01-02T12:47:00Z", "status": "done", "elapsed_s": 754.0, "attempt": 1,
         "tokens": {"input": 1_380_000, "output": 41_000, "cached": 1_290_000}, "turns": 13, "result": {"model": "glm-5.4"}}
    ]));
    h.fake.set_task_state("t-running", "awaiting_ruling", None);
    h.tick();

    let texts = h.texts();
    for gone in ["editing ui/src/ui/chat.rs", "Changes so far", "model calls", "this step"] {
        assert!(!texts.iter().any(|t| t.contains(gone)), "the round's words are gone ({gone}): {texts:?}");
    }
    let band = h.bounds("task-verdict");
    assert_eq!(band.size.height, px(92.), "the wait has the attention band: {band:?}");
    let first = text_in(&mut h, band, strings::t("task.state.waiting_for_you")).unwrap_or_else(|| panic!("the wait is the first segment:\n{}", h.text_snapshot()));
    let s0 = h.bounds("task-state-0");
    assert!(first.left() >= s0.left() - px(1.) && first.right() <= s0.right() + px(1.), "the wait leads: {first:?} {s0:?}");
    let blocker = text_in(&mut h, band, strings::t("task.state.review_blocking")).unwrap_or_else(|| panic!("the reviewer's blocker is the evidence:\n{}", h.text_snapshot()));
    assert!(blocker.left() > first.right(), "the blocker follows the wait: {first:?} {blocker:?}");
    assert!(h.has_text("The step line is not truncated") && h.has_text("src/rail.rs:42"), "the blocking finding is on the first screen:\n{}", h.text_snapshot());
    assert_only_pane(&mut h, TaskPane::Changes);
    assert!(h.has_text(strings::t("task.approve")) && h.has_text(strings::t("task.reject")) && !h.has_text(strings::t("task.cancel")), "the waiting task's actions, and no cancel: {}", h.text_snapshot());
    let model = texts_at(&mut h, "metric-model");
    assert!(model.iter().any(|t| t == "glm-5.4"), "the model is the row's now: {model:?}");
    let tokens = texts_at(&mut h, "metric-tokens");
    assert!(tokens.iter().any(|t| t == "1.42M"), "the tokens are the row's: {tokens:?}");
    assert!(h.read(|s| s.state.task("t-running").unwrap().live.is_none()), "the view carries no round any more");
    assert!(h.read(|s| s.state.task_tabs["t-running"].activities.iter().any(|a| a.kind == "agent" && a.status.as_deref() == Some("done"))), "the finished row was read with the view");
}

#[gpui::test]
fn a_round_that_touched_nothing_yet_says_so(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-live-empty", W, H);
    let mut quiet_live = h.fake.running_live(40.0, &[]);
    quiet_live["step"] = json!({"number": 1, "phase": "thinking", "for_s": 8.0});
    h.fake.push_task(json!({
        "id": "t-quiet", "project": "harbor", "title": "Read first", "desc": "A round that is still reading.",
        "state": "running", "workflow": "quickdev", "created_by": "host",
        "created_at": "2026-01-02T10:00:00Z", "modified_at": "2026-01-02T10:00:00Z",
        "worktrees": [{"repo": "app", "branch": "task/t-quiet", "base_commit": "b0", "commit": null}],
        "live": quiet_live
    }));
    h.tick();
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-quiet".into())));
    h.pump();

    assert_only_pane(&mut h, TaskPane::Steps);
    assert!(h.has_text("thinking"), "the step is the model thinking:\n{}", h.text_snapshot());
    h.click("task-tab-changes");
    let texts = h.texts();
    assert!(texts.iter().any(|t| t == strings::t("task.changes_round_not_yet")), "the empty worktree is said in words: {texts:?}");
    assert!(texts.iter().any(|t| t == "Changes so far"), "under the live title: {texts:?}");
    assert!(!texts.iter().any(|t| t == strings::t("task.no_changes")), "not the committed-changes sentence: {texts:?}");
    assert!(!texts.iter().any(|t| t == "+0 −0 · 0 files"), "no empty list with zero counts: {texts:?}");
    assert!(h.bounds("task-changes").size.height < px(60.), "no empty panel either: {:?}", h.bounds("task-changes"));
}

#[gpui::test]
fn the_timelines_current_stage_is_a_steady_dot_in_the_accent(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-live-timeline", W, H);
    open_running_task(&mut h);
    let (accent, warn, ok) = h.read(|s| (s.theme.accent, s.theme.warn, s.theme.ok));
    let theme = h.read(|s| s.theme);
    assert_eq!(sandbar_ui::ui::task_tab::tone_colour(sandbar_ui::timeline::Tone::Running, &theme), accent, "the step that runs is the accent");
    assert_eq!(sandbar_ui::ui::task_tab::tone_colour(sandbar_ui::timeline::Tone::Warn, &theme), warn, "where it stopped for a person, amber");
    assert_eq!(sandbar_ui::ui::task_tab::tone_colour(sandbar_ui::timeline::Tone::Ok, &theme), ok);
    assert_ne!(accent, warn, "the two colours are not the same");

    let pane = h.bounds("task-pane-steps");
    let first = h.mark_bounds("timeline-current").unwrap_or_else(|| panic!("the current stage's dot is drawn:\n{}", h.text_snapshot()));
    let worked = text_in(&mut h, pane, strings::t("step.timeline.worked")).expect("Worked is named");
    assert!(first.right() <= worked.left() + px(1.) && (first.center().y - worked.center().y).abs() <= px(3.), "the dot sits before Worked, on its row: {first:?} {worked:?}");
    let checks = text_in(&mut h, pane, strings::t("step.timeline.checks")).expect("Checks is named");
    assert!(checks.left() > worked.right(), "the stages follow in order: {worked:?} {checks:?}");

    h.advance(1_500);
    let again = h.mark_bounds("timeline-current").expect("the dot is still drawn");
    assert_eq!(first, again, "the dot sits still: {first:?} {again:?}");
}

#[gpui::test]
fn a_job_has_its_own_row_with_its_command_and_its_exit(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "tool-job-row", W, H);
    h.fake.set_messages("s-manta", vec![json!({
        "id": 1, "at": "2026-01-02T08:01:00Z", "role": "assistant", "text": "Started; I will wait to be told.", "status": "done",
        "tool_calls": [
            {"id": "c1", "name": "bash", "arguments": {"command": "sleep 40 && echo done"}, "result": "job 1 started · still running · 0 lines so far", "is_error": false},
            {"id": "job-1", "name": "job 1", "arguments": {"command": "sleep 40 && echo done"}, "result": "job 1 finished · exit 0 · last 1 line:\ndone", "is_error": false}
        ]
    })]);
    h.dispatch(Msg::PickSession("harbor".into(), "s-manta".into()));

    let call = h.text_bounds("sleep 40 && echo done").unwrap_or_else(|| panic!("the call is drawn:\n{}", h.text_snapshot()));
    let call_mark = h.painted().into_iter().find(|p| p.text.trim() == "✓").expect("the call's mark").bounds;
    let job = h.text_bounds("job 1").unwrap_or_else(|| panic!("the job's row is drawn by its name:\n{}", h.text_snapshot()));
    assert!(job.left() >= call_mark.left() + px(60.), "the job hangs under its call, on the child indent: job {job:?} call mark {call_mark:?}");
    assert!(job.top() > call.top(), "…below it: job {job:?} call {call:?}");
    assert!(!h.has_text("exit"), "a zero exit is not drawn:\n{}", h.text_snapshot());
    assert!(!h.texts().iter().any(|t| t.contains("tool calls")), "a job's row never folds into a group of calls:\n{}", h.text_snapshot());
}

#[gpui::test]
fn a_finished_group_says_what_happened_and_names_its_objects(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "group-words", W, H);
    let reads: Vec<serde_json::Value> = ["a.rs", "b.rs", "c.rs"].iter().map(|path| json!({
        "id": format!("c-{path}"), "name": "read", "arguments": {"path": path}, "result": "read", "is_error": false
    })).collect();
    h.fake.set_messages("s-manta", vec![json!({
        "id": 1, "at": "2026-01-02T08:01:00Z", "role": "assistant", "text": "", "status": "done", "tool_calls": reads
    })]);
    h.dispatch(Msg::PickSession("harbor".into(), "s-manta".into()));

    let texts = h.texts();
    assert!(!texts.iter().any(|t| t.contains("tool calls")), "the group no longer says how many calls: {texts:?}");
    let painted = h.painted();
    let verb = painted.iter().find(|p| p.text.trim() == "Read").expect("the header's verb");
    let object = painted.iter().find(|p| p.text.trim() == "3 files").expect("the header's object");
    assert!((verb.bounds.top() - object.bounds.top()).abs() <= px(2.), "the verb and the object are one row: verb {:?} object {:?}", verb.bounds, object.bounds);
    assert!(object.bounds.left() > verb.bounds.right(), "the object follows the verb's fixed column: verb {:?} object {:?}", verb.bounds, object.bounds);
    assert!(h.has_text("a.rs · b.rs · c.rs"), "the second line names the objects:\n{}", h.text_snapshot());
}

#[gpui::test]
fn the_turn_header_names_the_session_and_thinking_is_one_quiet_line(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "turn-head", W, H);
    h.fake.set_messages("s-manta", vec![
        json!({"id": 1, "at": "2026-01-02T08:01:00Z", "role": "assistant", "text": "Here it is.", "thinking": "looked at the file", "status": "done"}),
        json!({"id": 2, "at": "2026-01-02T08:02:00Z", "role": "assistant", "text": "And again.", "thinking": "   ", "status": "done"}),
    ]);
    h.dispatch(Msg::PickSession("harbor".into(), "s-manta".into()));

    assert!(h.has_text("Manta"), "the turn header names the session:\n{}", h.text_snapshot());
    assert!(!h.has_text("assistant"), "no `assistant` anywhere:\n{}", h.text_snapshot());
    assert!(!h.has_text("Thinking"), "no per-part Thinking row:\n{}", h.text_snapshot());
    assert_eq!(h.texts().iter().filter(|t| t.contains("Thought for")).count(), 1, "one quiet thought line for the turn with text, none for the empty one:\n{}", h.text_snapshot());
    let thought = h.text_bounds("Thought for").expect("the thought line is drawn");
    let reply = h.text_bounds("Here it is.").expect("the reply is drawn");
    assert!(thought.top() <= reply.top(), "the thought line is at the top of the turn: thought {thought:?} reply {reply:?}");
}

#[gpui::test]
fn a_running_turn_folds_its_older_steps(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "running-fold", W, H);
    h.dispatch(Msg::PickSession("harbor".into(), "s-manta".into()));
    h.dispatch(Msg::TurnStarted("harbor".into()));
    for i in 0..5 {
        h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Tool { phase: "start".into(), name: "read".into(), summary: format!("file{i}.rs"), description: None, arguments: None }));
    }
    assert!(h.has_text("2 earlier steps"), "the older rows fold:\n{}", h.text_snapshot());
    assert!(!h.has_text("file0.rs") && !h.has_text("file1.rs"), "the first two are folded away:\n{}", h.text_snapshot());
    for live in ["file2.rs", "file3.rs", "file4.rs"] {
        assert!(h.has_text(live), "the last three stay live ({live}):\n{}", h.text_snapshot());
    }
    let at = h.text_bounds("2 earlier steps").expect("the folded row is drawn").center();
    h.click_at(at);
    assert!(h.has_text("file0.rs") && h.has_text("file1.rs"), "the folded row opens the older steps:\n{}", h.text_snapshot());
}

#[gpui::test]
fn a_settled_turn_folds_its_steps_into_one_row(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "settled-fold", W, H);
    h.fake.set_messages("s-manta", vec![json!({
        "id": 1, "at": "2026-01-02T08:01:00Z", "role": "assistant", "text": "Both done.", "status": "done",
        "tool_calls": [
            {"id": "c1", "name": "read", "arguments": {"path": "a.rs"}, "result": "read a.rs", "is_error": false},
            {"id": "c2", "name": "job 3 · cargo test", "arguments": {"command": "cargo test"},
             "result": "job 3 finished · exit 0 · last 2 lines: test result: ok", "is_error": false},
            {"id": "c3", "name": "read", "arguments": {"path": "b.rs"}, "result": "read b.rs", "is_error": false}
        ]
    }), json!({
        "id": 2, "at": "2026-01-02T08:02:00Z", "role": "assistant", "text": "And here.", "status": "done",
        "tool_calls": [
            {"id": "c4", "name": "read", "arguments": {"path": "c.rs"}, "result": "read c.rs", "is_error": false}
        ]
    }), json!({
        "id": 3, "at": "2026-01-02T08:03:00Z", "role": "assistant", "text": "That one failed.", "status": "done",
        "tool_calls": [
            {"id": "c5", "name": "read", "arguments": {"path": "d.rs"}, "result": "read d.rs", "is_error": false},
            {"id": "c6", "name": "job 4 · cargo test", "arguments": {"command": "cargo test"},
             "result": "job 4 finished · exit 1 · last 2 lines: error: test failed", "is_error": false},
            {"id": "c7", "name": "bash", "arguments": {"command": "cargo test"}, "result": "error: test failed", "is_error": true}
        ]
    })]);
    h.dispatch(Msg::PickSession("harbor".into(), "s-manta".into()));

    assert_eq!(h.texts().iter().filter(|t| t.as_str() == "2 steps").count(), 1, "the first turn's two steps fold into one summary row, and no other turn's do:\n{}", h.text_snapshot());
    assert!(!h.has_text("a.rs") && !h.has_text("b.rs"), "the rows are folded away:\n{}", h.text_snapshot());
    assert!(h.has_text("c.rs"), "one row is not a trace to fold:\n{}", h.text_snapshot());
    let failed_turn = texts_at(&mut h, "assistant-msg-2");
    assert!(failed_turn.iter().any(|t| t == "d.rs") && failed_turn.iter().any(|t| t == "cargo test"), "a trace with a failed call is never folded, so its rows stay in view: {failed_turn:?}");
    let at = h.text_bounds("2 steps").expect("the folded row is drawn").center();
    h.click_at(at);
    assert!(h.has_text("a.rs") && h.has_text("b.rs"), "the folded row opens the steps:\n{}", h.text_snapshot());
    let msg = h.bounds("assistant-msg-0");
    let chevrons: Vec<Pixels> = h.painted().into_iter().filter(|p| matches!(p.text.trim(), "▸" | "▾") && p.bounds.left() >= msg.left() && p.bounds.right() <= msg.right() + px(1.) && p.bounds.top() >= msg.top() && p.bounds.bottom() <= msg.bottom()).map(|p| p.bounds.right()).collect();
    assert_eq!(chevrons.len(), 3, "the summary row and the two call rows each end in a chevron: {chevrons:?}");
    assert!(chevrons.iter().all(|c| (*c - chevrons[0]).abs() <= px(0.5)), "the summary row's chevron is in the call rows' column: {chevrons:?}");
    let summary = h.text_bounds("2 steps").expect("the row stays as the way back");
    let call = h.text_bounds("a.rs").expect("the call's row is drawn");
    assert!((summary.left() - call.left()).abs() <= px(0.5), "the summary row's text starts where a call row's object does: {summary:?} {call:?}");
    let at = summary.center();
    h.click_at(at);
    assert!(!h.has_text("a.rs") && !h.has_text("b.rs"), "a second click folds the steps again:\n{}", h.text_snapshot());
}

#[gpui::test]
fn an_opened_task_is_one_row_where_it_happened_and_the_strip_lists_open_tasks(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "open-task", W, H);
    h.fake.set_session_tasks_created("s-manta", &["t-running"]);
    let opened = json!({"id": "t-running", "title": "Sort the rail", "state": "running"}).to_string();
    h.fake.set_messages("s-manta", vec![json!({
        "id": 1, "at": "2026-01-02T08:01:00Z", "role": "assistant", "text": "Opening it.", "status": "done",
        "tool_calls": [
            {"id": "c1", "name": "open_task", "arguments": {"title": "Sort the rail"}, "result": opened, "is_error": false},
            {"id": "c2", "name": "open_task", "arguments": {"title": "Sort the rail"}, "result": opened, "is_error": false}
        ]
    })]);
    h.dispatch(Msg::PickSession("harbor".into(), "s-manta".into()));

    assert!(h.has_text("2 steps") && !h.has_text("t-running · Sort the rail"), "the finished turn's two calls fold into one summary row:\n{}", h.text_snapshot());
    let at = h.text_bounds("2 steps").expect("the summary row is drawn").center();
    h.click_at(at);
    assert_eq!(h.texts().iter().filter(|t| t.as_str() == "Opened").count(), 1, "the opened task is one row, never repeated:\n{}", h.text_snapshot());
    assert!(h.has_text("t-running · Sort the rail"), "the row names the task:\n{}", h.text_snapshot());
    assert!(!h.has_text("Opened task"), "no standing card gallery:\n{}", h.text_snapshot());
    assert!(h.has_text("This session"), "the strip is at the top:\n{}", h.text_snapshot());
    assert!(h.has_text("1 task"), "it counts this session's open tasks:\n{}", h.text_snapshot());
    assert!(h.has_text("Sort the rail · Working"), "and lists them with their state:\n{}", h.text_snapshot());
    let summary = h.text_bounds("This session").expect("the strip's summary").center();
    h.click_at(summary);
    assert!(!h.has_text("Sort the rail · Working"), "the strip folds to its counts:\n{}", h.text_snapshot());
    h.click_at(summary);
    assert!(h.has_text("Sort the rail · Working"), "…and opens again:\n{}", h.text_snapshot());

    h.dispatch(Msg::PickSession("harbor".into(), "s-orca".into()));
    assert!(!h.has_text("This session"), "a session with no open task has no strip:\n{}", h.text_snapshot());
}

fn painted_at(h: &mut Harness, word: &str) -> Option<usize> {
    h.painted().iter().position(|p| p.text.trim() == word)
}

#[gpui::test]
fn each_step_of_the_timeline_reads_its_own_latest_row(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-steps-own-rows", W, H);
    h.fake.push_continued_task("t-continued", "harbor");
    h.fake.push_landed_task("t-landed", "harbor");
    h.fake.push_failed_review_task("t-failed-review", "harbor");
    h.tick();
    let (accent, warn, ok, bad, text, muted) = h.read(|s| (s.theme.accent, s.theme.warn, s.theme.ok, s.theme.bad, s.theme.text, s.theme.muted));
    assert_ne!(text, ok, "the neutral colour is not the green one");
    assert_ne!(muted, accent, "the grey a waiting step is written in is not the accent");

    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-continued".into())));
    h.pump();
    assert_only_pane(&mut h, TaskPane::Steps);
    let pane = h.bounds("task-pane-steps");
    let mark = h.mark_bounds("timeline-current").unwrap_or_else(|| panic!("the current stage's dot is drawn:\n{}", h.text_snapshot()));
    let worked = text_in(&mut h, pane, "Worked").expect("Worked is on the timeline");
    assert!(mark.right() <= worked.left() + px(1.) && (mark.center().y - worked.center().y).abs() <= px(3.), "the dot sits before Worked, the step that runs now: {mark:?} {worked:?}");
    let review = text_in(&mut h, pane, "Review").expect("Review is on the timeline");
    assert!(review.left() > worked.right(), "and not before Review: {review:?}");

    let texts = h.texts();
    let tab = tab_value(&mut h, TaskPane::Steps).join(" ");
    assert!(tab.starts_with("Worked running"), "the tab says the step that runs, in the page's word: {tab:?}");
    let running: Vec<_> = h.painted().into_iter().filter(|p| p.text.trim() == "running").collect();
    assert_eq!(running.len(), 1, "the standing line says running; the step's own row says it once more, with since when: {texts:?}");
    let line = running[0].clone();
    assert!(line.bounds.bottom() <= pane.top() + px(1.), "the line's word is above the pane");
    assert_eq!(line.colour, Some(text), "the standing line says it in the text's colour");
    let row_word = h.painted().into_iter().find(|p| p.text.trim().starts_with("running since ") && p.bounds.top() >= pane.top() - px(1.)).expect("the step's row says running, since when, and not the bare word twice");
    assert_eq!(row_word.colour, Some(accent), "Work runs, in the accent");
    let row_word = row_word.text.trim().to_owned();
    assert_eq!(colour_of(&mut h, "waiting for round 3"), Some(muted), "Review waits for round 3, in grey: never running");
    assert_eq!(colour_of(&mut h, "Continued (round 3)"), Some(text), "Approval is neutral: a continue is not green");
    assert!(!texts.iter().any(|t| t == "Approved"), "and never says approved: {texts:?}");
    assert!(!texts.iter().any(|t| t == "in progress" || t == "Working" || t == "finished"), "one vocabulary on the page: {texts:?}");
    let painted = h.painted();
    let mut in_pane = |word: &str| painted.iter().position(|p| p.text.trim() == word && p.bounds.top() >= pane.top() - px(1.)).unwrap_or_else(|| panic!("{word:?} is in the pane:\n{}", h.text_snapshot()));
    let (agent, runs, reviewed, waiting, waited, continued) = (in_pane(strings::t("step.agent")), in_pane(&row_word), in_pane(strings::t("step.review")), in_pane("waiting for round 3"), in_pane(strings::t("step.approval")), in_pane("Continued (round 3)"));
    assert!(agent < runs && runs < reviewed, "running is on the agent's line: {agent} {runs} {reviewed}");
    assert!(reviewed < waiting && waiting < waited, "waiting for round 3 is on the review's line: {reviewed} {waiting} {waited}");
    assert!(waited < continued, "Continued (round 3) is on the approval's line: {waited} {continued}");

    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-landed".into())));
    h.pump();
    assert_only_pane(&mut h, TaskPane::Changes);
    h.click("task-tab-steps");
    assert_only_pane(&mut h, TaskPane::Steps);
    assert!(h.mark_bounds("timeline-current").is_none(), "a landed task runs nothing and waits for nobody:\n{}", h.text_snapshot());
    assert_eq!(colour_of(&mut h, "Approved"), Some(ok), "an approval that was approved is green and says so");
    let texts = h.texts();
    assert!(!texts.iter().any(|t| t.starts_with("Continued")), "nothing was continued: {texts:?}");
    assert_eq!(colour_of(&mut h, strings::t("step.done")), Some(ok), "the done steps are green");
    assert_eq!(tab_value(&mut h, TaskPane::Steps).join(" "), "done");

    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-failed-review".into())));
    h.pump();
    assert_only_pane(&mut h, TaskPane::Changes);
    h.click("task-tab-steps");
    let pane = h.bounds("task-pane-steps");
    let mark = h.mark_bounds("timeline-current").expect("the run stopped here: the marker is drawn");
    let approval = text_in(&mut h, pane, "Approval").expect("Approval is on the timeline");
    assert!(mark.right() <= approval.left() + px(1.) && (mark.center().y - approval.center().y).abs() <= px(3.), "the marker sits on the approval the person waits at: {mark:?} {approval:?}");
    assert_eq!(colour_of(&mut h, strings::t("step.stopped")), Some(bad), "a review that failed is red, and says stopped");
    let reviewed = painted_at(&mut h, strings::t("step.review")).unwrap();
    let failed = painted_at(&mut h, strings::t("step.stopped")).unwrap();
    let waited = painted_at(&mut h, strings::t("step.approval")).unwrap();
    assert!(reviewed < failed && failed < waited, "stopped is on the review's line: {reviewed} {failed} {waited}");
    let why = tab_value(&mut h, TaskPane::Steps).join(" ");
    assert!(why.starts_with("Review stopped: "), "the tab says the review stopped and why: {why:?}");
    let painted = h.painted();
    let waiting_word = painted[waited..].iter().find(|p| p.text.trim() == strings::t("step.waiting_for_you")).and_then(|p| p.colour);
    assert_eq!(waiting_word, Some(warn), "the wait that followed is amber");
}
