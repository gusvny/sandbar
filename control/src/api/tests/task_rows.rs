    use super::*;

    #[test]
    fn what_a_waiting_task_waits_for_is_read_from_its_rows_for_every_combination() {
        let wip = |id: i64| row(id, "preserve_wip", Some("kept"), json!({}));
        let older = run_says(OLDER_RUN);
        assert_eq!(older, Some(WaitKind::Approval));

        assert_eq!(waiting_for(&[], None), None);
        assert_eq!(waiting_for(&[agent_row(1, None, json!({}))], None), None, "a round is running and no wait was opened");
        let decided = vec![agent_row(1, Some("failed"), json!({"error": QUOTA_429})), wip(2), row(3, "approval", Some("continued"), json!({"decision": "continue"})), agent_row(4, None, json!({}))];
        assert_eq!(waiting_for(&decided, older), Some(WaitKind::Approval), "a decided wait is no wait: only the run's word remains");
        assert_eq!(waiting_for(&decided, None), None);

        let stops: [(&str, Option<&str>, Value); 8] = [
            ("failed: the provider's 429 usage limit", Some("failed"), json!({"error": QUOTA_429})),
            ("failed: the agent's own doing", Some("failed"), json!({"summary": "Agent reported done but changed nothing. Agent summary: done"})),
            ("failed: stalled", Some("failed"), json!({"wait_reason": "stalled for 300 s: no model call or tool result"})),
            ("failed: stopped by a person", Some("failed"), json!({"wait_reason": "stopped by a person"})),
            ("blocked: questions for a person", Some("blocked"), json!({"summary": "Needs a decision.", "open_questions": ["Truncate or wrap?"]})),
            ("budget: its cost ceiling", Some("budget"), json!({"wait_reason": "agent budget reached (50000001 tokens, 12 turns); it was still working; approve to continue, reject to stop"})),
            ("error: its activity could not run", Some("error"), json!({})),
            ("unfinished: its activity died before it could report", None, json!({})),
        ];
        for (what, status, report) in stops {
            let rows = vec![agent_row(1, status, report.clone()), wip(2), wait(3)];
            assert_eq!(waiting_for(&rows, older), Some(WaitKind::Round), "{what}: the rows say a round stopped, the run says approval");
            assert_eq!(waiting_for(&rows, Some(WaitKind::Round)), Some(WaitKind::Round), "{what}: a new execution's own word agrees");
            assert_eq!(waiting_for(&rows, None), Some(WaitKind::Round), "{what}: the rows alone say it");
            assert_eq!(waiting_round(&rows).map(|r| (r.kind.as_str(), r.status.clone())), Some(("agent", status.map(str::to_owned))), "{what}: the row the kind was read from is the stopped one");
        }
        let review_stops = [
            ("failed: the provider's 429", "failed", json!({"summary": format!("review: {QUOTA_429}")})),
            ("failed: stalled", "failed", json!({"wait_reason": "stalled for 300 s: no model call or tool result"})),
            ("failed: its budget", "failed", json!({"wait_reason": "review budget reached (100 tokens, 3 turns); it was still working; a person must decide"})),
            ("unfinished: its activity died", "failed", json!({})),
        ];
        for (what, status, report) in review_stops {
            let mut review = review_row(1, status, 0);
            review.result.as_mut().unwrap()["report"] = report;
            let rows = vec![agent_row(0, Some("done"), json!({})), review, wait(2)];
            assert_eq!(waiting_for(&rows, older), Some(WaitKind::Round), "{what}");
            assert_eq!(waiting_for(&rows, Some(WaitKind::Round)), Some(WaitKind::Round), "{what}");
        }

        let chained = vec![agent_row(1, Some("budget"), json!({"wait_reason": "agent budget reached (1 tokens, 1 turns); it was still working"})), row(2, "approval", Some("continued"), json!({"decision": "continue"})), agent_row(3, Some("failed"), json!({"error": QUOTA_429})), wip(4), wait(5)];
        assert_eq!(waiting_for(&chained, older), Some(WaitKind::Round), "WEA3: its budget was continued, its next round failed on the provider");
        let went_clean = vec![agent_row(1, Some("failed"), json!({"error": QUOTA_429})), row(2, "approval", Some("continued"), json!({"decision": "continue"})), agent_row(3, Some("done"), json!({})), review_row(4, "done", 0), wait(5)];
        assert_eq!(waiting_for(&went_clean, Some(WaitKind::Round)), Some(WaitKind::Approval), "a continued round that ended done and passed its review waits at the landing gate: the rows, not a stale run word, say so");

        let reworking = vec![agent_row(1, Some("done"), json!({})), review_row(2, "done", 1), agent_row(3, None, json!({})), wip(4)];
        assert_eq!(waiting_for(&reworking, None), None);
        let limit = vec![agent_row(1, Some("done"), json!({})), review_row(2, "done", 1), wait(3)];
        assert_eq!(waiting_for(&limit, older), Some(WaitKind::Rework));
        assert_eq!(waiting_for(&limit, Some(WaitKind::Rework)), Some(WaitKind::Rework));
        let rework_stopped = vec![agent_row(1, Some("done"), json!({})), review_row(2, "done", 5), agent_row(3, Some("done"), json!({})), review_row(4, "done", 1), agent_row(5, Some("failed"), json!({"error": QUOTA_429})), wip(6), wait(7)];
        assert_eq!(waiting_for(&rework_stopped, older), Some(WaitKind::Round), "the last round row is the rework that failed, not the blocking review before it");

        let clean = clean_review_rows(1);
        assert_eq!(waiting_for(&clean, older), Some(WaitKind::Approval));
        assert_eq!(waiting_for(&clean, None), Some(WaitKind::Approval), "a run that says nothing (before the continue rule) takes the approve, as its waits always did");
        let again = vec![agent_row(1, Some("done"), json!({})), review_row(2, "done", 0), row(3, "approval", Some("approved"), json!({"decision": "approve"})), row(4, "rebase", Some("conflict"), json!({})), wait(5)];
        assert_eq!(waiting_for(&again, Some(WaitKind::Approval)), Some(WaitKind::Approval), "an older run's word still says the landing gate");
        assert_eq!(waiting_for(&again, Some(WaitKind::Rebase)), Some(WaitKind::Rebase), "and a new run says the rebase conflict of its own (261204-f1WE)");
        let after_resolution = vec![
            agent_row(1, Some("done"), json!({})), review_row(2, "done", 0), row(3, "approval", Some("approved"), json!({"decision": "approve"})),
            row(4, "rebase", Some("conflict"), json!({})), row(5, "approval", Some("continued"), json!({"decision": "continue"})),
            agent_row(6, Some("done"), json!({})), row(7, "verify:tests", Some("green"), json!({"verdict": "green"})), review_row(8, "done", 0), wait(9),
        ];
        assert_eq!(waiting_for(&after_resolution, Some(WaitKind::Rebase)), Some(WaitKind::Rebase), "the run's rebase word wins over the resolution round's clean review");

        let no_reviewer = vec![agent_row(1, Some("done"), json!({})), row(2, "verify:tests", Some("green"), json!({"verdict": "green"})), wait(3)];
        assert_eq!(waiting_for(&no_reviewer, Some(WaitKind::Approval)), Some(WaitKind::Approval));
        assert_eq!(waiting_for(&no_reviewer, None), Some(WaitKind::Approval), "no run word: the landing gate, as a run that says nothing always took it");
        let red_at_limit = vec![agent_row(1, Some("done"), json!({})), row(2, "verify:tests", Some("red"), json!({"verdict": "red"})), wait(3)];
        assert_eq!(waiting_for(&red_at_limit, Some(WaitKind::Rework)), Some(WaitKind::Rework), "a new execution: the limit, continue runs one more rework round");
        assert_eq!(waiting_for(&red_at_limit, older), Some(WaitKind::Approval), "an older execution: its rule lands on an approve there, as its history recorded");
    }

    #[test]
    fn the_list_row_carries_the_decision_it_waits_on() {
        let decl = declaration(DECLARATION);
        let t = task_row("261205-aJ0x");
        let listed = row_view(&t, "awaiting_ruling", None, None, &clean_review_rows(1), Some(&decl), None, None, false);
        let a = &listed.view["approval"];
        assert_eq!(a["required"], json!(true), "quickdev approves landing: the row says so: {a}");
        assert_eq!(a["waiting"], json!(true), "the run is in awaiting_ruling: the row waits");
        assert_eq!(a["waiting_for"], json!("approval"), "a clean review takes the approve");
        assert_eq!(a["decision"], Value::Null, "nobody has decided yet");
        assert_eq!(a["changes"], json!([]), "the list row carries no diff");
        assert_eq!(a["verifications"], json!([{"id": "tests", "repo": "app", "round": 1, "status": "green", "findings": [], "error": null, "reason": null, "runtime": null, "sandbox": null}]));
        let acts = vec![row(1, "verify:tests", Some("green"), json!({"verdict": "green", "repo": "app", "runtime": "host", "sandbox": {"profile": "/runs/t/run/state/verify-tests-control/sandbox.sb", "permission": "workspace-write", "launcher": "/usr/bin/sandbox-exec"}}))];
        let hosted = row_view(&t, "awaiting_ruling", None, None, &acts, Some(&decl), None, None, false);
        assert_eq!(hosted.view["approval"]["verifications"][0]["runtime"], json!("host"), "the row says where the check ran");
        assert_eq!(hosted.view["approval"]["verifications"][0]["sandbox"]["permission"], json!("workspace-write"), "…and that a host run was in a sandbox profile");
        assert_eq!(hosted.view["approval"]["verifications"][0]["round"], json!(1), "and the round it belongs to");
        assert_eq!(listed.view["reason"], Value::Null, "a clean approval is no reason: the rail says the wait itself");
        assert_eq!(serde_json::to_value(&listed.approval).unwrap(), *a);

        let ticket = merge_ticket_row("261205-mErG");
        let acts = vec![row(1, "verify:tests", Some("green"), json!({"verdict": "green"})), wait(2)];
        let merge = row_view(&ticket, "awaiting_ruling", None, None, &acts, Some(&decl), None, None, false);
        assert_eq!(merge.view["approval"]["waiting_for"], json!("approval"), "the merge ticket's wait: {}", merge.view["approval"]);
        assert!(merge.approval.required && merge.approval.waiting);
        assert_eq!(merge.approval.decision, None);

        let red = vec![agent_row(1, Some("done"), json!({})), row(2, "verify:tests", Some("red"), json!({"verdict": "red", "findings": [{"title": "the gate is red", "blocking": true}]})), review_row(3, "done", 0), wait(4)];
        let shown = row_view(&t, "awaiting_ruling", None, None, &red, Some(&decl), None, None, false);
        let checks = shown.view["approval"]["verifications"].as_array().cloned().unwrap_or_default();
        assert_eq!(checks.len(), 1, "one check on the row: {checks:?}");
        assert_eq!(checks[0]["status"], json!("red"), "the row carries the check's status: {:?}", checks[0]);
        assert_eq!(checks[0]["repo"], json!("app"), "and the repository its item declares");
        assert!(!checks[0]["findings"].as_array().unwrap().is_empty(), "with the findings it reported");
    }

    #[test]
    fn a_verification_row_says_the_round_it_belongs_to() {
        let decl = declaration(DECLARATION);
        let t = task_row("261211-bynL");
        let mut first = agent_row(1, Some("done"), json!({}));
        first.round = Some(1);
        let mut second = agent_row(3, Some("done"), json!({}));
        second.round = Some(2);
        let rows = vec![
            first,
            row(2, "verify:tests", Some("red"), json!({"verdict": "red"})),
            second,
            row(4, "verify:tests", Some("green"), json!({"verdict": "green"})),
        ];
        let shown = row_view(&t, "awaiting_ruling", None, None, &rows, Some(&decl), None, None, false);
        let checks = shown.view["approval"]["verifications"].as_array().cloned().unwrap_or_default();
        assert_eq!(checks.iter().map(|c| (c["id"].as_str().unwrap_or("").to_owned(), c["round"].as_i64())).collect::<Vec<_>>(), vec![("tests".to_owned(), Some(1)), ("tests".to_owned(), Some(2))], "each row names the agent round whose work it verifies: {checks:?}");

        let mut alone = agent_row(1, Some("done"), json!({}));
        alone.round = Some(3);
        let third = row_view(&t, "awaiting_ruling", None, None, &[alone, row(2, "verify:tests", Some("green"), json!({"verdict": "green"}))], Some(&decl), None, None, false);
        assert_eq!(third.view["approval"]["verifications"][0]["round"], json!(3), "the round is the agent row's own number");

        let ticket = merge_ticket_row("261211-mErG");
        let merge = row_view(&ticket, "awaiting_ruling", None, None, &[row(1, "verify:tests", Some("green"), json!({"verdict": "green"})), wait(2)], Some(&decl), None, None, false);
        assert_eq!(merge.view["approval"]["verifications"][0]["round"], json!(1), "a ticket with no agent round verifies in round 1");

        let mut resumed = agent_row(3, Some("error"), json!({}));
        resumed.round = Some(2);
        let mut again = agent_row(5, None, json!({}));
        again.round = Some(3);
        let rows = vec![
            agent_row(1, Some("done"), json!({})),
            row(2, "verify:tests", Some("red"), json!({"verdict": "red"})),
            resumed,
            row(4, "verify:hosted", Some("green"), json!({"verdict": "green"})),
            again,
            row(6, "verify:hosted", Some("green"), json!({"verdict": "green"})),
        ];
        let shown = row_view(&t, "running", None, None, &rows, Some(&decl), None, None, false);
        let checks = shown.view["approval"]["verifications"].as_array().cloned().unwrap_or_default();
        assert_eq!(checks.iter().map(|c| (c["id"].as_str().unwrap_or("").to_owned(), c["round"].as_i64())).collect::<Vec<_>>(), vec![("tests".to_owned(), Some(1)), ("hosted".to_owned(), Some(1)), ("hosted".to_owned(), Some(1))], "a round an interruption stopped and the resume that followed start no measuring: the rows the host wrote late are the measuring that was already running (261214-GADg): {checks:?}");
    }

    #[test]
    fn a_task_on_a_workflow_this_control_plane_does_not_know_is_refused_by_name() {
        let decl = declaration(NEWER_DECLARATION);
        let e = choose_workflow(&decl, Some("merge")).unwrap_err();
        assert_eq!((e.status, e.code), (StatusCode::BAD_REQUEST, "task-refused"));
        let v = crate::version();
        assert!(e.message.contains("workflow \"merge\"") && e.message.contains("builtin.release-check") && e.message.contains(&format!("this control plane ({v}) does not know")) && e.message.contains("needs a newer release"), "{}", e.message);
        assert!(choose_workflow(&decl, Some("quickdev")).is_ok(), "a workflow this control plane knows is chosen");
        assert!(choose_workflow(&decl, Some("nope")).unwrap_err().message.contains("is not defined in the project file"));

        let mut only = declaration(NEWER_DECLARATION);
        only.project.workflows.remove("quickdev");
        let e = choose_workflow(&only, None).unwrap_err();
        assert!(e.message.contains("only workflow \"merge\"") && e.message.contains("needs a newer release"), "the project's only workflow, unnamed in the request, is refused by name too: {}", e.message);

        let other = declaration(&NEWER_DECLARATION.replace("builtin.release-check", "other"));
        let e = choose_workflow(&other, Some("merge")).unwrap_err();
        assert!(e.message.contains("is defined as \"other\"") && e.message.contains("builtin.land-only"), "a definition that is no built-in keeps its refusal: {}", e.message);
    }

    #[test]
    fn the_task_view_says_a_task_is_queued_and_where_it_stands_in_the_line() {
        let t = task_row("261208-slot");
        let mut slot = row(1, "slot", None, json!({"round": 1, "running": 3, "max": 3, "place": 2, "since": "2026-12-08T20:14:00Z"}));
        slot.reason = Some("queued since 20:14: 3 running, at most 3 · 2nd in line".into());
        let listed = row_view(&t, "running", None, None, &[slot], None, None, None, false);
        let reason = "queued since 20:14: 3 running, at most 3 · 2nd in line";
        assert_eq!(listed.view["state"], json!("queued"), "a task with an open slot row is queued, from the row: {}", listed.view);
        assert_eq!(
            (listed.view["slot"]["waiting"].clone(), listed.view["slot"]["running"].clone(), listed.view["slot"]["max"].clone(), listed.view["slot"]["place"].clone(), listed.view["slot"]["since"].clone()),
            (json!(true), json!(3), json!(3), json!(2), json!("2026-12-08T20:14:00Z")),
            "the row's own result says what holds it, in what order, and since when: {}",
            listed.view
        );
        assert_eq!(listed.view["slot"]["reason"], json!(reason));
        assert_eq!((listed.view["reason"].clone(), listed.view["detail"].clone()), (json!(reason), json!(reason)), "the row says what it waits for: {}", listed.view);
        assert_eq!(listed.approval.waiting, false, "a queued task waits for a slot, not for a person");
        let wf = Some(json!({"state": "queued", "detail": reason, "slot": reason}));
        let listed = row_view(&t, "queued", None, wf.as_ref(), &[], None, None, None, false);
        assert_eq!((listed.view["state"].clone(), listed.view["slot"]["reason"].clone()), (json!("queued"), json!(reason)), "the run's own word is enough while the row is not read: {}", listed.view);
        let listed = row_view(&t, "awaiting_ruling", None, None, &[row(1, "slot", None, json!({"running": 3, "max": 3}))], None, None, None, false);
        assert_eq!(listed.view["state"], json!("awaiting_ruling"), "a wait for a person is not a queue: {}", listed.view);
        assert!(listed.approval.waiting, "…and its approval still waits");
    }

    #[test]
    fn the_ledger_fallback_reads_an_open_slot_row_as_queued_and_a_closed_one_as_it_did() {
        assert_eq!(ledger_state(Some(&row(1, "slot", None, json!({})))), "queued", "the ledger says a task with an open slot row is queued, as the run's own word does");
        assert_eq!(ledger_state(Some(&row(1, "slot", Some("started"), json!({})))), "running", "a slot that started is not a wait");
        assert_eq!((ledger_state(None), ledger_state(Some(&row(1, "agent", None, json!({}))))), ("pending", "running"), "the other states are unchanged");
        assert_eq!(ledger_state(Some(&row(1, "close", Some("completed"), json!({})))), "closed");
    }

    #[test]
    fn the_project_and_task_views_say_what_the_declaration_names_that_this_control_plane_does_not_know() {
        let decl = declaration(NEWER_DECLARATION);
        let v = crate::version();
        let view = project_view(&decl);
        assert_eq!(view["warnings"], json!([
            format!("workflow merge: not known to this control plane ({v}); needs a newer release"),
            format!("verification x-check: not known to this control plane ({v}); needs a newer release"),
            format!("verification gateway-check: not known to this control plane ({v}); needs a newer release"),
        ]));
        assert_eq!(view["project"]["workflows"]["merge"]["disabled"], json!(true), "the entry itself says it is disabled: {}", view["project"]["workflows"]);
        assert_eq!(view["project"]["verifications"][1]["disabled"], json!(true));
        assert!(view["project"]["workflows"]["quickdev"].get("disabled").is_none() && view["project"]["verifications"][0].get("disabled").is_none(), "a known entry carries no flag");
        assert_eq!(project_view(&declaration(DECLARATION))["warnings"], json!([]), "a declaration this control plane knows warns nobody");

        let mut t = task_row("261205-CVaY");
        t.workflow = "merge".into();
        t.worktrees = json!([{"repo": "app", "branch": "main", "base_commit": "b", "commit": null}]);
        let mut not_run = row(2, "verify:x-check", Some("not-run"), json!({"verdict": "not-run", "unknown": true, "repo": "app"}));
        not_run.reason = Some("not run: unknown to this control plane".into());
        let listed = row_view(&t, "closed", None, None, &[not_run], Some(&decl), None, None, false);
        assert_eq!(listed.view["warnings"], json!([
            format!("workflow merge: not known to this control plane ({v}); needs a newer release"),
            format!("verification x-check: not known to this control plane ({v}); needs a newer release"),
        ]), "the task's workflow and the items its worktrees would run: {}", listed.view["warnings"]);
        let checks = listed.view["approval"]["verifications"].as_array().cloned().unwrap();
        assert_eq!((checks[0]["status"].clone(), checks[0]["reason"].clone()), (json!("not-run"), json!("not run: unknown to this control plane")), "the item is recorded as not run, never green: {checks:?}");

        let mut t2 = task_row("261205-CVaY-2");
        t2.worktrees = json!([]);
        let listed = row_view(&t2, "running", None, None, &[], Some(&decl), None, None, false);
        assert_eq!(listed.view["warnings"], json!([format!("verification x-check: not known to this control plane ({v}); needs a newer release")]), "a `*` item is every task's; one for a repository the task has no worktree of is not: {}", listed.view["warnings"]);
        assert!(row_view(&task_row("261205-CVaY-3"), "running", None, None, &[], Some(&declaration(DECLARATION)), None, None, false).view.get("warnings").is_none(), "nothing to say, no field");
        assert!(row_view(&task_row("261205-CVaY-4"), "running", None, None, &[], None, None, None, false).view.get("warnings").is_none(), "no project read, no warning");
    }

    #[test]
    fn a_task_row_says_its_landing_could_not_bring_the_main_checkout_along_and_how_far_behind_it_is() {
        let mut t = task_row("261210-KHH6");
        t.worktrees = json!([{"repo": "app", "branch": "main", "base_commit": "b", "commit": null}]);
        let warning = "main checkout NOT refreshed: the checkout has uncommitted work (staged and unstaged changes); the checkout is 2 landing(s) behind; run `git -C /w/app reset --hard main` after checking `git status`";
        let left_alone = row(1, "land", Some("green"), json!({
            "kind": "land", "status": "green", "repo": "app", "commit": "c",
            "main_checkout": "/w/app left alone: the checkout has uncommitted work (staged and unstaged changes)",
            "main_checkout_warning": warning,
        }));
        let listed = row_view(&t, "closed", None, None, &[left_alone.clone()], None, None, None, false);
        assert_eq!(listed.view["warnings"], json!([format!("app: {warning}")]), "the row says it without the project being read: {}", listed.view["warnings"]);

        let refreshed = row(2, "land", Some("green"), json!({"kind": "land", "status": "green", "repo": "app", "main_checkout": "/w/app refreshed to abc"}));
        let listed = row_view(&t, "closed", None, None, &[left_alone, refreshed], None, None, None, false);
        assert!(listed.view.get("warnings").is_none(), "a repaired checkout is no warning: {}", listed.view);

        let other = row(3, "land", Some("green"), json!({"kind": "land", "status": "green", "repo": "lib", "main_checkout_warning": warning}));
        let listed = row_view(&t, "closed", None, None, &[other], None, None, None, false);
        assert_eq!(listed.view["warnings"], json!([format!("lib: {warning}")]), "{}", listed.view["warnings"]);

        let merged = row(4, "merge", Some("green"), json!({"kind": "merge", "status": "green", "repos": [{"repo": "app", "commit": "c"}], "main_checkouts": [{"repo": "app", "warning": warning}]}));
        let listed = row_view(&t, "closed", None, None, &[merged], None, None, None, false);
        assert_eq!(listed.view["warnings"], json!([format!("app: {warning}")]), "a merge says it too: {}", listed.view["warnings"]);

        let repaired = row(5, "merge", Some("green"), json!({"kind": "merge", "status": "green", "repos": [{"repo": "app", "commit": "c"}], "main_checkouts": [{"repo": "app", "warning": null}]}));
        let land_then_merge = row(6, "land", Some("green"), json!({"kind": "land", "status": "green", "repo": "app", "main_checkout_warning": warning}));
        let listed = row_view(&t, "closed", None, None, &[land_then_merge, repaired], None, None, None, false);
        assert!(listed.view.get("warnings").is_none(), "a merge that repaired the checkout clears the land's warning: {}", listed.view);

        let merge_then_land = row(8, "land", Some("green"), json!({"kind": "land", "status": "green", "repo": "app", "main_checkout": "/w/app refreshed to abc"}));
        let merged_first = row(7, "merge", Some("green"), json!({"kind": "merge", "status": "green", "repos": [{"repo": "app", "commit": "c"}], "main_checkouts": [{"repo": "app", "warning": warning}]}));
        let listed = row_view(&t, "closed", None, None, &[merged_first, merge_then_land], None, None, None, false);
        assert!(listed.view.get("warnings").is_none(), "a land after the merge that repaired the checkout clears the merge's warning: {}", listed.view);

        let bot = row(9, "land", Some("green"), json!({
            "kind": "land", "status": "green", "repo": "app", "branch": "bot/nightwatch",
            "main_checkout": "/w/app left alone: not on branch bot/nightwatch (detached or on another branch)",
            "main_checkout_warning": "main checkout NOT refreshed: not on branch bot/nightwatch (detached or on another branch); run `git -C /w/app reset --hard bot/nightwatch` after checking `git status`",
        }));
        let listed = row_view(&t, "closed", None, None, &[bot], None, None, None, false);
        assert!(listed.view.get("warnings").is_none(), "a landing on a branch the main checkout does not hold is no warning, whatever the row says: {}", listed.view);

        let refused = row(10, "land", Some("green"), json!({"kind": "land", "status": "green", "repo": "app", "main_checkout_warning": warning}));
        let untouched = row(11, "land", Some("green"), json!({"kind": "land", "status": "green", "repo": "app", "main_checkout_not_on_branch": true}));
        let listed = row_view(&t, "closed", None, None, &[refused, untouched], None, None, None, false);
        assert_eq!(listed.view["warnings"], json!([format!("app: {warning}")]), "a landing that never looked at the checkout leaves the refusal standing: {}", listed.view["warnings"]);
    }

    #[test]
    fn a_stopped_round_in_the_list_carries_what_stopped_it() {
        let decl = declaration(DECLARATION);
        let t = task_row("261205-aJ0x");
        let rows = vec![agent_row(1, Some("failed"), json!({"error": QUOTA_429, "cause": "infrastructure", "reset_at": "2026-12-04 06:26:18"})), row(2, "preserve_wip", Some("kept"), json!({})), wait(3)];
        let listed = row_view(&t, "awaiting_ruling", None, None, &rows, Some(&decl), None, None, false);
        let a = &listed.view["approval"];
        assert_eq!(a["waiting"], json!(true));
        assert_eq!(a["waiting_for"], json!("round"), "the rows say a round stopped: continue, never an approve");
        assert_eq!(a["stop"], json!({"class": "infrastructure", "reset_at": "2026-12-04 06:26:18"}), "with the stop the row reads");
        assert_eq!(a["changes"], json!([]), "the list carries no diff");
        assert_eq!(listed.approval.stop.as_ref().map(|s| s.class.as_str()), Some("infrastructure"));
    }

    #[test]
    fn the_list_carries_no_changes_while_the_detail_does() {
        let f = round_fixture("api-approval-changes");
        std::fs::write(f.wt.join("f"), "one\ntwo\n").unwrap();
        let g = |a: &[&str]| crate::project::git(&f.wt, a).unwrap();
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "two"]);
        let t = f.store.task(&f.task).unwrap().unwrap();
        let loaded = load_project(&f.store, "demo").expect("the project loads from its workspace");
        let acts = clean_review_rows(1);

        let list = row_view(&t, "awaiting_ruling", None, None, &acts, Some(&loaded), None, None, false);
        let detail = row_view(&t, "awaiting_ruling", None, None, &acts, Some(&loaded), None, None, true);
        assert_eq!(list.view["approval"]["changes"], json!([]), "the list row carries no diff: {}", list.view["approval"]);
        let changes = detail.view["approval"]["changes"].as_array().cloned().unwrap_or_default();
        assert_eq!(changes.len(), 1, "the detail carries it: {}", detail.view["approval"]);
        assert_eq!((changes[0]["repo"].clone(), changes[0]["additions"].clone(), changes[0]["deletions"].clone()), (json!("app"), json!(2), json!(1)), "`one` became two lines");
        let (mut a, mut b) = (list.view["approval"].clone(), detail.view["approval"].clone());
        a["changes"] = Value::Null;
        b["changes"] = Value::Null;
        assert_eq!(a, b, "the list and the detail differ only in the diff");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[tokio::test]
    async fn a_failed_agent_round_is_a_stopped_round_on_an_older_execution_too() {
        let rows = vec![
            agent_row(1, Some("failed"), json!({"error": QUOTA_429, "cause": "infrastructure", "reset_at": "2026-12-04 06:26:18"})),
            row(2, "preserve_wip", Some("kept"), json!({})),
            wait(3),
        ];
        let kind = waiting_for(&rows, run_says(OLDER_RUN));
        assert_eq!(kind, Some(WaitKind::Round), "the rows say a round stopped, whatever the run calls its wait");
        assert!(decision_refusal("261203-rytB", "continue", kind).is_none(), "continue is accepted: the next round runs from the kept worktree");
        assert!(decision_refusal("261203-rytB", "reject", kind).is_none(), "and a reject still ends it");
        let e = decision_refusal("261203-rytB", "approve", kind).expect("an approve lands, and nothing here was reviewed");
        assert_eq!((e.status, e.code), (StatusCode::CONFLICT, "task-not-reviewed"));
        assert_eq!(e.message, NOT_REVIEWED);
        let body = response_json(e.response()).await;
        assert_eq!((body["error"].as_str(), body["message"].as_str()), (Some("task-not-reviewed"), Some(NOT_REVIEWED)));
        let stopped = waiting_round(&rows).expect("the stopped round's row");
        let cause = stopped_cause(stopped);
        assert_eq!(cause, stop_cause("failed", &json!({"error": QUOTA_429})), "read from the report, so a row written before the cause was recorded says it too");
        assert_eq!((cause.class.as_str(), cause.reset_at.as_deref()), ("infrastructure", Some("2026-12-04 06:26:18")));
        assert_eq!(serde_json::to_value(&cause).unwrap(), json!({"class": "infrastructure", "reset_at": "2026-12-04 06:26:18"}), "as the task view carries it");

        let mut interrupted = row(1, "agent", Some("error"), json!({"interrupted": true, "cause": "infrastructure", "interrupted_by": "serve start"}));
        interrupted.reason = Some("interrupted: the control plane restarted while the round ran (the serve process changed) (cause: infrastructure)".into());
        let rows = vec![interrupted.clone(), row(2, "preserve_wip", Some("kept"), json!({})), wait(3)];
        let kind = waiting_for(&rows, Some(WaitKind::Round));
        assert_eq!(kind, Some(WaitKind::Round));
        assert!(decision_refusal("261203-0BpT", "continue", kind).is_none(), "continue is accepted");
        assert!(decision_refusal("261203-0BpT", "approve", kind).is_some(), "an approve is refused: nothing was reviewed");
        let cause = stopped_cause(&interrupted);
        assert_eq!(cause, StopCause { class: RoundCause::Infrastructure, reset_at: None, quota: false }, "the class on the row says it was infrastructure");
        let broke = agent_row(1, Some("failed"), json!({"error": "agent: sse error: interrupted", "cause": "infrastructure"}));
        assert_eq!(stopped_cause(&broke).class, RoundCause::Infrastructure);
    }

    #[tokio::test]
    async fn a_blocking_review_refuses_both_decisions_by_name_while_it_is_reworked_and_only_continues_at_the_limit() {
        let reworking = vec![agent_row(1, Some("done"), json!({})), review_row(2, "done", 1), agent_row(3, None, json!({})), row(4, "preserve_wip", Some("kept"), json!({}))];
        assert_eq!(waiting_for(&reworking, None), None, "nothing waits while the rework round runs");
        for who in ["approve", "continue"] {
            let e = not_waiting_refusal("261203-blocking", who, "rework", true);
            assert_eq!((e.status, e.code), (StatusCode::CONFLICT, "task-not-waiting-for-approval"));
            assert_eq!(e.message, format!("cannot {who} task 261203-blocking: the task is rework, not waiting for approval"), "both refused, each with the named reason");
        }

        let limit = vec![agent_row(1, Some("done"), json!({})), review_row(2, "done", 1), wait(3)];
        let kind = waiting_for(&limit, run_says(OLDER_RUN));
        assert_eq!(kind, Some(WaitKind::Rework), "the rows say the limit, whatever the older run calls it");
        let e = decision_refusal("261203-limit", "approve", kind).expect("nothing lands while a finding blocks");
        assert_eq!((e.status, e.code), (StatusCode::CONFLICT, "review-still-blocking"));
        assert_eq!(e.message, REVIEW_STILL_BLOCKING);
        assert!(decision_refusal("261203-limit", "continue", kind).is_none(), "one more rework round is the way on");
        assert!(decision_refusal("261203-limit", "reject", kind).is_none());
    }

    #[test]
    fn the_agent_route_patterns_register_without_a_conflict() {
        let _: Router<()> = Router::new()
            .route("/v1/agent/tasks", any(|| async {}))
            .route("/v1/agent/tasks/{id}", any(|| async {}))
            .route("/v1/agent", any(|| async {}))
            .route("/v1/agent/{*rest}", any(|| async {}));
    }

    #[test]
    fn a_tasks_reason_is_the_wait_it_is_on_now() {
        let stops: Vec<(&str, crate::store::ActivityRow, Option<&str>)> = vec![
            ("failed", agent_row(1, Some("failed"), json!({"summary": "the model call died"})), Some("this round did not finish: the model call died")),
            (
                "stalled",
                agent_row(1, Some("failed"), json!({"wait_reason": "stalled for 300 s: no model call or tool result"})),
                Some("this round did not finish: stalled for 300 s: no model call or tool result"),
            ),
            (
                "budget",
                agent_row(1, Some("budget"), json!({"wait_reason": "agent budget reached (50,038,219 tokens, 12 turns); continue to resume the round, reject to stop"})),
                Some("agent budget reached (50,038,219 tokens, 12 turns); continue to resume the round, reject to stop"),
            ),
            ("blocked", agent_row(1, Some("blocked"), json!({"summary": "Needs a decision."})), Some("Needs a decision.")),
            (
                "blocked with questions",
                agent_row(1, Some("blocked"), json!({"summary": "Needs a decision.", "open_questions": ["Truncate or wrap?"]})),
                Some("Needs a decision.\nOpen questions:\n- Truncate or wrap?"),
            ),
            ("could not run", agent_row(1, Some("error"), json!({"error": "the container died"})), Some("the container died")),
            ("died before it reported", agent_row(1, None, json!({})), None),
        ];
        for (what, stop, expected) in stops {
            assert_eq!(task_reason(&[stop, wait(2)]).as_deref(), expected, "{what}");
        }

        let mut failed_review = review_row(1, "failed", 0);
        failed_review.result.as_mut().unwrap()["report"] = json!({"summary": "the reviewer's model connection broke"});
        assert_eq!(
            task_reason(&[agent_row(0, Some("done"), json!({})), failed_review, wait(2)]).as_deref(),
            Some("the review did not finish: the reviewer's model connection broke"),
        );

        let mut land = row(1, "land", Some("error"), json!({"status": "error", "error": "not a fast-forward"}));
        land.reason = Some("not a fast-forward".into());
        assert_eq!(task_reason(&[land.clone(), wait(2)]).as_deref(), Some("not a fast-forward"));
        let mut rebase = row(1, "rebase", Some("conflict"), json!({"outcome": "conflict"}));
        rebase.reason = Some("rebase conflict on main (onto abc): calc.py".into());
        assert_eq!(task_reason(&[rebase, wait(2)]).as_deref(), Some("rebase conflict on main (onto abc): calc.py"));

        assert_eq!(task_reason(&clean_review_rows(1)), None, "a clean approval is no reason");
        assert_eq!(task_reason(&[]), None);

        let close = row(9, "close", Some("canceled"), json!({"reason": "rejected by the person"}));
        assert_eq!(task_reason(&[land, close]).as_deref(), Some("rejected by the person"));
    }

    #[test]
    fn a_blocked_round_keeps_the_open_questions_it_stopped_for() {
        let report = json!({"summary": "Needs a decision.", "open_questions": ["Truncate or wrap?", "Or the second line?"]});
        let mut sentence = wait(2);
        sentence.reason = Some(
            "run_agent ended with status \"blocked\": Needs a decision. (cause: agent)\nOpen questions:\n- Truncate or wrap?\n- Or the second line?"
                .into(),
        );
        for (what, approval) in [("with the wait's sentence", sentence), ("without one", wait(2))] {
            let reason = task_reason(&[agent_row(1, Some("blocked"), report.clone()), approval]).unwrap_or_else(|| panic!("{what}: a blocked round says what it stopped for"));
            assert!(reason.starts_with("Needs a decision."), "{what}: the summary comes first: {reason}");
            assert_eq!(reason.matches("Open questions:").count(), 1, "{what}: one label: {reason}");
            assert_eq!(reason.matches("\n- ").count(), 2, "{what}: one line per question: {reason}");
            assert!(reason.contains("\n- Truncate or wrap?"), "{what}: {reason}");
            assert!(reason.contains("\n- Or the second line?"), "{what}: {reason}");
        }
        let mut quiet = wait(2);
        quiet.reason = Some("run_agent ended with status \"blocked\" without a report\nOpen questions:\n- Truncate or wrap?".into());
        let reason = task_reason(&[agent_row(1, Some("blocked"), json!({"open_questions": ["Truncate or wrap?"]})), quiet]).expect("the wait's words are still there");
        assert!(reason.contains("\n- Truncate or wrap?"), "{reason}");
    }

    #[test]
    fn a_budget_stop_superseded_by_a_continue_and_a_clean_review_is_not_shown_again() {
        let mut old_wait = decided(2, "continue");
        old_wait.reason = Some("agent budget reached (50,038,219 tokens, 12 turns); continue to resume the round, reject to stop".into());
        let rows = vec![
            agent_row(1, Some("budget"), json!({"wait_reason": "agent budget reached (50,038,219 tokens, 12 turns); continue to resume the round, reject to stop"})),
            old_wait,
            agent_row(3, Some("done"), json!({"summary": "did it"})),
            row(4, "verify:tests", Some("green"), json!({"verdict": "green"})),
            row(5, "verify:frontmatter", Some("green"), json!({"verdict": "green"})),
            row(6, "verify:no-secrets", Some("green"), json!({"verdict": "green"})),
            review_row(7, "done", 0),
            wait(8),
        ];
        assert_eq!(task_reason(&rows), None, "the budget stop was superseded; nothing recounts it");
        assert_eq!(waiting_for(&rows, Some(WaitKind::Approval)), Some(WaitKind::Approval), "the task waits at the landing gate");
        assert!(rows[0].result.as_ref().and_then(|r| r.get("report")).and_then(|r| r.get("wait_reason")).is_some(), "the rows still carry the history");
    }

    #[test]
    fn a_failed_review_after_a_blocking_one_says_it_did_not_finish_not_that_it_blocks() {
        let first = review_row(2, "done", 1);
        let mut answer = agent_row(3, Some("done"), json!({"finding_answers": [{"title": "finding 0", "disposition": "fixed", "reason": "did it"}]}));
        answer.result.as_mut().unwrap()["rework"] = json!(true);
        let mut failed = review_row(4, "failed", 0);
        failed.result.as_mut().unwrap()["report"] = json!({"summary": "the review ran out of time"});
        let rows = vec![agent_row(1, Some("done"), json!({})), first, answer, failed, wait(5)];
        assert_eq!(waiting_for(&rows, Some(WaitKind::Approval)), Some(WaitKind::Round), "nothing was judged: the wait is a round's");
        let reason = task_reason(&rows).expect("the failed review says why");
        assert_eq!(reason, "the review did not finish: the review ran out of time");
        assert!(!reason.contains("blocking"), "it never inherits the blocking round's sentence: {reason}");
        let view = crate::review::review_view(&rows);
        assert_eq!(view.blocking_now, 0, "a round that did not finish reports no blocking finding");
        assert_eq!(view.findings[0].disposition.as_deref(), Some("fixed"), "the rework's answer to the earlier finding still clears it");
    }

    #[test]
    fn a_failed_round_after_a_budget_stop_says_its_own_words() {
        let budget = "agent budget reached (50,038,219 tokens, 12 turns); continue to resume the round, reject to stop";
        let mut old_wait = decided(2, "continue");
        old_wait.reason = Some(budget.into());
        let mut failed = agent_row(3, Some("failed"), json!({"error": "the model call died"}));
        failed.reason = Some("the model call died".into());
        let rows = vec![agent_row(1, Some("budget"), json!({"wait_reason": budget})), old_wait, failed, wait(4)];
        let reason = task_reason(&rows).expect("the failed round says why");
        assert_eq!(reason, "this round did not finish: the model call died");
        assert!(!reason.contains("budget"), "it never inherits the superseded budget sentence: {reason}");
        assert_eq!(waiting_for(&rows, Some(WaitKind::Approval)), Some(WaitKind::Round), "the wait is the failed round's, not an approval");
    }

    #[test]
    fn the_task_list_and_the_one_task_agree_on_the_reason_and_detail() {
        let t = task_row("261204-TBbE");
        let wf = Some(json!({"state": "awaiting_ruling", "detail": "waiting for approval"}));
        let mut conflict = row(4, "rebase", Some("conflict"), json!({"outcome": "conflict"}));
        conflict.reason = Some("rebase conflict on main (onto 73fcef7): ui/core/src/strings.rs; the worktree was restored to the approved commit c636f1e".into());
        let acts = vec![agent_row(1, Some("done"), json!({})), review_row(2, "done", 0), decided(3, "approve"), conflict, wait(5)];
        let listed = session_task_row(&t, "awaiting_ruling", wf.as_ref(), &acts);
        let shown = session_task_view(&t, "awaiting_ruling", wf.as_ref(), &acts);
        assert!(listed["reason"].as_str().is_some_and(|r| r.contains("rebase conflict on main")), "the list names the current wait: {listed}");
        for field in ["id", "state", "detail", "reason", "resuming"] {
            assert_eq!(listed.get(field), shown.get(field), "the two views disagree on {field}");
        }
        assert_eq!(listed["detail"], shown["detail"], "the workflow's detail says the same in both");
        assert_eq!(listed["reason"], shown["reason"], "one reason, two endpoints");
    }

    #[test]
    fn a_continued_budget_stop_that_ended_clean_is_an_approval_wait_with_no_reason() {
        let d = crate::test_dir("api-reason-approval-clean");
        let store = Store::open(&d).unwrap();
        let id = "261204-JnOy";
        store.insert_task(&TaskRow {
            id: id.into(), project: "demo".into(), created_by: "host".into(), owner: None, created_at: crate::store::now(),
            tags: json!([]), title: "t".into(), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}),
            workflow: "quickdev".into(), workflow_id: None,
            worktrees: json!([]), rounds: 1, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        }).unwrap();
        let add = |kind: &str, round: Option<i64>, status: &str, result: Value| {
            let row = store.start_activity(id, kind, round).unwrap();
            store.finish_activity(row, 1.0, status, None, None).unwrap();
            store.set_activity_result(row, &result).unwrap();
        };
        add("agent", Some(1), "budget", json!({"status": "budget", "report": {"wait_reason": "agent budget reached (50,038,219 tokens, 12 turns); continue to resume the round, reject to stop"}}));
        let continued = store.start_activity(id, "approval", Some(1)).unwrap();
        store.finish_activity(continued, 0.0, "continued", None, None).unwrap();
        store.set_activity_result(continued, &json!({"decision": "continue"})).unwrap();
        add("agent", Some(2), "done", json!({"status": "done", "report": {"summary": "did it"}}));
        for item in ["tests", "frontmatter", "no-secrets"] {
            store.finish_activity(store.start_activity(id, &format!("verify:{item}"), None).unwrap(), 1.0, "green", None, None).unwrap();
        }
        add("review", Some(1), "done", json!({"kind": "review", "status": "done", "blocking": 0, "findings": []}));
        store.start_activity(id, "approval", Some(2)).unwrap();
        let acts = store.activities_of(id).unwrap();
        assert_eq!(task_reason(&acts), None, "the budget stop is history; the approval wait has no reason");
        assert_eq!(waiting_for(&acts, Some(WaitKind::Approval)), Some(WaitKind::Approval), "the state is the landing approval");
        let t = store.task(id).unwrap().unwrap();
        let wf = Some(json!({"state": "awaiting_ruling", "detail": "waiting for approval"}));
        let listed = session_task_row(&t, "awaiting_ruling", wf.as_ref(), &acts);
        let shown = session_task_view(&t, "awaiting_ruling", wf.as_ref(), &acts);
        assert_eq!(listed["reason"], Value::Null);
        assert_eq!(shown["reason"], Value::Null);
        assert_eq!(listed["detail"], shown["detail"]);
        let _ = std::fs::remove_dir_all(&d);
    }
