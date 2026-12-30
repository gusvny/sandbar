#[gpui::test]
fn a_full_access_session_shows_the_badge_in_the_warning_colour(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "full-access-badge", W, H);
    h.fake.set_session_permission("s-kelp", "full-access");
    open_session(&mut h, "s-kelp");
    assert!(h.has_text("Full access"), "the footer shows the badge:\n{}", h.text_snapshot());

    let (warn, muted, text) = h.read(|s| (s.theme.warn, s.theme.muted, s.theme.text));
    let painted = h.painted();
    let badge = painted.iter().find(|p| p.text == "Full access").expect("the badge is painted");
    assert_eq!(badge.colour, Some(warn), "the badge is in the warning colour");
    let head = h.bounds("permission-menu");
    let footer = h.bounds("composer-footer");
    let header = h.bounds("chat-header");
    assert!(badge.bounds.is_contained_within(&head), "it is the footer's permission control: badge {:?} control {:?}", badge.bounds, head);
    assert!(head.is_contained_within(&footer) && !head.is_contained_within(&header), "…inside the composer's footer, not the chat's header: control {head:?} footer {footer:?} header {header:?}");

    open_session(&mut h, "s-manta");
    assert!(!h.has_text("Full access"), "no badge under the sandbox:\n{}", h.text_snapshot());
    let quiet = h.painted().into_iter().find(|p| p.text == "Workspace write").expect("the control names the permission");
    assert_eq!(quiet.colour, Some(muted), "quiet, not a warning");
    assert_ne!(muted, warn);
    assert_ne!(text, warn);
}

#[gpui::test]
fn switching_to_full_access_asks_first_and_the_call_carries_the_permission(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "full-access-confirm", W, H);
    open_session(&mut h, "s-kelp");
    assert!(h.has_text("Workspace write"), "the session starts under the sandbox");
    let patches = |h: &mut Harness| h.fake.requests().into_iter().filter(|r| r.starts_with("PATCH /v1/sessions/s-kelp")).collect::<Vec<_>>();

    h.click("permission-menu");
    assert!(h.has_text("Read only") && h.has_text("Workspace write") && h.has_text("Full access") && h.has_text("no sandbox"), "the menu lists the three permissions:\n{}", h.text_snapshot());
    let popup = h.bounds("permission-popup");
    assert!(popup.bottom() <= h.bounds("permission-menu").top() + px(1.), "the menu opens upward from the footer's chip: popup {popup:?}");
    h.click("permission-option-full-access");

    assert!(h.has_text("Give this session full access?"), "the sheet asks:\n{}", h.text_snapshot());
    assert!(h.has_text("Commands run without the sandbox: they can touch any file on this Mac"), "with the warning:\n{}", h.text_snapshot());
    assert!(patches(&mut h).is_empty(), "nothing went out before the answer: {:?}", h.fake.requests());
    assert_eq!(h.read(|s| s.state.chat("harbor").permission.clone()), Some("workspace-write".into()), "the session is unchanged");

    h.click("sheet-cancel");
    assert!(!h.has_text("Give this session full access?"), "the sheet closed");
    assert!(patches(&mut h).is_empty());
    assert!(!h.has_text("Full access"), "no badge after a cancel:\n{}", h.text_snapshot());

    h.click("permission-menu");
    h.click("permission-option-full-access");
    h.click("sheet-ok");
    assert_eq!(patches(&mut h), vec!["PATCH /v1/sessions/s-kelp"], "the switch went out once the person confirmed");
    assert!(!h.has_text("Give this session full access?"), "the sheet closed:\n{}", h.text_snapshot());
    let warn = h.read(|s| s.theme.warn);
    assert!(h.painted().into_iter().any(|p| p.text == "Full access" && p.colour == Some(warn)), "the badge is on after the server's answer:\n{}", h.text_snapshot());

    h.click("permission-menu");
    h.click("permission-option-read-only");
    assert_eq!(patches(&mut h).len(), 2, "a narrower switch goes out at once");
    assert!(h.has_text("Read only") && !h.texts().iter().any(|t| t == "Full access"), "the badge is off under read-only:\n{}", h.text_snapshot());
    h.click("permission-menu");
    h.click("permission-option-full-access");
    assert_eq!(patches(&mut h).len(), 3, "the second switch in the session needs no sheet");
    assert!(!h.has_text("Give this session full access?"));
    assert!(h.has_text("Full access"), "the badge is back");
}

#[gpui::test]
fn a_task_page_lists_its_notes_below_the_brief_with_who_and_when(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-notes", W, H);
    h.fake.push_task(json!({
        "id": "t-notes", "project": "harbor", "title": "A task with notes", "desc": "The original brief.",
        "state": "closed", "close_state": "completed", "workflow": "quickdev", "created_by": "host",
        "created_at": "2026-12-08T09:00:00Z", "modified_at": "2026-12-08T09:00:00Z",
        "notes": [
            {"id": 1, "actor": "host", "at": "2026-12-08T10:00:00Z", "text": "Please also cover the empty case."},
            {"id": 2, "actor": "nightwatch", "at": "2026-12-08T10:05:00Z", "text": "The second sentence."}
        ]
    }));
    h.tick();
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-notes".into())));
    h.pump();
    h.click("task-tab-spec");
    h.pump();
    assert!(h.has_text("The original brief."), "the brief is still there:\n{}", h.text_snapshot());
    assert!(h.has_text("Notes"), "the notes have their own heading:\n{}", h.text_snapshot());
    assert!(h.has_text("Added after this task's brief. A note takes effect from the next round."), "the list says it is not the brief:\n{}", h.text_snapshot());
    assert!(h.has_text("Please also cover the empty case.") && h.has_text("The second sentence."), "every note is listed:\n{}", h.text_snapshot());
    assert!(h.has_text("nightwatch"), "the note carries who wrote it:\n{}", h.text_snapshot());
}

#[gpui::test]
fn a_failed_tool_row_stays_folded_with_its_badge_until_it_is_clicked(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "tool-traceback", W, H);
    h.fake.set_messages("s-manta", vec![json!({
        "id": 1, "at": "2026-01-02T08:01:00Z", "role": "assistant", "text": "", "status": "done",
        "tool_calls": [{
            "id": "c1", "name": "bash", "arguments": {"command": "python3 calc.py"},
            "result": "Traceback (most recent call last):\n  File \"calc.py\", line 3, in <module>\n    calc.mean([])\nValueError: empty sequence",
            "is_error": true
        }]
    })]);
    h.dispatch(Msg::PickSession("harbor".into(), "s-manta".into()));

    let folded = h.texts_within("tool-0-0");
    assert!(folded.iter().any(|t| t == "✗") && folded.iter().any(|t| t == "failed"), "the folded row is still marked failed: {folded:?}");
    assert!(folded.iter().any(|t| t == "Ran") && folded.iter().any(|t| t == "python3 calc.py"), "…and names the command: {folded:?}");
    assert!(folded.iter().any(|t| t == "▸"), "the chevron says the row can open: {folded:?}");
    assert!(!folded.iter().any(|t| t == "Argument" || t == "Result" || t.contains("Traceback") || t.contains("ValueError")), "nothing of the argument or the result is on the folded row: {folded:?}");
    let bad = h.read(|s| s.theme.bad);
    let row = h.bounds("tool-0-0");
    let painted = h.painted();
    let mark = painted.iter().find(|p| p.text.trim() == "✗" && p.bounds.is_contained_within(&row)).expect("the failed mark is drawn");
    assert_eq!(mark.colour, Some(bad), "the mark is red");
    let badge = painted.iter().find(|p| p.text.trim() == "failed" && p.bounds.is_contained_within(&row)).expect("the failed badge is drawn");
    assert_eq!(badge.colour, Some(bad), "so is the badge");

    h.click("tool-click-0-0");
    let opened = h.texts_within("tool-0-0");
    assert!(opened.iter().any(|t| t == "Argument") && opened.iter().any(|t| t == "python3 calc.py"), "the click shows the command: {opened:?}");
    assert!(opened.iter().any(|t| t == "Result") && opened.iter().any(|t| t.contains("Traceback (most recent call last):")), "…and the traceback under the result: {opened:?}");
    assert!(h.has_text("File \"calc.py\", line 3"), "the file and line stay intact:\n{}", h.text_snapshot());
    assert!(opened.iter().any(|t| t == "▾"), "the chevron says the row is open: {opened:?}");

    h.click("tool-click-0-0");
    let shut = h.texts_within("tool-0-0");
    assert!(!shut.iter().any(|t| t == "Argument" || t == "Result" || t.contains("Traceback")), "a second click folds it again: {shut:?}");
    assert!(shut.iter().any(|t| t == "✗") && shut.iter().any(|t| t == "failed"), "…and the mark and the badge stay on the folded row: {shut:?}");
}

#[gpui::test]
fn a_group_with_a_failed_call_folds_like_any_other_until_it_is_clicked(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "tool-group-failure", W, H);
    h.fake.set_messages("s-manta", vec![json!({
        "id": 1, "at": "2026-01-02T08:01:00Z", "role": "assistant", "text": "", "status": "done",
        "tool_calls": [
            {"id": "c1", "name": "read", "arguments": {"path": "a.rs"}, "result": "read a.rs", "is_error": false},
            {"id": "c2", "name": "bash", "arguments": {"command": "cargo test"}, "result": "error: test failed\nValueError: empty sequence", "is_error": true},
            {"id": "c3", "name": "edit", "arguments": {"path": "b.rs"}, "result": "edited b.rs", "is_error": false}
        ]
    })]);
    h.dispatch(Msg::PickSession("harbor".into(), "s-manta".into()));

    let texts = h.texts();
    assert!(!texts.iter().any(|t| t.contains("tool calls")), "the group no longer counts tool calls: {texts:?}");
    let folded = h.texts_within("tool-group-0-0");
    let object = folded.iter().find(|t| t.contains("1 failed: bash")).unwrap_or_else(|| panic!("the group names the failed tool:\n{}", h.text_snapshot()));
    assert!(object.contains("ran 1 command"), "the group says what happened: {object:?}");
    assert!(folded.iter().any(|t| t == "✗") && folded.iter().any(|t| t == "failed") && folded.iter().any(|t| t == "▸"), "the folded group is marked failed and says it can open: {folded:?}");
    assert!(folded.iter().any(|t| t == "a.rs · cargo test · b.rs"), "its second line still lists the calls: {folded:?}");
    assert!(!folded.iter().any(|t| t == "✓" || t.contains("ValueError")), "no call's own row, and no result, is on the folded group: {folded:?}");
    let bad = h.read(|s| s.theme.bad);
    let block = h.bounds("tool-group-0-0");
    let painted = h.painted();
    let mark = painted.iter().find(|p| p.text.trim() == "✗" && p.bounds.is_contained_within(&block)).expect("the failed mark is drawn");
    assert_eq!(mark.colour, Some(bad), "the group's mark is red");
    let badge = painted.iter().find(|p| p.text.trim() == "failed" && p.bounds.is_contained_within(&block)).expect("the failed badge is drawn");
    assert_eq!(badge.colour, Some(bad), "and so is its badge");

    let row_at = h.text_bounds("1 failed: bash").expect("the group's row is drawn").center();
    h.click_at(row_at);
    let opened = h.texts_within("tool-group-0-0");
    assert!(opened.iter().any(|t| t == "▾"), "the click opens the group: {opened:?}");
    assert!(opened.iter().any(|t| t == "✓"), "the group's rows are drawn under it: {opened:?}");
    assert!(!opened.iter().any(|t| t.contains("ValueError")), "the failed call's own row is folded like any other: {opened:?}");
    let painted = h.painted();
    let failure = painted.iter().find(|p| p.text.trim() == "cargo test").unwrap_or_else(|| panic!("the failed call's row is drawn:\n{}", h.text_snapshot())).bounds;
    let success = painted.iter().find(|p| p.text.trim() == "a.rs").unwrap_or_else(|| panic!("the successful call's row is drawn:\n{}", h.text_snapshot())).bounds;
    assert!(failure.top() < success.top(), "the failed call comes first: failure {failure:?} success {success:?}");

    h.click_at(failure.center());
    let body = h.texts_within("tool-group-0-0");
    assert!(body.iter().any(|t| t == "Argument") && body.iter().any(|t| t == "Result") && body.iter().any(|t| t.contains("ValueError: empty sequence")), "a click on the failed call's row shows its command and result: {body:?}");
}

#[gpui::test]
fn a_long_result_is_folded_until_the_row_is_clicked_and_complete_then(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "tool-long-result", W, H);
    h.fake.set_messages("s-manta", vec![json!({
        "id": 1, "at": "2026-01-02T08:01:00Z", "role": "assistant", "text": "", "status": "done",
        "tool_calls": [{"id": "c1", "name": "bash", "arguments": {"command": "seq 6"}, "result": "one\ntwo\nthree\nfour\nfive\nsix", "is_error": false}]
    })]);
    h.dispatch(Msg::PickSession("harbor".into(), "s-manta".into()));

    let folded = h.texts_within("tool-0-0");
    assert!(folded.iter().any(|t| t == "seq 6"), "the folded row names the command: {folded:?}");
    assert!(!folded.iter().any(|t| ["one", "two", "three", "four", "five", "six"].iter().any(|l| t.contains(l)) || t == "Argument" || t == "Result"), "nothing of the result is on the folded row: {folded:?}");

    let row_at = h.bounds("tool-click-0-0").center();
    h.click_at(row_at);
    let opened = h.texts_within("tool-0-0");
    let result = opened.iter().find(|t| t.starts_with("one")).unwrap_or_else(|| panic!("the open row has the result: {opened:?}"));
    assert!(result.contains("one\ntwo\nthree\nfour\nfive\nsix"), "the whole result, every line: {result:?}");
}

#[gpui::test]
fn a_described_command_shows_its_sentence_until_clicked(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "tool-description", W, H);
    let command = "grep -rn tool-click ui/src/ui/chat/transcript.rs\n  | sort\n  | head -5";
    h.fake.set_messages("s-manta", vec![
        json!({
            "id": 1, "at": "2026-01-02T08:01:00Z", "role": "assistant", "text": "", "status": "done",
            "tool_calls": [{"id": "c1", "name": "bash", "arguments": {"command": command, "description": "Find where the chat draws a tool row"},
                "result": "ui/src/ui/chat/transcript.rs:973\nui/src/ui/chat/transcript.rs:1021", "is_error": false}]
        }),
        json!({
            "id": 2, "at": "2026-01-02T08:01:00Z", "role": "assistant", "text": "", "status": "done",
            "tool_calls": [{"id": "c2", "name": "bash", "arguments": {"command": "sqlite3 -readonly db.sqlite .schema"}, "result": "CREATE TABLE tasks (id TEXT)", "is_error": false}]
        }),
        json!({
            "id": 3, "at": "2026-01-02T08:01:00Z", "role": "assistant", "text": "", "status": "done",
            "tool_calls": [{"id": "c3", "name": "bash", "arguments": {"command": "python3 calc.py"}, "result": "ValueError: empty sequence", "is_error": true}]
        }),
    ]);
    h.dispatch(Msg::PickSession("harbor".into(), "s-manta".into()));

    let described = h.texts_within("tool-0-0");
    assert!(described.iter().any(|t| t == "Bash") && described.iter().any(|t| t == "Find where the chat draws a tool row"), "the row is led by the tool's name and says what the call does: {described:?}");
    assert!(!described.iter().any(|t| t == "Ran"), "the described row does not read as a bare command any more: {described:?}");
    assert!(!described.iter().any(|t| t.contains("grep") || t.contains("| sort") || t.contains("transcript.rs:") || t == "Argument" || t == "Result"), "neither the command nor the output is on the folded row: {described:?}");

    let plain = h.texts_within("tool-1-0");
    assert!(plain.iter().any(|t| t == "Ran") && plain.iter().any(|t| t == "sqlite3 -readonly db.sqlite .schema"), "a call without a description keeps today's row: {plain:?}");
    assert!(!plain.iter().any(|t| t.contains("CREATE TABLE") || t == "Argument"), "…and folds its output: {plain:?}");

    let failed = h.texts_within("tool-2-0");
    assert!(failed.iter().any(|t| t == "✗") && failed.iter().any(|t| t == "failed"), "a failed call is marked: {failed:?}");
    assert!(failed.iter().any(|t| t == "Ran") && failed.iter().any(|t| t == "python3 calc.py"), "…and folds like its neighbours, naming the command: {failed:?}");
    assert!(!failed.iter().any(|t| t.contains("ValueError") || t == "Argument" || t == "Result"), "the result waits for the click: {failed:?}");

    h.click("tool-click-0-0");
    let opened = h.texts_within("tool-0-0");
    assert!(opened.iter().any(|t| t == "Argument") && opened.iter().any(|t| t == "Result"), "the click shows the two: {opened:?}");
    let argument = opened.iter().find(|t| t.contains("grep")).unwrap_or_else(|| panic!("the open row has the command: {opened:?}"));
    assert!(argument.ends_with("grep -rn tool-click ui/src/ui/chat/transcript.rs\n  | sort\n  | head -5"), "the whole command, every line: {argument:?}");
    let result = opened.iter().find(|t| t.contains("transcript.rs:973")).unwrap_or_else(|| panic!("the open row has the output: {opened:?}"));
    assert!(result.contains("ui/src/ui/chat/transcript.rs:1021"), "the whole output: {result:?}");

    h.click("tool-click-2-0");
    let failed_open = h.texts_within("tool-2-0");
    assert!(failed_open.iter().any(|t| t == "Argument") && failed_open.iter().any(|t| t == "Result") && failed_open.iter().any(|t| t == "ValueError: empty sequence"), "the failed call's row opens the same way: {failed_open:?}");
}

#[gpui::test]
fn a_running_described_command_matches_the_row_the_transcript_would_draw(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "tool-description-live", W, H);
    h.dispatch(Msg::PickSession("harbor".into(), "s-manta".into()));
    h.dispatch(Msg::TurnStarted("harbor".into()));
    let command = "grep -rn tool-row ui/core/src\n  | wc -l";
    h.dispatch(Msg::ChatEvent(
        "harbor".into(),
        sandbar_ui::model::StreamEvent::Tool {
            phase: "start".into(),
            name: "bash".into(),
            summary: "grep -rn tool-row ui/core/src | wc -l".into(),
            description: Some("Count the tool row's tests".into()),
            arguments: Some(json!({"command": command, "description": "Count the tool row's tests"})),
        },
    ));

    let running = h.texts_within("tool-0-0");
    assert!(running.iter().any(|t| t == "●") && running.iter().any(|t| t == "Bash") && running.iter().any(|t| t == "Count the tool row's tests"), "the running row is led like the transcript's and says what the call does: {running:?}");
    assert!(!running.iter().any(|t| t == "Ran" || t.contains("grep") || t.contains("wc -l") || t == "Argument"), "the command waits for the click: {running:?}");

    h.dispatch(Msg::ChatEvent(
        "harbor".into(),
        sandbar_ui::model::StreamEvent::Tool {
            phase: "end".into(),
            name: "bash".into(),
            summary: "12\n   88 toolrow.rs\n   12 tests".into(),
            description: None,
            arguments: None,
        },
    ));
    let done = h.texts_within("tool-0-0");
    assert!(done.iter().any(|t| t == "✓") && done.iter().any(|t| t == "Bash") && done.iter().any(|t| t == "Count the tool row's tests"), "the finished row keeps its sentence: {done:?}");
    assert!(!done.iter().any(|t| t.contains("88 toolrow.rs") || t.contains("grep")), "…and folds the command and the output: {done:?}");

    h.click("tool-click-0-0");
    let opened = h.texts_within("tool-0-0");
    assert!(opened.iter().any(|t| t == "Argument") && opened.iter().any(|t| t == "Result"), "the click shows the two: {opened:?}");
    let argument = opened.iter().find(|t| t.contains("grep")).unwrap_or_else(|| panic!("the open row has the command: {opened:?}"));
    assert!(argument.ends_with("grep -rn tool-row ui/core/src\n  | wc -l"), "the whole command, every line: {argument:?}");
    let result = opened.iter().find(|t| t.contains("toolrow.rs")).unwrap_or_else(|| panic!("the open row has the output: {opened:?}"));
    assert!(result.contains("12\n   88 toolrow.rs\n   12 tests"), "the whole output: {result:?}");
}

#[gpui::test]
fn a_failed_live_tool_event_stays_folded_until_its_row_is_clicked(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "tool-failed-live", W, H);
    h.dispatch(Msg::PickSession("harbor".into(), "s-manta".into()));
    h.dispatch(Msg::TurnStarted("harbor".into()));
    h.dispatch(Msg::ChatEvent(
        "harbor".into(),
        sandbar_ui::model::StreamEvent::Tool {
            phase: "start".into(),
            name: "bash".into(),
            summary: "python3 calc.py".into(),
            description: None,
            arguments: Some(json!({"command": "python3 calc.py"})),
        },
    ));
    let running = h.texts_within("tool-0-0");
    assert!(running.iter().any(|t| t == "●") && running.iter().any(|t| t == "Ran") && running.iter().any(|t| t == "python3 calc.py"), "the running row is there: {running:?}");

    h.dispatch(Msg::ChatEvent(
        "harbor".into(),
        sandbar_ui::model::StreamEvent::Tool {
            phase: "end".into(),
            name: "bash".into(),
            summary: "Traceback (most recent call last):\n  File \"calc.py\", line 3, in <module>\nValueError: empty sequence".into(),
            description: None,
            arguments: None,
        },
    ));
    let failed = h.texts_within("tool-0-0");
    assert!(failed.iter().any(|t| t == "✗") && failed.iter().any(|t| t == "failed") && failed.iter().any(|t| t == "▸"), "the failed row is marked and says it can open: {failed:?}");
    assert!(failed.iter().any(|t| t == "python3 calc.py"), "…and still names the command: {failed:?}");
    assert!(!failed.iter().any(|t| t == "Argument" || t == "Result" || t.contains("Traceback") || t.contains("ValueError")), "the failure does not open the row by itself: {failed:?}");
    let bad = h.read(|s| s.theme.bad);
    let row = h.bounds("tool-0-0");
    let painted = h.painted();
    let mark = painted.iter().find(|p| p.text.trim() == "✗" && p.bounds.is_contained_within(&row)).expect("the failed mark is drawn");
    assert_eq!(mark.colour, Some(bad), "the mark is red");
    let badge = painted.iter().find(|p| p.text.trim() == "failed" && p.bounds.is_contained_within(&row)).expect("the failed badge is drawn");
    assert_eq!(badge.colour, Some(bad), "so is the badge");

    h.click("tool-click-0-0");
    let opened = h.texts_within("tool-0-0");
    assert!(opened.iter().any(|t| t == "Argument") && opened.iter().any(|t| t == "python3 calc.py"), "the click shows the command: {opened:?}");
    assert!(opened.iter().any(|t| t == "Result") && opened.iter().any(|t| t.contains("ValueError: empty sequence")), "…and the traceback: {opened:?}");
}

#[gpui::test]
fn a_running_open_task_row_shows_the_title_not_the_brief(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "open-task-title", W, H);
    h.dispatch(Msg::PickSession("harbor".into(), "s-manta".into()));
    h.dispatch(Msg::TurnStarted("harbor".into()));
    let brief = "Make the rail sort its rows by the task's age, newest first, and say so in one line.";
    h.dispatch(Msg::ChatEvent(
        "harbor".into(),
        sandbar_ui::model::StreamEvent::Tool {
            phase: "start".into(),
            name: "open_task".into(),
            summary: "Sort the rail".into(),
            description: Some(brief.to_owned()),
            arguments: Some(json!({"title": "Sort the rail", "description": brief, "workflow": "verify.sh"})),
        },
    ));

    let running = h.texts_within("tool-0-0");
    assert!(running.iter().any(|t| t == "Opened") && running.iter().any(|t| t == "Sort the rail"), "the running row is led by Opened and names the task: {running:?}");
    assert!(!running.iter().any(|t| t.contains("Make the rail")), "the task's brief is not a description of the call, so it is not the row: {running:?}");

    h.dispatch(Msg::ChatEvent(
        "harbor".into(),
        sandbar_ui::model::StreamEvent::Tool {
            phase: "end".into(),
            name: "open_task".into(),
            summary: serde_json::json!({"id": "t-running", "title": "Sort the rail"}).to_string(),
            description: None,
            arguments: None,
        },
    ));
    let done = h.texts();
    let opened = strings::tf("chat.tool.opened_row", &[("id", "t-running"), ("title", "Sort the rail")]);
    assert!(done.iter().any(|t| t == &opened), "the finished row is the opened task's: {done:?}");
    assert!(!done.iter().any(|t| t.contains("Make the rail")), "…and still not the brief: {done:?}");
}

#[gpui::test]
fn the_task_view_says_a_queued_task_is_queued_with_its_place(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-queued", W, H);
    h.fake.push_queued_task("harbor", "t-q1", "Waiting its turn", "nightwatch", 2, 1, 1, "2026-12-08T20:14:00Z");
    h.tick();
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-q1".into())));
    h.pump();

    let band = h.bounds("task-verdict");
    let texts = texts_in(&mut h, band);
    assert!(texts.iter().any(|t| t == strings::t("task.state.queued_word")), "the band says queued: {texts:?}");
    assert!(texts.iter().any(|t| t == &strings::tf("task.state.queued_place", &[("place", "2nd")])), "…its place in the line: {texts:?}");
    assert!(texts.iter().any(|t| t == &strings::tf("task.state.queued_holding", &[("running", "1"), ("max", "1")])), "…and what holds it: {texts:?}");
    assert!(!texts.iter().any(|t| t == strings::t("task.state.running") || t == strings::t("chip.working")), "no queued task reads as running: {texts:?}");
}

#[gpui::test]
fn a_queued_task_that_is_not_first_offers_the_front_of_its_line_and_the_click_moves_it(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-front", W, H);
    h.fake.push_queued_task("harbor", "t-q1", "First in the line", "nightwatch", 1, 1, 1, "2026-12-08T20:14:00Z");
    h.fake.push_queued_task("harbor", "t-q2", "Second in the line", "nightwatch", 2, 1, 1, "2026-12-08T20:14:00Z");
    h.tick();
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-q2".into())));
    h.pump();
    let front = h.bounds_or_none("task-front").unwrap_or_else(|| panic!("a task behind another offers the move:\n{}", h.text_snapshot()));
    assert!(front.size.width > px(0.) && h.has_text(strings::t("task.front")), "the button reads Move to front:\n{}", h.text_snapshot());
    let cancel = h.bounds("task-cancel");
    assert!(front.right() <= cancel.left(), "the move sits to the left of cancel: {front:?} {cancel:?}");

    h.click("task-front");
    let effects = h.effects();
    assert!(effects.iter().any(|e| matches!(e, Effect::FrontTask(id) if id == "t-q2")), "the click asks the control plane to move the task: {effects:?}");
    assert!(h.fake.requests().iter().any(|r| r == "POST /v1/tasks/t-q2/front"), "by the task's front route: {:?}", h.fake.requests());
    assert!(effects.iter().any(|e| matches!(e, Effect::LoadTasks(p) if p == "harbor") | matches!(e, Effect::LoadTask(id) if id == "t-q2")), "the task and its board are read again: {effects:?}");
    let band = h.bounds("task-verdict");
    let texts = texts_in(&mut h, band);
    assert!(texts.iter().any(|t| t == &strings::tf("task.state.queued_place", &[("place", "1st")])), "the band now says first: {texts:?}");
    assert!(texts.iter().any(|t| t == &strings::tf("task.state.queued_fronted", &[("name", "host"), ("time", &strings::clock("2026-12-08T20:20:00Z"))])), "…and who moved it: {texts:?}");
    assert!(!h.has_text(strings::t("task.front")), "nothing is left to pass, so the move is not offered again:\n{}", h.text_snapshot());
    let order = h.read(|s| s.state.rail_groups("harbor").iter().find(|(g, _)| *g == Group::Queued).map(|(_, ts)| ts.iter().map(|t| t.id.clone()).collect::<Vec<_>>()).unwrap_or_default());
    assert_eq!(order, vec!["t-q2", "t-q1"], "the board's queue reads in the new order: {order:?}");
}
