fn commit_with_message(wt: &Path, message: &str) -> String {
    git_ok(wt, &["add", "-A"]);
    git_ok(wt, &["-c", "user.name=sandbar-agent", "-c", "user.email=agent@sandbar.invalid", "commit", "-qm", message]);
    git_ok(wt, &["rev-parse", "HEAD"])
}

fn commit_as_the_control_plane(wt: &Path, task: &str, subject: &str) -> String {
    commit_with_message(wt, &format!("ticket {task}: {subject}"))
}

fn agent_row(f: &Fixture, round: i64, status: &str, commit: Option<&str>, report: Value, reason: Option<&str>) -> i64 {
    let id = f.ctx.store.start_activity(&f.task, "agent", Some(round)).unwrap();
    f.ctx.store.finish_activity(id, 1.0, status, None, None).unwrap();
    f.ctx.store.set_activity_result(id, &json!({"status": status, "commit": commit, "report": report, "rework": round > 1, "round": round})).unwrap();
    if let Some(reason) = reason {
        f.ctx.store.set_activity_reason(id, Some(reason)).unwrap();
    }
    id
}

fn verify_row(f: &Fixture, item: &str, verdict: &str, reason: Option<&str>, findings: Value) -> i64 {
    let id = f.ctx.store.start_activity(&f.task, &format!("verify:{item}"), Some(1)).unwrap();
    f.ctx.store.finish_activity(id, 1.0, verdict, None, None).unwrap();
    f.ctx.store.set_activity_result(id, &json!({"verdict": verdict, "item": item, "repo": "app", "reds": [], "findings": findings})).unwrap();
    if let Some(reason) = reason {
        f.ctx.store.set_activity_reason(id, Some(reason)).unwrap();
    }
    id
}

fn review_row(f: &Fixture, round: i64, findings: Value) -> i64 {
    let id = f.ctx.store.start_activity(&f.task, "review", Some(round)).unwrap();
    f.ctx.store.finish_activity(id, 1.0, "done", None, None).unwrap();
    f.ctx.store.set_activity_result(id, &json!({"findings": findings, "notes": []})).unwrap();
    id
}

async fn run_round_n(ctx: &Ctx<Store, Gateway>, input: &AgentIn, round: i64) -> RoundOut {
    let issued = ctx.gateway.issue(&input.task, &input.project, 60).await.unwrap();
    let out = tokio::time::timeout(Duration::from_secs(30), run_round(ctx, input, &issued.token, round, None))
        .await.expect("the fake round ends").unwrap();
    let _ = ctx.gateway.usage(&issued.id).await;
    ctx.gateway.revoke(&issued.id).await.unwrap();
    out
}

fn brief_in(body: &Value) -> String {
    let messages = body["messages"].as_array().expect("the request's messages");
    messages.iter().map(message_text).filter(|t| t.contains("Ticket spec:")).last().expect("the brief is a message of the request")
}

fn brief_the_model_read(st: &Scripted) -> String {
    let bodies = st.bodies.lock().unwrap().clone();
    brief_in(&bodies[0])
}

fn finding(title: &str, file: &str, line: u64, detail: &str) -> Value {
    json!({"blocking": true, "title": title, "file": file, "line": line, "detail": detail, "spec_quote": "", "reproduction": ""})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_round_s_brief_carries_the_hand_over_instruction_and_nothing_of_a_previous_round() {
    let f = fixture("task-agent-handover-first", "261207-ha1");
    let (url, st) = scripted_gateway(vec![report_body("blocked", "nothing to do")]).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let out = run_round_n(&ctx, &f.input, 1).await;
    assert_eq!(out.status, "blocked", "{:?}", out.report);
    let brief = brief_the_model_read(&st);
    assert!(brief.starts_with("You are working on one ticket for the sandbar ticket engine.\nWorkspace (current directory): "), "{brief}");
    assert!(brief.contains(HANDOVER_INSTRUCTION), "{brief}");
    let after_rules = brief.split("Report files_changed truthfully; the control plane checks the tree itself.\n\n").nth(1).expect("the rules end as before");
    assert_eq!(after_rules, format!("{HANDOVER_INSTRUCTION}\n\nProject verification items: none declared.\n\nTicket spec:\nChange calc.py."), "the first round's brief is the old one plus the instruction");
    assert!(!brief.contains(HANDOVER_LEAD) && !brief.contains("left no report") && !brief.contains("The record's facts"), "{brief}");
    assert!(HANDOVER_INSTRUCTION.contains("write it as a hand-over, not as a log") && HANDOVER_INSTRUCTION.contains("'I did not finish X because Y' hands over better than 'done'") && HANDOVER_INSTRUCTION.contains("`summary`"), "{HANDOVER_INSTRUCTION}");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_opens_with_its_checks_and_the_guides_checks_topic_answers_the_same_words() {
    let f = fixture("task-agent-checks", "261210-chk");
    let declaration = r#"version = 1
name = "demo"
[[repositories]]
id = "app"
branch = "main"
mode = "fast-forward"
[[verifications]]
id = "no-comments"
tool = "builtin.no-comments"
repo = "*"
note = "the cleanup tickets remove the comments already in the tree"
[[verifications]]
id = "control-tests"
repo = "app"
run = "./verify.sh"
description = "any test of the workspace that fails"
"#;
    std::fs::write(f.d.join("ws/app/sandbar.project"), declaration).unwrap();
    std::os::unix::fs::symlink("app/sandbar.project", f.d.join("ws/sandbar.project")).unwrap();
    let summary = sandbar_ctl::checks::summary_at(Some(&f.d.join("ws")), &["app".to_owned()]);
    let input = AgentIn { github_auth: None, checks_summary: Some(summary.clone()), ..f.input };
    let (url, st) = scripted_gateway(vec![report_body("blocked", "nothing to do")]).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let out = run_round_n(&ctx, &input, 1).await;
    assert_eq!(out.status, "blocked", "{:?}", out.report);
    let brief = brief_the_model_read(&st);
    assert!(brief.contains(&summary), "the round opens with the summary of its checks:\n{brief}");
    let after_rules = brief.split("Report files_changed truthfully; the control plane checks the tree itself.\n\n").nth(1).expect("the rules end as before");
    assert!(after_rules.starts_with(&format!("{HANDOVER_INSTRUCTION}\n\n{summary}\n\nProject verification items: none declared.")), "{after_rules}");
    let tools = st.bodies.lock().unwrap()[0]["tools"].as_array().cloned().expect("the request carries the round's tools");
    let guide = tools.iter().find(|t| t["function"]["name"] == "guide").expect("the round carries the guide");
    let offered = guide["function"]["parameters"]["properties"]["topic"]["description"].as_str().unwrap_or_default();
    assert!(offered.contains("checks"), "the guide offers the topic: {offered}");

    let no_guide = sandbar_agent::guide::Guide::at(f.d.join("no-guide"));
    let tool = sandbar_agent::guide::tool_with_checks(no_guide.clone(), Some(summary.clone()));
    let answer = tool.execute("call-1", json!({"topic": "checks"}), tokio_util::sync::CancellationToken::new(), Arc::new(|_| {})).await.expect("the checks topic answers");
    let text = answer.content.iter().filter_map(|c| match c { rpi_agent::TextContentOrImage::Text(t) => Some(t.text.clone()), rpi_agent::TextContentOrImage::Image(_) => None }).collect::<Vec<_>>().join("\n");
    assert_eq!(text, summary, "the guide's topic and the round's summary agree word for word");
    let without = sandbar_agent::guide::tool_with_checks(no_guide, None);
    let error = without.execute("call-1", json!({"topic": "checks"}), tokio_util::sync::CancellationToken::new(), Arc::new(|_| {})).await.expect_err("a guide outside a round has no such topic");
    assert!(error.to_string().contains("guide-topic-unknown"), "{error}");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_note_written_while_a_round_runs_leaves_its_brief_unchanged_and_reaches_the_next_round() {
    let f = fixture("task-agent-notes-running", "261208-n0te");
    let (url, st) = scripted_gateway_noting(vec![report_body("blocked", "round one stopped"), report_body("blocked", "round two read the note")], f.ctx.store.clone(), &f.task).await;
    let ctx = Ctx { store: f.ctx.store.clone(), gateway: Gateway::with_proxy(&url, &url), data_dir: f.ctx.data_dir.clone() };
    let first = run_round_n(&ctx, &f.input, 1).await;
    assert_eq!(first.status, "blocked", "{:?}", first.report);
    let first_brief = brief_the_model_read(&st);
    assert!(!first_brief.contains("A note written while the round ran."), "the note is not in the running round's brief:\n{first_brief}");
    assert!(!first_brief.contains(NOTES_LEAD), "{first_brief}");
    let notes = f.ctx.store.notes_of(&f.task).unwrap();
    assert_eq!(notes.len(), 1, "the note the round's own model call wrote is recorded: {notes:?}");
    assert_eq!((notes[0].actor.as_str(), notes[0].text.as_str()), ("host", "A note written while the round ran."));
    agent_row(&f, 1, "blocked", None, first.report.clone(), Some("run_agent ended with status \"blocked\": round one stopped"));
    let mut input = f.input.clone();
    input.round = 2;
    input.resume = true;
    let second = run_round_n(&ctx, &input, 2).await;
    assert_eq!(second.status, "blocked", "{:?}", second.report);
    let bodies = st.bodies.lock().unwrap().clone();
    let second_brief = brief_in(&bodies[1]);
    let at = |needle: &str| second_brief.find(needle).unwrap_or_else(|| panic!("{needle:?} is not in the brief:\n{second_brief}"));
    let order = [at("Agent round 1 reported (status blocked):"), at(NOTES_LEAD), at("The record's facts"), at("Ticket spec:\nChange calc.py.")];
    assert!(order.windows(2).all(|w| w[0] < w[1]), "the note follows the previous report, before the record and the ticket:\n{second_brief}");
    assert!(second_brief.contains("- host at "), "{second_brief}");
    assert!(second_brief.contains("A note written while the round ran."), "{second_brief}");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_note_written_while_the_task_is_stopped_reaches_the_very_next_round() {
    let f = fixture("task-agent-notes-stopped", "261208-n0t2");
    agent_row(&f, 1, "failed", None, json!({"error": "agent: sse error: interrupted", "cause": "infrastructure"}), Some("agent: sse error: interrupted"));
    f.ctx.store.append_note(&f.task, "host", "The task was stopped when this note was written.").unwrap();
    let (url, st) = scripted_gateway(vec![report_body("blocked", "read the note")]).await;
    let ctx = Ctx { store: f.ctx.store.clone(), gateway: Gateway::with_proxy(&url, &url), data_dir: f.ctx.data_dir.clone() };
    let mut input = f.input.clone();
    input.round = 2;
    input.resume = true;
    let out = run_round_n(&ctx, &input, 2).await;
    assert_eq!(out.status, "blocked", "{:?}", out.report);
    let brief = brief_the_model_read(&st);
    assert!(brief.contains(NOTES_LEAD), "{brief}");
    assert!(brief.contains("- host at ") && brief.contains("The task was stopped when this note was written."), "{brief}");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rework_round_s_brief_opens_with_the_previous_report_then_the_record_then_the_ticket_and_the_findings() {
    let f = fixture("task-agent-handover-rework", "261207-ha2");
    std::fs::write(f.wt.join("calc.py"), "def add(a, b):\n    return a + b  # changed\n").unwrap();
    let c1 = commit_as_the_control_plane(&f.wt, &f.task, "Round one");
    agent_row(&f, 1, "done", Some(&c1), json!({"summary": "Round one", "files_changed": ["calc.py"], "verified": ["./verify.sh: green"], "not_verified": [], "open_questions": []}), None);
    verify_row(&f, "control-tests", "green", None, json!([]));
    verify_row(&f, "no-comments", "red", Some("verification no-comments: red (1 finding(s))"), json!([{"file": "calc.py", "line": 3, "rule": "comment.rs", "excerpt": "a comment line"}]));
    review_row(&f, 1, json!([finding("Drop the comment", "calc.py", 3, "the code carries no comments")]));
    std::fs::write(f.wt.join("calc.py"), "def add(a, b):\n    return a + b\n").unwrap();
    std::fs::write(f.wt.join("calc_test.py"), "from calc import add\n\n\ndef test_add():\n    assert add(1, 2) == 3\n").unwrap();
    let c2 = commit_as_the_control_plane(&f.wt, &f.task, "Round two: the comment is gone");
    agent_row(
        &f,
        2,
        "done",
        Some(&c2),
        json!({
            "summary": "Round two: the comment is gone.\n\nWhat is next: add the negative test, and leave calc.py alone.",
            "files_changed": ["calc.py", "calc_test.py"],
            "verified": ["./verify.sh: 3 passed"],
            "not_verified": ["ui-events: needs the host"],
            "open_questions": ["Keep the old name?"],
            "finding_answers": [{"title": "Drop the comment", "disposition": "fixed", "reason": "the line is gone"}],
        }),
        None,
    );
    verify_row(&f, "control-tests", "green", None, json!([]));
    verify_row(&f, "no-comments", "green", None, json!([]));
    review_row(&f, 2, json!([finding("Add the negative test", "calc_test.py", 1, "no negative case yet")]));
    let this_round = "Review findings from the round just finished (all of them; the blocking ones must be fixed):\n1. [blocking] Add the negative test — calc_test.py:1 — no negative case yet\n";
    let (url, st) = scripted_gateway_writing(vec![report_body("done", "round three")], f.wt.clone()).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let mut input = f.input.clone();
    input.round = 3;
    input.rework = true;
    input.repo.base_commit = c2.clone();
    input.spec = format!("Change calc.py.\n\n{this_round}");
    let out = run_round_n(&ctx, &input, 3).await;
    assert_eq!(out.status, "done", "{:?}", out.report);
    let brief = brief_the_model_read(&st);
    let at = |needle: &str| brief.find(needle).unwrap_or_else(|| panic!("{needle:?} is not in the brief:\n{brief}"));
    let trust = "Where the narrative and the record disagree, trust the record.";
    let order = [
        HANDOVER_LEAD,
        trust,
        "Agent round 2 reported (status done):",
        "The record's facts (read from the task's rows and the worktrees; nobody wrote them):",
        "Files changed by agent round 2:",
        "Checks run, oldest first:",
        "Findings, by review round (one title is one finding):",
        "Ticket spec:\nChange calc.py.",
        this_round,
    ]
    .iter()
    .map(|n| at(n))
    .collect::<Vec<_>>();
    assert!(order.windows(2).all(|w| w[0] < w[1]), "report, then facts, then the ticket, then this round's findings:\n{brief}");
    assert!(at(HANDOVER_INSTRUCTION) < order[0], "the instruction stays in the rules, before the opening");
    let short = &c2[..12];
    assert!(brief.contains(&format!(
        "Agent round 2 reported (status done):\nsummary:\nRound two: the comment is gone.\n\nWhat is next: add the negative test, and leave calc.py alone.\n\nfiles_changed:\n- calc.py\n- calc_test.py\n\nverified:\n- ./verify.sh: 3 passed\n\nnot_verified:\n- ui-events: needs the host\n\nopen_questions:\n- Keep the old name?\n\nfinding_answers:\n- Drop the comment — fixed — the line is gone\n\nThe record's facts"
    )), "the previous report is verbatim, its summary and its structured fields:\n{brief}");
    assert!(brief.contains(&format!("Files changed by agent round 2:\n- app:\n  its commit {short} (HEAD of this worktree; git diff --numstat {short}^..{short}):\n  calc.py +1 -1\n  calc_test.py +5 -0\n\nChecks run")), "the two files the previous round changed, with their counts, read from the worktree:\n{brief}");
    assert!(brief.contains(&format!(
        "Checks run, oldest first:\n- control-tests (repository app): green\n- no-comments (repository app): red — verification no-comments: red (1 finding(s))\n    - calc.py:3 comment.rs (a comment line)\n- control-tests (repository app): green\n- no-comments (repository app): green\n\nFindings, by review round (one title is one finding):\n- review round 1 (done): [blocking] Drop the comment — calc.py:3 — status: resolved (review round 2 did not report it again) — answered in agent round 2: fixed — the line is gone\n    detail: the code carries no comments\n- review round 2 (done): [blocking] Add the negative test — calc_test.py:1 — status: open — unanswered\n    detail: no negative case yet\n\nProject verification items: none declared.\n\nTicket spec:"
    )), "the two checks with their verdicts and the finding with its detail, answer and status, read from the rows:\n{brief}");
    assert!(!brief.contains("uncommitted in the worktree now"), "the previous round's worktree is clean:\n{brief}");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_previous_round_without_a_report_yields_the_facts_and_the_one_line_reason() {
    let f = fixture("task-agent-handover-noreport", "261207-ha3");
    agent_row(&f, 1, "failed", None, json!({"error": "agent: sse error: interrupted", "cause": "infrastructure"}), Some("agent: sse error: interrupted\n(what followed is not read)"));
    std::fs::write(f.wt.join("calc.py"), "def add(a, b):\n    return a + b  # kept from the stopped round\n").unwrap();
    std::fs::write(f.wt.join("calc_test.py"), "from calc import add\n").unwrap();
    let (url, st) = scripted_gateway_writing(vec![report_body("done", "resumed")], f.wt.clone()).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let mut input = f.input.clone();
    input.round = 2;
    input.resume = true;
    input.spec = "Change calc.py.\n\ncontinue".into();
    let out = run_round_n(&ctx, &input, 2).await;
    assert_eq!(out.status, "done", "{:?}", out.report);
    let brief = brief_the_model_read(&st);
    assert!(brief.contains(&format!(
        "{HANDOVER_INSTRUCTION}\n\nAgent round 1 left no report: agent: sse error: interrupted\n\nThe record's facts (read from the task's rows and the worktrees; nobody wrote them):\n\nFiles changed by agent round 1:\n- app:\n  no commit on its row (the control plane commits only a round that ended done; this round's status is failed)\n  uncommitted in the worktree now:\n  calc.py +1 -1\n  calc_test.py +1 -0\n\nChecks run, oldest first:\n- none: no verification has run yet\n\nFindings, by review round (one title is one finding):\n- none: no review round has run\n\nProject verification items: none declared.\n\nTicket spec:\nChange calc.py.\n\ncontinue"
    )), "the facts alone, under one line that says why:\n{brief}");
    assert!(!brief.contains(HANDOVER_LEAD) && !brief.contains("reported (status"), "no report is invented:\n{brief}");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_blocked_previous_round_hands_over_its_report_and_a_row_without_a_reason_still_says_something() {
    let f = fixture("task-agent-handover-blocked", "261207-ha4");
    agent_row(
        &f,
        1,
        "blocked",
        None,
        json!({"summary": "Stopped: the spec needs a decision.", "files_changed": [], "verified": [], "not_verified": ["the gate: the decision first"], "open_questions": ["Which way: A or B?"], "cause": "agent"}),
        Some("run_agent ended with status \"blocked\": Stopped: the spec needs a decision."),
    );
    std::fs::write(f.wt.join("calc.py"), "def add(a, b):\n    return a + b  # half done\n").unwrap();
    let (url, st) = scripted_gateway_writing(vec![report_body("done", "went with A")], f.wt.clone()).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let mut input = f.input.clone();
    input.round = 2;
    input.resume = true;
    let out = run_round_n(&ctx, &input, 2).await;
    assert_eq!(out.status, "done", "{:?}", out.report);
    let brief = brief_the_model_read(&st);
    assert!(brief.contains(&format!(
        "{HANDOVER_LEAD}\n\nAgent round 1 reported (status blocked):\nsummary:\nStopped: the spec needs a decision.\n\nfiles_changed:\n- none\n\nverified:\n- none\n\nnot_verified:\n- the gate: the decision first\n\nopen_questions:\n- Which way: A or B?\n\nfinding_answers:\n- none\n\nThe record's facts"
    )), "a blocked round handed in a report: it is handed over verbatim:\n{brief}");
    assert!(!brief.contains("left no report"), "{brief}");
    let _ = std::fs::remove_dir_all(f.d);

    let f = fixture("task-agent-handover-noreason", "261207-ha5");
    let id = f.ctx.store.start_activity(&f.task, "agent", Some(1)).unwrap();
    f.ctx.store.finish_activity(id, 0.5, "error", None, None).unwrap();
    let (url, st) = scripted_gateway(vec![report_body("blocked", "nothing to do")]).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let mut input = f.input.clone();
    input.round = 2;
    input.resume = true;
    let out = run_round_n(&ctx, &input, 2).await;
    assert_eq!(out.status, "blocked", "{:?}", out.report);
    let brief = brief_the_model_read(&st);
    let line = brief.lines().find(|l| l.starts_with("Agent round 1 left no report:")).expect("the one line is there");
    assert_eq!(line, "Agent round 1 left no report: its row records status error and no reason", "never a blank");
    assert!(brief.contains("Files changed by agent round 1:\n- app:\n  no commit on its row (the control plane commits only a round that ended done; this round's status is error)\n\nChecks run, oldest first:\n- none: no verification has run yet"), "{brief}");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_previous_round_whose_commit_is_not_the_worktree_s_head_still_lists_its_files_and_names_what_sits_on_top() {
    let f = fixture("task-agent-handover-moved", "261207-ha6");
    std::fs::write(f.wt.join("calc.py"), "def add(a, b):\n    return a + b  # changed\n").unwrap();
    let c1 = commit_as_the_control_plane(&f.wt, &f.task, "Round one");
    agent_row(&f, 1, "done", Some(&c1), json!({"summary": "Round one", "files_changed": ["calc.py"], "verified": [], "not_verified": [], "open_questions": []}), None);
    std::fs::write(f.wt.join("calc.py"), "def add(a, b):\n    return a - b\n").unwrap();
    git_ok(&f.wt, &["-c", "user.name=nightwatch", "-c", "user.email=bot@sandbar.invalid", "commit", "-qam", "worktree changes by nightwatch at the landing"]);
    std::fs::write(f.wt.join("calc.py"), "def add(a, b):\n    return a * b\n").unwrap();
    let later = git_ok(&f.wt, &["rev-parse", "HEAD"]);
    let (url, st) = scripted_gateway(vec![report_body("blocked", "nothing to do")]).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let mut input = f.input.clone();
    input.round = 2;
    input.resume = true;
    let out = run_round_n(&ctx, &input, 2).await;
    assert_eq!(out.status, "blocked", "{:?}", out.report);
    let brief = brief_the_model_read(&st);
    assert!(brief.contains(&format!(
        "Files changed by agent round 1:\n- app:\n  its commit {} (HEAD {} is 1 commit on top of it: worktree changes by nightwatch at the landing; git diff --numstat {}^..{}):\n  calc.py +1 -1\n  uncommitted in the worktree now:\n  calc.py +1 -1\n\nChecks run",
        &c1[..12], &later[..12], &c1[..12], &c1[..12]
    )), "the round's own files are read from its commit wherever HEAD stands, what sits on top is named, and the uncommitted work is counted:\n{brief}");
    assert!(!brief.contains("not this worktree's HEAD"), "the row's commit is no longer refused for not being HEAD:\n{brief}");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_previous_round_that_changed_a_second_repository_lists_its_files_too_found_by_the_round_s_commit_message() {
    let f = fixture("task-agent-handover-tworepos", "261207-ha7");
    let docs_main = f.d.join("ws/docs");
    std::fs::create_dir_all(&docs_main).unwrap();
    git_ok(&docs_main, &["init", "-q", "-b", "main"]);
    std::fs::write(docs_main.join("notes.md"), "# Notes\n").unwrap();
    git_ok(&docs_main, &["add", "-A"]);
    git_ok(&docs_main, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "init"]);
    let docs_base = git_ok(&docs_main, &["rev-parse", "HEAD"]);
    let docs_wt = sandbar_agent::types::task_worktree_dir(f.wt.parent().unwrap(), &f.task, "docs");
    worktrees::create(&docs_main, &docs_wt, &docs_base).unwrap();
    std::fs::write(f.wt.join("calc.py"), "def add(a, b):\n    return a + b  # changed\n").unwrap();
    let c1 = commit_as_the_control_plane(&f.wt, &f.task, "Round one");
    let report = json!({"summary": "Round one", "files_changed": ["app:calc.py", "docs:notes.md"], "verified": ["cargo test: 2 passed"], "not_verified": [], "open_questions": []});
    std::fs::write(docs_wt.join("old.md"), "an earlier round with the same subject line\n").unwrap();
    commit_with_message(&docs_wt, &format!("ticket {}: Round one\n\nRound one\n\nverified: cargo test: 1 passed", f.task));
    std::fs::write(docs_wt.join("notes.md"), "# Notes\n\nRound one was here.\n").unwrap();
    let d1 = commit_with_message(&docs_wt, &commit_message(&f.task, &report));
    std::fs::write(docs_wt.join("history.md"), "task done\n").unwrap();
    let d_later = commit_with_message(&docs_wt, "history: task 261207-ha7 completed");
    agent_row(&f, 1, "done", Some(&c1), report, None);
    let (url, st) = scripted_gateway(vec![report_body("blocked", "nothing to do")]).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let mut input = f.input.clone();
    input.round = 2;
    input.resume = true;
    input.repo.base_commit = c1.clone();
    input.repos.push(RepoTarget {
        id: "docs".into(),
        branch: "main".into(),
        mode: "fast-forward".into(),
        base_commit: d1.clone(),
        worktree: docs_wt.to_string_lossy().into_owned(),
    });
    let out = run_round_n(&ctx, &input, 2).await;
    assert_eq!(out.status, "blocked", "{:?}", out.report);
    let brief = brief_the_model_read(&st);
    assert!(brief.contains(&format!(
        "Files changed by agent round 1:\n- app:\n  its commit {} (HEAD of this worktree; git diff --numstat {}^..{}):\n  calc.py +1 -1\n- docs:\n  its commit {} (found by the round's commit message, the row's one commit being another repository's; HEAD {} is 1 commit on top of it: history: task 261207-ha7 completed; git diff --numstat {}^..{}):\n  notes.md +2 -0\n\nChecks run",
        &c1[..12], &c1[..12], &c1[..12], &d1[..12], &d_later[..12], &d1[..12], &d1[..12]
    )), "the row keeps the first repository's commit; the second repository's files are read from the commit that carries the round's whole message (an earlier commit with the same subject does not count), under a later commit:\n{brief}");
    assert!(!brief.contains("old.md"), "the earlier same-subject commit's files are not the round's:\n{brief}");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_previous_round_whose_commit_is_out_of_the_worktree_s_history_still_lists_its_files() {
    let f = fixture("task-agent-handover-rebased", "261207-ha8");
    std::fs::write(f.wt.join("calc.py"), "def add(a, b):\n    return a + b  # changed\n").unwrap();
    let c1 = commit_as_the_control_plane(&f.wt, &f.task, "Round one");
    agent_row(&f, 1, "done", Some(&c1), json!({"summary": "Round one", "files_changed": ["calc.py"], "verified": [], "not_verified": [], "open_questions": []}), None);
    git_ok(&f.wt, &["checkout", "-q", "--detach", &f.base]);
    std::fs::write(f.wt.join("other.py"), "x = 1\n").unwrap();
    let other = commit_with_message(&f.wt, "another line of work");
    let (url, st) = scripted_gateway(vec![report_body("blocked", "nothing to do")]).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let mut input = f.input.clone();
    input.round = 2;
    input.resume = true;
    let out = run_round_n(&ctx, &input, 2).await;
    assert_eq!(out.status, "blocked", "{:?}", out.report);
    let brief = brief_the_model_read(&st);
    assert!(brief.contains(&format!(
        "Files changed by agent round 1:\n- app:\n  its commit {} (not in the history of HEAD {} (another line of work); git diff --numstat {}^..{}):\n  calc.py +1 -1\n\nChecks run",
        &c1[..12], &other[..12], &c1[..12], &c1[..12]
    )), "a commit the worktree's HEAD no longer contains still names the round's files:\n{brief}");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_done_rework_round_that_changed_nothing_is_handed_over_as_having_changed_nothing() {
    let f = fixture("task-agent-handover-nochange", "261207-ha9");
    review_row(&f, 1, json!([finding("A remark", "calc.py", 1, "looks odd")]));
    let answered = sse_tool("report", "final_report", json!({
        "status": "done",
        "summary": "Nothing to change: the line is how the code is meant to read.",
        "files_changed": [],
        "verified": [],
        "not_verified": ["the gate: nothing changed"],
        "open_questions": [],
        "finding_answers": [{"title": "A remark", "disposition": "not a problem", "reason": "by design"}],
    })) + "data: [DONE]\n\n";
    let (url, _st) = scripted_gateway(vec![answered]).await;
    let mut ctx = f.ctx.clone();
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let mut input = f.input.clone();
    input.round = 2;
    input.rework = true;
    input.spec = "Change calc.py.\n\nReview findings from the round just finished:\n1. [blocking] A remark — calc.py:1 — looks odd\n".into();
    let second = run_round_n(&ctx, &input, 2).await;
    assert_eq!(second.status, "done", "{:?}", second.report);
    assert!(second.commit.is_none(), "a rework that only answers commits nothing");
    assert_eq!(second.report["no_change"], json!("ready"), "a rework that only answers leaves the tree ready");
    assert!(
        second.report["summary"].as_str().unwrap().contains("the tree already held the resolution; nothing to change"),
        "a no-change rework's report says which of the two it was: {:?}", second.report["summary"]
    );
    agent_row(&f, 2, "done", second.commit.as_deref(), second.report.clone(), None);
    let (url, st) = scripted_gateway(vec![report_body("blocked", "nothing to do")]).await;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    input.round = 3;
    let out = run_round_n(&ctx, &input, 3).await;
    assert_eq!(out.status, "blocked", "{:?}", out.report);
    let brief = brief_the_model_read(&st);
    assert!(
        brief.contains("Files changed by agent round 2:\n- app:\n  no commit on its row: the round ended done and the tree needed no change (the tree already held the resolution; nothing to change)\n\nChecks run"),
        "a done round with no commit is not mistaken for a round that did not end done:\n{brief}"
    );
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resolution_round_whose_tree_already_holds_the_resolution_is_done_with_nothing_to_change() {
    let f = fixture("task-agent-resolution-ready", "261207-qylh");
    std::fs::write(f.wt.join("calc.py"), "def add(a, b):\n    return a + b  # resolved\n").unwrap();
    let resolved = commit_as_the_control_plane(&f.wt, &f.task, "Resolved the landing conflict");
    agent_row(&f, 1, "done", Some(&resolved), json!({"summary": "Resolved the landing conflict", "files_changed": ["calc.py"], "verified": [], "not_verified": [], "open_questions": []}), None);
    let (url, _st) = scripted_gateway(vec![report_body("done", "No tracked file changed this round, and the tree needs none.")]).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let mut input = f.input.clone();
    input.round = 2;
    input.rework = true;
    input.repo.base_commit = resolved.clone();
    let out = run_round_n(&ctx, &input, 2).await;
    assert_eq!(out.status, "done", "{:?}", out.report);
    assert!(out.commit.is_none(), "nothing was changed, so nothing is committed");
    assert_eq!(out.report["files_changed"], json!([]));
    assert_eq!(out.report["no_change"], json!("ready"));
    assert!(
        out.report["summary"].as_str().unwrap().contains("the tree already held the resolution; nothing to change"),
        "the report says which of the two it was: {:?}", out.report["summary"]
    );
    assert_eq!(git_ok(&f.wt, &["rev-parse", "HEAD"]), resolved, "the resolved tree is left as it was");
    assert_eq!(git_ok(&f.wt, &["status", "--porcelain"]), "", "the worktree is clean");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_later_round_reporting_done_with_conflict_markers_fails_naming_the_file() {
    let f = fixture("task-agent-resolution-markers", "261207-qylm");
    std::fs::write(f.wt.join("calc.py"), "<<<<<<< HEAD\ndef add(a, b):\n    return a + b\n=======\ndef add(a, b):\n    return a - b\n>>>>>>> side\n").unwrap();
    let marked = commit_as_the_control_plane(&f.wt, &f.task, "A resolution that kept the markers");
    agent_row(&f, 1, "done", Some(&marked), json!({"summary": "resolved", "files_changed": ["calc.py"], "verified": [], "not_verified": [], "open_questions": []}), None);
    let (url, _st) = scripted_gateway(vec![report_body("done", "the tree already holds it")]).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let mut input = f.input.clone();
    input.round = 2;
    input.rework = true;
    input.repo.base_commit = marked.clone();
    let out = run_round_n(&ctx, &input, 2).await;
    assert_eq!(out.status, "failed", "{:?}", out.report);
    assert!(out.commit.is_none(), "a round that failed commits nothing");
    assert_eq!(out.report["no_change"], json!("not_ready"));
    let summary = out.report["summary"].as_str().unwrap();
    assert!(summary.contains("changed nothing and the tree is not ready"), "{summary}");
    assert!(summary.contains("conflict markers in calc.py"), "the reason names the file: {summary}");
    assert_eq!(git_ok(&f.wt, &["rev-parse", "HEAD"]), marked, "the worktree is left where the round found it");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_later_round_that_changed_files_but_left_conflict_markers_does_not_claim_it_changed_nothing() {
    let f = fixture("task-agent-resolution-changed-markers", "261207-qylc");
    std::fs::write(f.wt.join("calc.py"), "<<<<<<< HEAD\ndef add(a, b):\n    return a + b\n=======\ndef add(a, b):\n    return a - b\n>>>>>>> side\n").unwrap();
    let (url, _st) = scripted_gateway(vec![report_body("done", "I resolved calc.py")]).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let mut input = f.input.clone();
    input.round = 2;
    input.rework = true;
    input.resume = true;
    let out = run_round_n(&ctx, &input, 2).await;
    assert_eq!(out.status, "failed", "{:?}", out.report);
    assert!(out.commit.is_none(), "a round that failed commits nothing");
    assert_eq!(out.report["no_change"], json!("not_ready"));
    let summary = out.report["summary"].as_str().unwrap();
    assert!(summary.contains("conflict markers in calc.py"), "the reason names the file: {summary}");
    assert!(!summary.contains("changed nothing"), "a round that did change files does not claim it changed nothing: {summary}");
    assert_eq!(git_ok(&f.wt, &["status", "--porcelain"]), "M calc.py", "the uncommitted change is left for the workflow to keep");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_later_round_reporting_done_a_rebase_still_under_way_fails_naming_it() {
    let f = fixture("task-agent-resolution-rebase", "261207-qylr");
    let path = PathBuf::from(git_ok(&f.wt, &["rev-parse", "--git-path", "rebase-merge"]));
    std::fs::create_dir_all(&path).unwrap();
    let (url, _st) = scripted_gateway(vec![report_body("done", "the tree already holds it")]).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let mut input = f.input.clone();
    input.round = 2;
    input.rework = true;
    let out = run_round_n(&ctx, &input, 2).await;
    assert_eq!(out.status, "failed", "{:?}", out.report);
    assert!(out.commit.is_none(), "a round that failed commits nothing");
    let summary = out.report["summary"].as_str().unwrap();
    assert!(summary.contains("The round changed nothing and the tree is not ready"), "{summary}");
    assert!(summary.contains("a rebase is under way in"), "the reason names the rebase: {summary}");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_later_round_reporting_done_with_unmerged_paths_fails_naming_them() {
    let f = fixture("task-agent-resolution-unmerged", "261207-qylu");
    git_ok(&f.wt, &["checkout", "-q", "-b", "side"]);
    std::fs::write(f.wt.join("calc.py"), "def add(a, b):\n    return a + b  # side\n").unwrap();
    git_ok(&f.wt, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qam", "side"]);
    git_ok(&f.wt, &["checkout", "-q", "-b", "other", &f.base]);
    std::fs::write(f.wt.join("calc.py"), "def add(a, b):\n    return a + b  # other\n").unwrap();
    git_ok(&f.wt, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qam", "other"]);
    let head = git_ok(&f.wt, &["rev-parse", "HEAD"]);
    let merged = std::process::Command::new("git").args(["-C", &f.wt.to_string_lossy(), "-c", "user.name=t", "-c", "user.email=t@x", "merge", "side"]).output().unwrap();
    assert!(!merged.status.success(), "the merge conflicts");
    assert_eq!(git_ok(&f.wt, &["diff", "--name-only", "--diff-filter=U"]), "calc.py");
    let (url, _st) = scripted_gateway(vec![report_body("done", "the tree already holds it")]).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let mut input = f.input.clone();
    input.round = 2;
    input.rework = true;
    input.resume = true;
    input.repo.base_commit = head;
    let out = run_round_n(&ctx, &input, 2).await;
    assert_eq!(out.status, "failed", "{:?}", out.report);
    assert!(out.commit.is_none(), "a round that failed commits nothing");
    let summary = out.report["summary"].as_str().unwrap();
    assert!(summary.contains("The round's tree is not ready"), "{summary}");
    assert!(summary.contains("unmerged paths left: calc.py"), "the reason names the unmerged path: {summary}");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_round_that_changed_nothing_ends_done_for_the_control_plane_to_close() {
    let f = fixture("task-agent-first-nochange", "261207-qylf");
    let (url, _st) = scripted_gateway(vec![report_body("done", "No tracked file changed, and the tree needs none.")]).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let out = run_round_n(&ctx, &f.input, 1).await;
    assert_eq!(out.status, "done", "{:?}", out.report);
    assert!(out.commit.is_none());
    assert!(
        out.report["summary"].as_str().unwrap().starts_with("Agent reported done but changed nothing."),
        "the first round's report keeps its old words: {:?}", out.report["summary"]
    );
    assert!(out.report.get("no_change").is_none(), "the first round's rule is not the later rounds' judge");
    let _ = std::fs::remove_dir_all(f.d);
}
