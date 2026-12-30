    use super::*;

    fn target(id: &str, commit: &str) -> RepoTarget {
        RepoTarget { id: id.into(), branch: "main".into(), mode: "fast-forward".into(), base_commit: commit.into(), worktree: format!("/tmp/{id}") }
    }

    fn input() -> TaskInput {
        TaskInput {
            task: "261204-mErG".into(), project: "p".into(), workspace: "/tmp".into(),
            title: "merge bot/nightwatch".into(), desc: "d".into(), spec_files: Vec::new(),
            repos: vec![target("app", "main-app"), target("knowledge", "main-knowledge")],
            base_branches: BTreeMap::from([("app".into(), "main".into()), ("knowledge".into(), "main".into())]),
            merge_sources: BTreeMap::from([("app".into(), "bot/nightwatch".into()), ("knowledge".into(), "bot/nightwatch".into())]),
            merge_commits: BTreeMap::from([("app".into(), "bot-app".into()), ("knowledge".into(), "bot-knowledge".into())]),
            verifications: vec![
                ("control-tests".into(), "app".into(), "./verify.sh".into()),
                ("frontmatter".into(), "knowledge".into(), String::new()),
                ("no-secrets".into(), "*".into(), String::new()),
            ],
            verification_tools: BTreeMap::from([
                ("frontmatter".into(), "builtin.frontmatter".into()),
                ("no-secrets".into(), "builtin.no-secrets".into()),
            ]),
            verification_timeouts: BTreeMap::new(),
            verification_runtimes: BTreeMap::new(),
            history: Value::Null, run_dir: "/tmp/run".into(), approve: Some("landing".into()),
            role: "developer".into(), role_prompt: String::new(), model: "m".into(), fallback: Vec::new(), thinking: "medium".into(), permission: "workspace-write".into(),
            reviewer: None, rework_limit: crate::types::DEFAULT_REWORK_LIMIT, review_timeout: None,
            review_stall_s: crate::types::DEFAULT_REVIEW_STALL_S, review_token_budget: crate::types::DEFAULT_REVIEW_TOKEN_BUDGET,
            review_turn_budget: crate::types::DEFAULT_REVIEW_TURN_BUDGET, agent_timeout: None,
            agent_stall_s: crate::types::DEFAULT_AGENT_STALL_S, agent_token_budget: crate::types::DEFAULT_AGENT_TOKEN_BUDGET,
            agent_turn_budget: crate::types::DEFAULT_AGENT_TURN_BUDGET, review_note: None,
            reattach: None,
        }
    }

    #[test]
    fn the_merge_ticket_verifies_the_bot_branch_and_not_the_project_branch() {
        let input = input();
        let changed = input.merge_commits.clone();
        let runs = verification_runs(&input, &changed, &input.repos[0]);
        assert!(!runs.is_empty(), "the project's verifications are the ticket's");
        for r in &runs {
            let commit = merge_verify_commit(&r.repo, &changed);
            let expected = if r.repo.id == "app" { "bot-app" } else { "bot-knowledge" };
            assert_eq!(commit, expected, "{} must run on the bot branch tip", r.key);
            assert_ne!(commit, r.repo.base_commit, "{} must not run on the project branch tip", r.key);
        }
        assert!(runs.iter().any(|r| r.id == "control-tests" && r.repo.id == "app"));
        assert!(runs.iter().any(|r| r.id == "frontmatter" && r.repo.id == "knowledge"));
        assert!(runs.iter().any(|r| r.id == "no-secrets" && r.repo.id == "app"));
        assert!(runs.iter().any(|r| r.id == "no-secrets" && r.repo.id == "knowledge"));
    }

    #[test]
    fn a_merge_input_names_the_bot_branch_as_its_source() {
        let input = input();
        assert_eq!(input.merge_sources.get("app").map(String::as_str), Some("bot/nightwatch"));
        assert_eq!(merge_verify_commit(&input.repos[0], &input.merge_commits), "bot-app");
    }

    fn rebase_out(repo: &str, outcome: &str, onto: &str, new_commit: Option<&str>, conflicts: &[&str], reason: &str) -> RebaseOut {
        RebaseOut {
            outcome: outcome.to_owned(),
            repo: repo.to_owned(), branch: "bot/nightwatch".into(), old_commit: format!("{repo}-old"), new_commit: new_commit.map(str::to_owned),
            onto: onto.to_owned(), tree: new_commit.map(|c| format!("tree-of-{c}")), conflicts: conflicts.iter().map(|c| c.to_string()).collect(),
            reason: Some(reason.to_owned()), round_commit: None, worktree_commit: None, activity_id: 1, checks_stand: false,
        }
    }

    #[test]
    fn a_clean_rebase_goes_on_to_the_verifications_a_conflict_is_the_bots_and_an_unsettled_worktree_is_a_persons() {
        let clean = vec![rebase_out("app", "rebased", "main-6", Some("app-new"), &[], "rebased onto main-6 as app-new"), rebase_out("knowledge", "up-to-date", "main-2", None, &[], "")];
        assert_eq!(merge_sync_next(&clean), MergeSync::GoOn);
        let conflict = vec![
            rebase_out("app", "rebased", "main-6", Some("app-new"), &[], "rebased onto main-6 as app-new"),
            rebase_out("knowledge", "conflict", "main-2", None, &["specs/bots.md", "specs/quickdev.md"], "the rebase of bot/nightwatch onto main (onto main-2) is stopped: unmerged paths left: specs/bots.md"),
        ];
        assert_eq!(
            merge_sync_next(&conflict),
            MergeSync::Conflict {
                reasons: vec!["the rebase of bot/nightwatch onto main (onto main-2) is stopped: unmerged paths left: specs/bots.md".into()],
                files: vec!["specs/bots.md".into(), "specs/quickdev.md".into()],
                tips: vec!["main-2".into()],
            }
        );
        let conflict_first = vec![
            rebase_out("app", "conflict", "main-6", None, &["src/lib.rs"], "the rebase of bot/nightwatch onto main (onto main-6) is stopped: unmerged paths left: src/lib.rs"),
            rebase_out("knowledge", "rebased", "main-2", Some("knowledge-new"), &[], "rebased onto main-2"),
        ];
        assert_eq!(merge_sync_next(&conflict_first), MergeSync::Conflict { reasons: vec!["the rebase of bot/nightwatch onto main (onto main-6) is stopped: unmerged paths left: src/lib.rs".into()], files: vec!["src/lib.rs".into()], tips: vec!["main-6".into()] }, "a repository that rebased cleanly beside a conflicting one changes nothing: the conflict is the ticket's next step");
        let unsettled = vec![
            rebase_out("app", "rebased", "main-6", Some("app-new"), &[], "rebased onto main-6 as app-new"),
            rebase_out("knowledge", "unresolved", "main-2", None, &[], "the worktree is at k9, neither on main nor behind the tip of bot/nightwatch"),
        ];
        match merge_sync_next(&unsettled) {
            MergeSync::Stopped { reason } => {
                assert!(reason.contains("the worktree is at k9") && reason.ends_with("the ticket cannot bring the branch up to date by itself; continue tries again, reject closes the ticket (cause: rebase)"), "{reason}");
            }
            other => panic!("an unsettled worktree stops for a person, not {other:?}"),
        }
        match merge_sync_next(&[rebase_out("app", "error", "main-6", None, &[], "cannot check or rebase")]) {
            MergeSync::Stopped { reason } => assert!(reason.contains("cannot check or rebase") && reason.contains("ended as error"), "{reason}"),
            other => panic!("a failed step stops for a person, not {other:?}"),
        }
        match merge_sync_next(&[]) {
            MergeSync::GoOn => {}
            other => panic!("a ticket with no repository has nothing to bring up to date: {other:?}"),
        }
        let stopped = merge_stopped_reason(&["cannot bring bot/nightwatch up to date (repository app): git failed".to_owned()]);
        assert!(stopped.starts_with("cannot bring bot/nightwatch up to date (repository app): git failed; the ticket cannot") && stopped.ends_with("(cause: rebase)"), "{stopped}");
    }

    #[test]
    fn the_verifications_of_a_brought_up_to_date_candidate_read_from_the_tip_it_was_brought_onto() {
        let input = input();
        let mut changed = input.merge_commits.clone();
        changed.insert("app".into(), "app-new".into());
        let onto = BTreeMap::from([("app".into(), "main-6".into())]);
        let repo = merge_verify_repo(&input.repos[0], &onto);
        assert_eq!(repo.base_commit, "main-6", "the diff base is the tip the branch was rebased onto");
        assert_eq!(merge_verify_commit(&repo, &changed), "app-new", "and the commit under test is the rebased tip");
        let untouched = merge_verify_repo(&input.repos[1], &onto);
        assert_eq!(untouched.base_commit, "main-knowledge", "a repository the ticket did not bring onto a new tip keeps its base");
        let now = merge_repos_now(&input, &onto);
        assert_eq!(now.iter().map(|r| r.base_commit.as_str()).collect::<Vec<_>>(), vec!["main-6", "main-knowledge"], "what a person reads at the approval is measured from the tips the branch was brought onto");
        assert_eq!(merge_repos_now(&input, &BTreeMap::new())[0].base_commit, "main-app", "with nothing brought onto a new tip, the ticket's own bases stand");
    }

    fn note(repo: &str, outcome: &str, old: &str, new: Option<&str>, onto: &str) -> RebaseOut {
        RebaseOut {
            outcome: outcome.to_owned(), repo: repo.into(), branch: "bot/nightwatch".into(), old_commit: old.into(), new_commit: new.map(str::to_owned),
            onto: onto.into(), tree: new.map(|c| format!("tree-of-{c}")), conflicts: Vec::new(), reason: None, round_commit: None, worktree_commit: None, activity_id: 1, checks_stand: false,
        }
    }

    #[test]
    fn after_a_fix_task_lands_the_candidate_is_the_branch_tip_an_up_to_date_step_reports_not_the_commit_the_last_pass_verified() {
        let input = input();
        let mut changed = input.merge_commits.clone();
        let mut onto: BTreeMap<String, String> = BTreeMap::new();
        merge_candidate_note(&note("app", "rebased", "bot-app", Some("c1"), "main-6"), &mut changed, &mut onto);
        merge_candidate_note(&note("knowledge", "up-to-date", "bot-knowledge", None, "main-2"), &mut changed, &mut onto);
        assert_eq!((changed["app"].as_str(), changed["knowledge"].as_str()), ("c1", "bot-knowledge"), "a rebase names its commit; a branch already on the line is its own tip");
        assert_eq!((onto["app"].as_str(), onto["knowledge"].as_str()), ("main-6", "main-2"));

        merge_candidate_note(&note("app", "up-to-date", "c2", None, "main-6"), &mut changed, &mut onto);
        assert_eq!(changed["app"], "c2", "the fix task moved bot/nightwatch to c2, on main's line: c2 is the candidate the next pass verifies");
        assert_eq!(merge_verify_commit(&input.repos[0], &changed), "c2", "and that is the commit the verify activity is asked to test");
        assert_eq!(merge_repos_now(&input, &onto)[0].base_commit, "main-6", "measured from the tip it stands on");

        let mut first_pass = BTreeMap::from([("app".to_owned(), "t".to_owned())]);
        merge_candidate_note(&note("app", "up-to-date", "t-later", None, "main-6"), &mut first_pass, &mut onto);
        assert_eq!(first_pass["app"], "t-later", "a task that landed between the ticket's creation and its start: the tip is verified, not the commit recorded at creation");

        let before = (changed.clone(), onto.clone());
        for out in [note("app", "conflict", "c2", None, "main-6"), note("app", "unresolved", "c2", None, "main-6"), note("app", "error", "c2", None, "main-6")] {
            merge_candidate_note(&out, &mut changed, &mut onto);
            assert_eq!((changed.clone(), onto.clone()), before, "{}: nothing is verified until the branch stands somewhere: {out:?}", out.outcome);
        }
    }

    #[test]
    fn a_wait_shows_the_checks_of_the_pass_that_ran_even_when_every_one_is_red_and_none_without_a_pass() {
        let input = input();
        let changed = input.merge_commits.clone();
        let all_red = merge_wait_verifications(&input, &changed, Some(&BTreeMap::new()));
        assert_eq!(
            all_red,
            vec![("control-tests".to_owned(), "app".to_owned(), "red".to_owned()), ("frontmatter".to_owned(), "knowledge".to_owned(), "red".to_owned()), ("no-secrets".to_owned(), "app".to_owned(), "red".to_owned()), ("no-secrets".to_owned(), "knowledge".to_owned(), "red".to_owned())],
            "an all-red candidate's wait lists every check, each red, as the approval always did"
        );
        let green = BTreeMap::from([
            ("verify:control-tests:app".to_owned(), json!({"verdict": "green"})),
            ("verify:frontmatter:knowledge".to_owned(), json!({"verdict": crate::builtin::NOT_RUN})),
        ]);
        let mixed = merge_wait_verifications(&input, &changed, Some(&green));
        assert_eq!(mixed.iter().map(|(_, _, s)| s.as_str()).collect::<Vec<_>>(), vec!["green", crate::builtin::NOT_RUN, "red", "red"]);
        assert!(merge_wait_verifications(&input, &changed, None).is_empty(), "a wait without a pass (a rebase that could not settle, a fix task that could not start) shows no checks");
        assert!(merge_wait_verifications(&input, &BTreeMap::new(), Some(&green)).iter().all(|(id, _, _)| id == "frontmatter"), "with no candidate only the built-in that always runs is listed");
    }

    #[test]
    fn a_red_candidate_opens_the_bots_fix_task_under_the_limit_and_waits_for_a_person_at_it() {
        let reds = vec!["no-comments: 93 finding(s)".to_owned(), "control-tests: cli::tests::a_red".to_owned()];
        assert_eq!(merge_fix_step(0, 5, &reds), MergeFixStep::Open);
        assert_eq!(merge_fix_step(4, 5, &reds), MergeFixStep::Open, "the fifth fix task is still under a limit of five");
        match merge_fix_step(5, 5, &reds) {
            MergeFixStep::Limit { reason } => {
                for words in [
                    "verification red on the merge candidate: no-comments: 93 finding(s); control-tests: cli::tests::a_red",
                    "5 fix task(s) were opened for the bot's branch and the candidate is still red",
                    "the bot has no fix to give (the round limit)",
                    "continue runs the verifications again and opens one more fix task while the candidate is red",
                    "reject closes the ticket (nothing merges on a red candidate)",
                ] {
                    assert!(reason.contains(words), "{words}: {reason}");
                }
            }
            MergeFixStep::Open => panic!("at the limit the ticket waits for a person"),
        }
        assert_eq!(merge_fix_step(0, 0, &reds), MergeFixStep::Limit { reason: merge_fix_limit_reason(0, &reds) }, "a limit of zero asks a person at once");
        assert_eq!(merge_fix_step(5, 6, &reds), MergeFixStep::Open, "a person's continue grants one more fix task past the limit");
    }

    #[test]
    fn the_fix_task_is_titled_from_the_red_items_and_briefed_like_a_rework_round() {
        let reds = vec!["no-comments: 93 finding(s)".to_owned(), "no-comments: again".to_owned(), "control-tests: cli::tests::a_red".to_owned()];
        assert_eq!(merge_fix_title("bot/Orca", "261207-0uHd", &reds), "fix bot/Orca for merge 261207-0uHd: no-comments, control-tests", "each item once, by name");
        let spec = merge_fix_spec(
            "261207-0uHd",
            "bot/Orca",
            &["no-comments (repository sandbar): verdict red — 93 finding(s)\nFindings:\n- control/src/api.rs:12 comment.rs (// the old rule)".to_owned(), "control-tests (repository sandbar): verdict red — cli::tests::a_red".to_owned()],
        );
        for words in [
            "The merge ticket 261207-0uHd for bot/Orca ran the project's verifications on the candidate",
            "the task lands on bot/Orca",
            "the ticket then brings the branch up to date and runs its verifications again",
            "Never approve the merge ticket yourself: a merge is a person's decision.",
            "Verifications from the run just finished (every red item must be fixed):",
            "1. no-comments (repository sandbar): verdict red — 93 finding(s)\nFindings:\n- control/src/api.rs:12 comment.rs",
            "2. control-tests (repository sandbar): verdict red — cli::tests::a_red",
            "Run the same verification commands again before reporting done.",
        ] {
            assert!(spec.contains(words), "{words}:\n{spec}");
        }
    }

    #[test]
    fn the_resolution_round_tells_the_bot_to_resolve_to_stage_each_resolved_path_last_and_to_leave_the_commit_and_the_continue_to_the_control_plane() {
        let spec = merge_resolution_spec("261207-0uHd", "bot/Orca", &["5dbcff2".into()], &["control/src/api.rs".into(), "specs/bots.md".into()]);
        for words in [
            "The merge ticket 261207-0uHd for bot/Orca brings the branch up to date",
            "main moved to 5dbcff2",
            "these paths left unmerged: control/src/api.rs, specs/bots.md",
            "Resolve the conflicts in: control/src/api.rs, specs/bots.md.",
            "Keep both sides' intent: do not drop either side's change",
            "Your last step is to stage each resolved path: `git add <path>` for every one of control/src/api.rs, specs/bots.md.",
            "Nothing is committed here and the rebase is not continued: never `git commit`, `git rebase --continue`, `git push` or any other git command that changes history or remotes.",
            "When this round ends with no conflict markers and no unmerged paths, it is done; the control plane continues the rebase itself",
            "Do not run the project's verifications here",
        ] {
            assert!(spec.contains(words), "{words}:\n{spec}");
        }
        assert!(!spec.contains("do not run `git add`"), "staging is the round's step, no longer forbidden:\n{spec}");
        assert!(!spec.contains("the control plane commits what you resolved"), "nothing is committed on a stopped rebase:\n{spec}");
        let unnamed = merge_resolution_spec("t", "bot/Orca", &[], &[]);
        assert!(unnamed.contains("main moved to the project branch's tip") && unnamed.contains("these paths left unmerged: the paths the conflict named"), "{unnamed}");
    }

    #[test]
    fn the_wait_after_a_resolution_round_names_the_bot_s_resolve_rebase_and_the_person_s_two_decisions() {
        let decisions = "bot Orca: resolve the conflicting files in the ticket's worktree, stage them yourself with `git add`, and finish the rebase with bot_action resolve_rebase on this ticket; a person: continue runs one more resolution round, reject closes the ticket (cause: rebase)";
        let spent = merge_rebase_wait_reason(&["rebase conflict on main (onto 5dbcff2): specs/bots.md".to_owned()], 3, &["5dbcff2".into()], &["specs/bots.md".into()], "Orca");
        assert!(
            spent.starts_with("rebase conflict on main (onto 5dbcff2): specs/bots.md; 3 resolution round(s) were tried for bot Orca; the bot has no resolution to give by itself (the round limit). ") && spent.ends_with(decisions),
            "{spent}"
        );
        assert_eq!(cause_word_of_reason(&spent).as_deref(), Some(CAUSE_REBASE), "the cause is read once, at the end: {spent}");
        let bare = merge_rebase_wait_reason(&[], 0, &[], &[], "Orca");
        assert!(bare.starts_with("rebase conflict on main (onto the current main tip): the files the rebase named; 0 resolution round(s)"), "{bare}");
        let after = merge_round_after_reason("the rebase of bot/Orca onto main (onto 5dbcff2) is stopped: unmerged paths left: f", "round 2 did not finish (failed): run_agent failed: the model is down", "Orca");
        assert!(
            after.contains("is stopped: unmerged paths left: f; the resolution round 2 did not finish (failed): run_agent failed: the model is down; ") && after.ends_with(decisions),
            "{after}"
        );
        assert_eq!(cause_word_of_reason(&after).as_deref(), Some(CAUSE_REBASE), "the wait after a round is the conflict's: {after}");
        assert_eq!(after.matches("(cause:").count(), 1, "the cause is said once: {after}");
    }

    #[test]
    fn a_conflict_starts_a_resolution_round_below_the_allowance_unless_the_last_one_did_not_finish_and_waits_at_it() {
        let reasons = vec!["the rebase of bot/Orca onto main (onto 5dbcff2) stopped at a conflict in: specs/bots.md".to_owned()];
        let (tips, files) = (vec!["5dbcff2".to_owned()], vec!["specs/bots.md".to_owned()]);
        let said = reasons.join("; ");
        let step = |used: i64, limit: i64, last_round: Option<bool>, last_words: Option<&str>| merge_conflict_step(&said, used, limit, last_round, last_words, &reasons, &tips, &files, "Orca");
        assert_eq!(step(1, 3, None, None), MergeConflictStep::Round { round: 2 }, "the first conflict: a round by itself, numbered past the conflict it answers as a task's is");
        assert_eq!(step(2, 3, Some(true), Some("round 2 ended done; resolved specs/bots.md")), MergeConflictStep::Round { round: 3 }, "the last round ended done and the rebase stopped again at the next commit: that conflict gets its round");
        assert_eq!(step(3, 3, Some(true), Some("round 3 ended done")), MergeConflictStep::Wait { reason: merge_rebase_wait_reason(&reasons, 3, &tips, &files, "Orca") }, "at the allowance the ticket waits, for the bot's resolve_rebase or a person");
        assert_eq!(step(1, 3, Some(false), Some("round 2 did not finish (blocked): needs a person")), MergeConflictStep::Wait { reason: merge_round_after_reason(&said, "round 2 did not finish (blocked): needs a person", "Orca") }, "a round that did not finish waits, whatever is left of the allowance");
        assert_eq!(step(4, 3, Some(true), Some("round 5 ended done")), MergeConflictStep::Wait { reason: merge_rebase_wait_reason(&reasons, 4, &tips, &files, "Orca") }, "a person's continue grants one round, not a new allowance");
        assert_eq!(step(1, 0, None, None), MergeConflictStep::Wait { reason: merge_rebase_wait_reason(&reasons, 1, &tips, &files, "Orca") }, "an allowance of zero asks at once");
    }

    fn a_task_row(id: &str, owner: Option<&str>, close: Option<&str>) -> crate::store::TaskRow {
        crate::store::TaskRow {
            id: id.into(), project: "demo".into(), created_by: owner.unwrap_or("host").into(), owner: owner.map(str::to_owned), created_at: crate::store::now(),
            tags: json!([]), title: "fix bot/nightwatch for merge m: tests".into(), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}), workflow: "quickdev".into(), workflow_id: Some("wf".into()),
            worktrees: json!([{"repo": "app", "branch": "bot/nightwatch", "base_commit": "b", "commit": null}]), rounds: 1, close_state: close.map(str::to_owned), modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        }
    }

    fn rows(store: &crate::store::Store, id: &str, rows: &[(&str, Option<&str>, Value)]) {
        for (kind, status, result) in rows {
            let act = store.start_activity(id, kind, Some(1)).unwrap();
            if let Some(status) = status {
                store.finish_activity(act, 0.0, status, None, None).unwrap();
            }
            if !result.is_null() {
                store.set_activity_result(act, result).unwrap();
            }
        }
    }

    #[test]
    fn a_fix_task_is_read_as_landed_canceled_handed_back_or_running_from_its_own_rows() {
        let d = crate::test_dir("merge-fix-standpoint");
        let store = crate::store::Store::open(&d).unwrap();
        for (id, owner, close) in [("261207-lanD", Some("nightwatch"), Some("completed")), ("261207-canC", Some("nightwatch"), Some("canceled")), ("261207-hanD", None, None), ("261207-waiT", Some("nightwatch"), None), ("261207-runT", Some("nightwatch"), None)] {
            store.insert_task(&a_task_row(id, owner, close)).unwrap();
        }
        let done = json!({"status": "done", "commit": "c1", "report": {"summary": "fixed"}});
        rows(&store, "261207-canC", &[("agent", Some("failed"), json!({"status": "failed", "report": {"error": "run_agent failed: the model is down"}})), ("approval", None, Value::Null), ("close", Some("canceled"), json!({"reason": "canceled by host"}))]);
        store
            .assign_owner("261207-hanD", None, &json!({"actor": "nightwatch", "from": "nightwatch", "to": null, "why": "a decision only a person can make", "line": "nightwatch gave this task back: a decision only a person can make"}))
            .unwrap();
        rows(&store, "261207-waiT", &[("agent", Some("done"), done.clone()), ("verify:tests:app", Some("red"), json!({"verdict": "red"})), ("approval", None, Value::Null)]);
        let open = store.activities_of("261207-waiT").unwrap().into_iter().find(|a| a.kind == "approval").unwrap();
        store.set_activity_reason(open.id, Some("verification still red after 5 rounds: tests: red (a failing test)")).unwrap();
        rows(&store, "261207-runT", &[("agent", Some("done"), done.clone()), ("verify:tests:app", Some("green"), json!({"verdict": "green"}))]);

        let at = |id: &str| {
            let t = store.task(id).unwrap().unwrap();
            let acts = store.activities_of(id).unwrap();
            fix_task_standpoint(&t, &acts)
        };
        assert_eq!((at("261207-lanD").state.as_str(), at("261207-lanD").close_state.as_deref()), ("landed", Some("completed")));
        let canceled = at("261207-canC");
        assert_eq!((canceled.state.as_str(), canceled.close_state.as_deref(), canceled.owner.as_deref()), ("canceled", Some("canceled"), Some("nightwatch")));
        assert_eq!(canceled.reason.as_deref(), Some("canceled by host"), "the close reason is the ticket's to read: {:?}", canceled.reason);
        let handed = at("261207-hanD");
        assert_eq!((handed.state.as_str(), handed.owner.as_deref()), ("handed_back", None));
        assert!(handed.reason.as_deref().is_some_and(|r| r.contains("gave this task back: a decision only a person can make")), "the hand-over's line travels: {:?}", handed.reason);
        let waiting = at("261207-waiT");
        assert_eq!((waiting.state.as_str(), waiting.owner.as_deref()), ("running", Some("nightwatch")), "a task of the bot that waits is still the bot's to answer: the bot is woken for it");
        assert!(waiting.reason.as_deref().is_some_and(|r| r.contains("verification still red after 5 rounds")), "{:?}", waiting.reason);
        let running = at("261207-runT");
        assert_eq!((running.state.as_str(), running.owner.as_deref(), running.reason.as_deref()), ("running", Some("nightwatch"), None));
        let ids = ["261207-lanD", "261207-canC", "261207-hanD", "261207-waiT", "261207-runT"];
        let counts = |ids: &[&str]| ids.iter().map(|id| store.activities_of(id).unwrap().len()).collect::<Vec<_>>();
        let before = counts(&ids);
        for id in ids {
            let _ = at(id);
        }
        assert_eq!(counts(&ids), before, "reading a fix task writes nothing");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_wait_over_a_fix_task_names_it_and_the_two_decisions() {
        let decisions = "continue runs the verifications again and opens one more fix task while the candidate is red, reject closes the ticket (nothing merges on a red candidate)";
        let handed = merge_fix_wait_reason("261207-fix1", &MergeFixStateOut { state: "handed_back".into(), owner: None, reason: Some("nightwatch gave this task back: a design decision only a person can make".into()), close_state: None });
        assert!(handed.starts_with("the fix task 261207-fix1 was handed back to a person (nightwatch gave this task back: a design decision only a person can make): the bot has no fix to give;") && handed.ends_with(decisions), "{handed}");
        let canceled = merge_fix_wait_reason("261207-fix2", &MergeFixStateOut { state: "canceled".into(), owner: Some("nightwatch".into()), reason: Some("canceled by host".into()), close_state: Some("canceled".into()) });
        assert!(canceled.starts_with("the fix task 261207-fix2 was canceled (canceled by host): the bot has no fix to give;") && canceled.ends_with(decisions), "{canceled}");
        let silent = merge_fix_wait_reason("261207-fix3", &MergeFixStateOut { state: "canceled".into(), owner: Some("nightwatch".into()), reason: None, close_state: Some("canceled".into()) });
        assert!(silent.starts_with("the fix task 261207-fix3 was canceled: the bot has no fix to give;"), "{silent}");
    }

    #[test]
    fn a_landing_waits_for_an_open_merge_ticket_on_its_branch_before_it_lands_twice_behind_its_own_marker() {
        let source = include_str!("quickdev.rs");
        let reads: Vec<&str> = source.lines().filter(|l| l.contains("PATCH_LANDING_WAITS_FOR_MERGE_TICKET")).collect();
        assert_eq!(reads.iter().map(|l| l.trim()).collect::<Vec<_>>(), vec!["let landing_waits = ctx.patched(PATCH_LANDING_WAITS_FOR_MERGE_TICKET);"], "the marker is read once, where a run takes its shape: an execution that began before it replays its landing as it recorded it: {reads:#?}");
        let lines: Vec<&str> = source.lines().collect();
        let asks: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.contains("Self::await_landing_turn(ctx, &task).await?")).map(|(i, _)| i).collect();
        assert_eq!(asks.len(), 2, "the landing asks twice: before its rebase, and again right before it lands: {asks:?}");
        assert_eq!(lines[asks[0] - 1].trim(), "if landing_waits {", "the first ask stands behind the marker: {}", lines[asks[0] - 1]);
        assert_eq!((lines[asks[1]].trim(), lines[asks[1] + 1].trim()), ("if landing_waits && Self::await_landing_turn(ctx, &task).await? {", "continue;"), "the second ask, after a wait, sends the landing back through its rebase and its checks: {}", lines[asks[1]].trim());
        let lands: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.trim_start().starts_with("let attempt = match ctx.execute_activity(Acts::land, LandIn")).map(|(i, _)| i).collect();
        assert_eq!(lands.len(), 2, "the two landing paths");
        assert!(asks[0] < lands[0], "the first ask comes before the old path's landing");
        assert!(lands[0] < asks[1] && asks[1] < lands[1], "the second ask comes after the old path and before the stale-base path's landing, behind the re-verification: {asks:?} {lands:?}");
        let at = lines.iter().position(|l| l.trim_start().starts_with("async fn await_landing_turn(")).expect("the wait");
        let body = &lines[at..(at + 27).min(lines.len())];
        assert!(body.last().is_some_and(|l| l.trim() == "}"), "the whole wait and nothing after it:\n{}", body.join("\n"));
        for words in ["Acts::merge_ticket_wait, MergeTicketWaitIn { task: task.to_owned() }", "Self::set_slot(ctx, \"queued\", &waiting.reason);", "Duration::from_secs(MERGE_TICKET_WAIT_POLL_S)", "if waited {", "Self::set(ctx, state, &detail);"] {
            assert!(body.iter().any(|l| l.contains(words)), "the wait carries {words:?}:\n{}", body.join("\n"));
        }
        assert!(!body.iter().any(|l| l.contains("wait_condition") || l.contains("approval_required") || l.contains("await_decision")), "the wait takes no decision and opens no approval row: a ticket's decision ends it\n{}", body.join("\n"));
        assert!(MERGE_TICKET_WAIT_POLL_S >= MERGE_FIX_POLL_S, "a wait that may last a person's whole absence polls no faster than a ticket waiting for its fix task");
        assert_eq!(crate::types::PATCH_LANDING_WAITS_FOR_MERGE_TICKET, "quickdev-v16-landing-waits-for-merge-ticket");
    }

    #[test]
    fn a_quickdev_run_reads_the_command_sequence_marker_first_once_with_the_other_patches_and_branches_on_that_one_reading() {
        let source = include_str!("quickdev.rs");
        let reads: Vec<&str> = source.lines().map(str::trim).filter(|l| l.starts_with("let ") && l.contains("= ctx.patched(PATCH_")).collect();
        assert_eq!(
            reads[..12],
            vec![
                "let measured_together = ctx.patched(PATCH_COMMAND_SEQUENCE);",
                "let agent_ruling = ctx.patched(PATCH_AGENT_RULING);",
                "let continue_round = ctx.patched(PATCH_CONTINUE_ROUND);",
                "let infra_retry = ctx.patched(PATCH_INFRASTRUCTURE_RETRY);",
                "let rebase_resolution = ctx.patched(PATCH_REBASE_CONFLICT);",
                "let bot_signing = ctx.patched(PATCH_BOT_SIGNING);",
                "let round_slots = ctx.patched(PATCH_ROUND_SLOTS);",
                "let round_queue = ctx.patched(PATCH_ROUND_QUEUE);",
                "let earned_checks_stand = ctx.patched(PATCH_EARNED_CHECKS_STAND);",
                "let landing_waits = ctx.patched(PATCH_LANDING_WAITS_FOR_MERGE_TICKET);",
                "let item_again = ctx.patched(PATCH_VERIFY_AGAIN);",
                "let unmeasured = ctx.patched(PATCH_UNMEASURED_ITEMS);",
            ],
            "the patch reads come in order at the top of a run, the command sequence's first: an execution that began before it keeps the order it began with, one that begins after takes the new one"
        );
        let lines: Vec<&str> = source.lines().collect();
        let marker_at = lines.iter().position(|l| l.contains("ctx.patched(PATCH_COMMAND_SEQUENCE)")).expect("the marker is read");
        assert!(lines[..marker_at].iter().any(|l| l.trim_start().starts_with("let task = input.task.clone();")), "the read stands at the top of the workflow's steps, before anything is scheduled: {}", lines[marker_at]);
        let steps_at = lines.iter().position(|l| l.trim_start().starts_with("async fn steps(")).expect("the workflow's steps");
        assert!(!lines[steps_at..marker_at].iter().any(|l| l.contains("execute_activity(")), "nothing runs before the order is known: {}", lines[marker_at]);
        assert_eq!(crate::types::PATCH_COMMAND_SEQUENCE, "quickdev-v1-command-sequence");
        for (file, text) in [("rounds.rs", include_str!("rounds.rs")), ("measuring.rs", include_str!("measuring.rs")), ("landing.rs", include_str!("landing.rs")), ("verifications.rs", include_str!("verifications.rs")), ("../main.rs", include_str!("../main.rs")), ("../api.rs", include_str!("../api.rs"))] {
            assert!(!text.contains("PATCH_COMMAND_SEQUENCE") && !text.contains("quickdev-v1-command-sequence"), "{file}: the marker is read in the one place a run takes its shape, nowhere else");
        }
        assert_eq!(crate::types::WORKFLOW_NAME, "quickdev", "the workflow's id stays: an old execution replays its own history on the same type");
        assert!(!source.contains("deprecate_patch") && !source.contains("continue_as_new"), "the marker is not deprecated in this change and nothing continues as new");
    }

    #[test]
    fn a_verification_item_that_lost_its_heartbeat_is_started_again_once_behind_its_own_marker_in_both_workflows() {
        assert_eq!(crate::types::PATCH_VERIFY_AGAIN, "quickdev-v17-verify-again");
        assert_eq!(crate::types::PATCH_MERGE_VERIFY_AGAIN, "merge-v5-verify-again");
        let source = include_str!("merge.rs");
        let reads: Vec<&str> = source.lines().map(str::trim).filter(|l| l.contains("ctx.patched(PATCH_MERGE_VERIFY_AGAIN)")).collect();
        assert_eq!(reads, vec!["let item_again = ctx.patched(PATCH_MERGE_VERIFY_AGAIN);"], "the merge ticket reads its marker once, at each verification pass, where a pass that replays reads what it recorded: {reads:#?}");
        let measuring = include_str!("measuring.rs");
        assert!(measuring.contains("plan.rules.item_again && !again.contains(&run.key) && verify_runs_again(e)") && measuring.contains("next_item = if lost || once_more { Some(run) } else { items.pop_front() };"), "the quickdev measuring starts the item again at once, behind the rule the marker sets; the unmeasured rule (261221-tY4A) starts it again on the same line, for every end that gave no verdict");
        let unmeasured = include_str!("unmeasured.rs");
        assert!(measuring.contains("let verdict = ItemVerdict::of(&run, result)?;") && unmeasured.contains("Err(ActivityExecutionError::Cancelled(e)) => Err(Cancelled { during: run.key.clone()"), "a cancelled item is still the run's end, never a start again: an item's answer is read as a verdict in one place, and its cancelled arm ends the run there");
    }

    #[test]
    fn a_merge_ticket_from_before_this_release_keeps_its_old_run_and_nothing_moves_it_onto_the_new_one() {
        assert_eq!(
            PATCH_MERGE_UP_TO_DATE_RULE,
            "A merge ticket that exists before this release keeps its old shape for the life of its run, and a person closes it; a bot opens a new one."
        );
        let source = include_str!("merge.rs");
        let reads: Vec<&str> = source.lines().filter(|l| l.trim_start().starts_with("ctx.patched(PATCH_MERGE_UP_TO_DATE)")).collect();
        assert_eq!(reads.iter().map(|l| l.trim()).collect::<Vec<_>>(), vec!["ctx.patched(PATCH_MERGE_UP_TO_DATE)"], "the marker is read once, where a run takes its shape: {reads:#?}");
        let takers: Vec<&str> = source
            .lines()
            .filter(|l| {
                let t = l.trim_start();
                t.starts_with("pub fn merge_run_brings_its_branch_up_to_date(") || t.starts_with("let up_to_date = merge_run_brings_its_branch_up_to_date(")
            })
            .collect();
        assert_eq!(takers.len(), 2, "and one run asks it once, at its start: {takers:#?}");
        for (file, text) in [("main.rs", include_str!("../main.rs")), ("api.rs", include_str!("../api.rs"))] {
            assert!(!text.contains("PATCH_MERGE_UP_TO_DATE") && !text.contains(PATCH_MERGE_UP_TO_DATE), "{file}: a merge run from before the release is left as it is; nothing there moves it onto the new workflow");
        }
    }
