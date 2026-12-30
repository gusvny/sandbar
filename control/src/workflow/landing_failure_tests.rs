    use super::*;

    #[test]
    fn only_a_stale_base_is_the_rebase_case() {
        assert!(is_stale_base_refusal("land: commit abc is not a descendant of main tip def: landing would not be a fast-forward"));
        assert!(!is_stale_base_refusal("land: refusing to land: receipt verdict is red"));
        assert!(!is_stale_base_refusal("land: hook failed: permission denied"));
        assert!(!is_stale_base_refusal("land: another process holds the lock"));
    }

    #[test]
    fn a_refused_landing_is_never_retried_and_both_landing_paths_use_that_policy() {
        let policy = land_options().retry_policy.expect("land has an explicit retry policy");
        assert_eq!(policy.maximum_attempts(), 3, "infrastructure failures (a killed worker, a timeout) are retried under the quick policy");
        assert!(
            policy.non_retryable_error_types().iter().any(|t| t == crate::activities::LAND_REFUSED),
            "a refusal carries the non-retryable type the policy names: {:?}",
            policy.non_retryable_error_types()
        );
        let source = include_str!("quickdev.rs");
        let calls: Vec<&str> = source
            .lines()
            .filter(|l| l.trim_start().starts_with("let attempt = match ctx.execute_activity(Acts::land, LandIn"))
            .collect();
        assert_eq!(calls.len(), 2, "the old and the stale-base landing paths: {calls:#?}");
        for call in calls {
            assert!(call.contains("}, land_options()).await {"), "land must be scheduled with land_options(), not another policy: {call}");
        }
    }

    #[test]
    fn every_wait_a_landing_stops_at_takes_a_continue() {
        let source = include_str!("quickdev.rs");
        let again: Vec<&str> = source
            .lines()
            .filter(|l| {
                let t = l.trim_start();
                t.starts_with("if let WaitEnd::Closed(done) = Self::wait_again(") || t.starts_with("match Self::wait_again(")
            })
            .collect();
        let takes_no_continue: Vec<&str> = again.iter().copied().filter(|l| l.contains("Wait::from(WaitKind::Approval)")).collect();
        assert!(takes_no_continue.is_empty(), "a landing wait that drops the continue: {takes_no_continue:#?}");
        let retried: Vec<&str> = again.iter().copied().filter(|l| l.trim_end().ends_with("landing_retry_wait()).await? {")).collect();
        assert_eq!(retried.len(), 3, "the rebase step's refusal, the old rule's conflict and the land's: {again:#?}");
        let by_name: Vec<&str> = again.iter().copied().filter(|l| l.trim_end().ends_with("wait).await? {")).collect();
        assert_eq!(by_name.len(), 4, "the two limit waits and each order's red re-verification name theirs through a variable: {by_name:#?}");
        assert_eq!(again.len(), 9, "every wait_again call is one of these: {again:#?}");
    }

    fn rescheduled(policy: &RetryPolicy, attempt: u32, failure: &temporalio_sdk::ApplicationFailure) -> bool {
        if policy.maximum_attempts() > 0 && attempt >= policy.maximum_attempts() {
            return false;
        }
        if failure.is_non_retryable() {
            return false;
        }
        let ty = failure.type_name().unwrap_or("");
        !policy.non_retryable_error_types().iter().any(|p| p.eq_ignore_ascii_case(ty))
    }

    fn land_failure(problem: crate::activities::LandProblem) -> temporalio_sdk::ApplicationFailure {
        match problem.into_activity_error() {
            temporalio_sdk::activities::ActivityError::Application(app) => *app,
            other => panic!("land must fail with an application failure: {other:?}"),
        }
    }

    #[test]
    fn a_refusal_is_not_rescheduled_but_an_infrastructure_failure_is_retried_to_the_limit() {
        let policy = land_options().retry_policy.expect("land has a retry policy");
        let refusal = land_failure(crate::activities::LandProblem::Refused("land refused: workspace is not clean".into()));
        assert!(!rescheduled(&policy, 1, &refusal), "one approval leaves one row: a refusal is not rescheduled");

        let infrastructure = land_failure(crate::activities::LandProblem::Infrastructure(anyhow::anyhow!("sandbox-exec did not report a status")));
        assert!(rescheduled(&policy, 1, &infrastructure), "the first infrastructure failure is retried");
        assert!(rescheduled(&policy, 2, &infrastructure), "the second infrastructure failure is retried");
        assert!(!rescheduled(&policy, 3, &infrastructure), "after three attempts the workflow goes back to the person");
    }

    #[test]
    fn each_real_attempt_is_its_own_row_and_a_successful_retry_records_the_landing() {
        let d = crate::test_dir("land-retry-rows");
        let s = crate::store::Store::open(&d.join("sandbox.db")).expect("store");
        let policy = land_options().retry_policy.expect("land has a retry policy");
        let infrastructure = land_failure(crate::activities::LandProblem::Infrastructure(anyhow::anyhow!("container ended by a signal")));
        for (attempt, success) in [(1u32, false), (2, false), (3, true)] {
            let (id, row_attempt) = s.start_land_activity("t-retry", Some(1)).expect("start land row");
            assert_eq!(row_attempt, i64::from(attempt), "each real attempt opens the next row");
            if success {
                s.finish_land_activity(id, 0.3, "green", None).expect("finish green");
                assert!(!rescheduled(&policy, attempt, &infrastructure), "a success ends the retries");
            } else {
                s.finish_land_activity(id, 0.2, "error", Some("container ended by a signal")).expect("finish error");
                assert!(rescheduled(&policy, attempt, &infrastructure), "attempt {attempt} is followed by a retry");
            }
        }
        let rows = s.activities_of("t-retry").expect("rows");
        let lands: Vec<_> = rows.iter().filter(|r| r.kind == "land").collect();
        assert_eq!(lands.len(), 3, "one row per real attempt");
        assert_eq!(lands.iter().map(|r| r.attempt).collect::<Vec<_>>(), vec![Some(1), Some(2), Some(3)]);
        assert_eq!(lands.iter().map(|r| r.status.as_deref()).collect::<Vec<_>>(), vec![Some("error"), Some("error"), Some("green")]);
    }

    fn task_input(items: Vec<(String, String, String)>, tools: &[(&str, &str)]) -> TaskInput {
        let r = |id: &str| RepoTarget { id: id.into(), branch: "main".into(), mode: "fast-forward".into(), base_commit: "b".into(), worktree: format!("/tmp/{id}") };
        TaskInput {
            task: "t".into(), project: "p".into(), workspace: "/tmp".into(), title: "t".into(), desc: "d".into(), spec_files: vec![],
            repos: vec![r("app"), r("gateway")], base_branches: Default::default(), merge_sources: Default::default(), merge_commits: Default::default(), verifications: items,
            verification_tools: tools.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect(), verification_timeouts: Default::default(), verification_runtimes: Default::default(),
            history: Value::Null, run_dir: "/tmp/run".into(), approve: None,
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
    fn a_wildcard_item_runs_once_for_every_changed_repository_and_frontmatter_also_runs_when_unchanged() {
        let input = task_input(
            vec![
                ("secrets".into(), "*".into(), String::new()),
                ("front".into(), "gateway".into(), String::new()),
                ("tests".into(), "app".into(), "./gate".into()),
            ],
            &[("secrets", "builtin.no-secrets"), ("front", "builtin.frontmatter")],
        );
        let changed = BTreeMap::from([("app".to_owned(), "c1".to_owned())]);
        let runs = verification_runs(&input, &changed, &input.repos[0]);
        assert_eq!(runs.iter().map(|r| (r.id.as_str(), r.repo.id.as_str())).collect::<Vec<_>>(), vec![("secrets", "app"), ("front", "gateway"), ("tests", "app")]);
        assert!(runs[0].tool.as_deref() == Some("builtin.no-secrets"));

        let both = BTreeMap::from([("app".to_owned(), "c1".to_owned()), ("gateway".to_owned(), "c2".to_owned())]);
        let runs = verification_runs(&input, &both, &input.repos[0]);
        assert_eq!(runs.iter().filter(|r| r.id == "secrets").count(), 2, "{runs:?}");

        let none = BTreeMap::new();
        let runs = verification_runs(&input, &none, &input.repos[0]);
        assert_eq!(runs.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["front"], "a task that changed nothing runs no wildcard item; frontmatter still scans its knowledge files");
    }

    #[test]
    fn a_command_uses_the_project_timeout_and_a_builtin_keeps_the_short_default() {
        let mut input = task_input(
            vec![
                ("tests".into(), "app".into(), "./gate".into()),
                ("secrets".into(), "app".into(), String::new()),
            ],
            &[("secrets", "builtin.no-secrets")],
        );
        input.verification_timeouts.insert("tests".into(), 1200);
        input.verification_timeouts.insert("secrets".into(), 1200);
        let changed = BTreeMap::from([("app".to_owned(), "c1".to_owned())]);
        let runs = verification_runs(&input, &changed, &input.repos[0]);
        let tests = runs.iter().find(|r| r.id == "tests").unwrap();
        let secrets = runs.iter().find(|r| r.id == "secrets").unwrap();
        assert_eq!(tests.timeout_s, 1200);
        assert_eq!(secrets.timeout_s, crate::types::DEFAULT_VERIFY_TIMEOUT_S, "a built-in tool keeps its short default");
        let budget = gate_options_for(tests.timeout_s).close_timeouts.start_to_close().unwrap();
        assert!(budget > Duration::from_secs(1200), "the activity must outlive the command timeout: {budget:?}");
    }

    #[test]
    fn a_command_item_s_row_carries_the_runtime_the_project_declared_and_an_older_input_gets_the_host() {
        let mut input = task_input(
            vec![
                ("tests".into(), "app".into(), "./gate".into()),
                ("gateway-tests".into(), "gateway".into(), "cargo test --locked".into()),
                ("secrets".into(), "app".into(), String::new()),
            ],
            &[("secrets", "builtin.no-secrets")],
        );
        input.verification_runtimes.insert("gateway-tests".into(), crate::types::RUNTIME_HOST.into());
        let changed = BTreeMap::from([("app".to_owned(), "c1".to_owned()), ("gateway".to_owned(), "c2".to_owned())]);
        let runs = verification_runs(&input, &changed, &input.repos[0]);
        let runtime = |id: &str| runs.iter().find(|r| r.id == id).unwrap().runtime.clone();
        assert_eq!(runtime("tests"), crate::types::RUNTIME_HOST, "the default is the host");
        assert_eq!(runtime("gateway-tests"), crate::types::RUNTIME_HOST, "an item that declares the host keeps it, the only runtime a project file may declare");
        assert_eq!(runtime("secrets"), crate::types::RUNTIME_HOST, "a built-in tool runs in the control plane; its row carries the default");
        let without: crate::types::VerifyIn = serde_json::from_value(serde_json::json!({
            "task": "t", "item": "tests", "repo": {"id": "app", "branch": "main", "mode": "fast-forward", "base_commit": "b", "worktree": "/tmp/app"},
            "commit": "c1", "command": "./gate", "run_dir": "/tmp/run"
        }))
        .unwrap();
        assert_eq!(without.runtime, crate::types::RUNTIME_HOST, "an input an older workflow sent names no runtime and gets the host");
    }

    #[test]
    fn each_host_side_built_in_keeps_the_project_timeout_for_its_one_suite() {
        for (id, tool) in [("ui-events", "builtin.ui-events"), ("process-table", "builtin.process-table"), ("mac-sandbox", "builtin.mac-sandbox")] {
            let mut input = task_input(vec![(id.into(), "app".into(), String::new())], &[(id, tool)]);
            input.verification_timeouts.insert(id.into(), 1800);
            let changed = BTreeMap::from([("app".to_owned(), "c1".to_owned())]);
            let runs = verification_runs(&input, &changed, &input.repos[0]);
            let run = runs.iter().find(|r| r.id == id).unwrap();
            assert_eq!(run.timeout_s, 1800, "{tool}: a suite that builds with cargo on the host is not the short built-in default; its item's timeout is its whole budget");
            let budget = gate_options_for(run.timeout_s).close_timeouts.start_to_close().unwrap();
            assert!(budget > Duration::from_secs(1800), "the activity must outlive the suite's timeout: {budget:?}");
        }
    }

    #[test]
    fn an_absent_agent_timeout_means_no_wall_clock_limit_and_an_explicit_one_leaves_room() {
        let default = agent_options().close_timeouts.start_to_close().unwrap();
        assert_eq!(default, Duration::from_secs(UNBOUNDED_ACTIVITY_S), "the default is no wall-clock limit");
        let configured = agent_options_for(Some(3600)).close_timeouts.start_to_close().unwrap();
        assert!(configured > Duration::from_secs(3600), "a configured limit also leaves room to report the timeout: {configured:?}");
        assert_eq!(agent_options_for(Some(1)).close_timeouts.start_to_close().unwrap(), Duration::from_secs(600), "the short limit keeps the old minimum");
    }

    #[test]
    fn an_absent_review_timeout_means_no_wall_clock_limit_and_an_explicit_one_leaves_room() {
        let default = review_options().close_timeouts.start_to_close().unwrap();
        assert_eq!(default, Duration::from_secs(UNBOUNDED_ACTIVITY_S), "the default is no wall-clock limit");
        let configured = review_options_for(Some(2400)).close_timeouts.start_to_close().unwrap();
        assert!(configured > Duration::from_secs(2400), "a configured limit also leaves room to report the timeout: {configured:?}");
        assert_eq!(review_options_for(Some(1)).close_timeouts.start_to_close().unwrap(), Duration::from_secs(600), "the short limit keeps the old minimum");
    }

    #[test]
    fn a_timeout_is_reported_as_a_timeout_and_a_red_test_by_its_name() {
        let timeout = json!({"verdict": "red", "reds": [{"name": "<timeout>", "class": "real"}], "detail": "gate timed out after 3 s\nlast output line"});
        assert_eq!(verification_red_summary("control-tests", &timeout, 3), "control-tests: <timeout after 3 s>");
        let brief = verification_red_brief("control-tests", "sandbar", &timeout, 3);
        assert!(brief.contains("verdict red") && brief.contains("<timeout after 3 s>") && brief.contains("last output line"), "{brief}");

        let red = json!({"verdict": "red", "reds": [{"name": "test_div", "class": "real"}], "detail": "FAIL: test_div"});
        assert_eq!(verification_red_summary("control-tests", &red, 1200), "control-tests: test_div");
        let brief = verification_red_brief("control-tests", "sandbar", &red, 1200);
        assert!(brief.contains("test_div") && brief.contains("FAIL: test_div") && !brief.contains("<timeout"), "{brief}");
    }

    #[test]
    fn a_red_verification_brief_carries_the_spec_the_item_and_the_findings_or_tail() {
        let builtin = json!({"verdict": "red", "reds": ["src/a.rs:3 assigned-secret (KEY=...)"], "findings": [{"file": "src/a.rs", "line": 3, "rule": "assigned-secret", "excerpt": "KEY=..."}]});
        let brief = verification_red_brief("secrets", "app", &builtin, 540);
        assert!(brief.contains("secrets (repository app): verdict red"), "{brief}");
        assert!(brief.contains("src/a.rs:3 assigned-secret"), "{brief}");
        let spec = verification_rework_spec("the original spec", &[brief]);
        assert!(spec.starts_with("the original spec"), "{spec}");
        assert!(spec.contains("1. secrets (repository app): verdict red"), "{spec}");
        assert!(spec.contains("Run the same verification commands again"), "{spec}");
    }

    #[test]
    fn the_reviewer_sees_each_green_item_with_its_verdict_and_duration() {
        let input = task_input(vec![("tests".into(), "app".into(), "./gate".into())], &[]);
        let changed = BTreeMap::from([("app".to_owned(), "c1".to_owned())]);
        let green = BTreeMap::from([(
            "verify:tests:app".to_owned(),
            json!({"verdict": "green", "tree": "t", "elapsed_s": 2.5}),
        )]);
        let seen = review_verifications(&input, &changed, &green);
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].item, "tests");
        assert_eq!(seen[0].verdict, "green");
        assert_eq!(seen[0].duration_s, 2.5);
    }

    #[test]
    fn an_item_that_was_not_run_is_never_green_for_the_reviewer_the_approval_or_the_evidence() {
        let input = task_input(vec![("tests".into(), "app".into(), "./gate".into()), ("no-comments".into(), "app".into(), String::new())], &[("no-comments", "builtin.no-comments")]);
        let changed = BTreeMap::from([("app".to_owned(), "c1".to_owned())]);
        let green = BTreeMap::from([
            ("verify:tests:app".to_owned(), json!({"verdict": "green", "tree": "t", "elapsed_s": 2.5, "env": {"fingerprint": "fp"}})),
            ("verify:no-comments:app".to_owned(), json!({"verdict": "not-run", "tree": "t", "elapsed_s": 0.0, "note": "not run: unknown to this control plane"})),
        ]);
        let seen = review_verifications(&input, &changed, &green);
        assert_eq!(seen.iter().map(|v| (v.item.as_str(), v.verdict.as_str())).collect::<Vec<_>>(), vec![("tests", "green"), ("no-comments", "not-run")]);
        assert_eq!(approval_verifications(&input, &changed, &green), vec![("tests".to_owned(), "app".to_owned(), "green".to_owned()), ("no-comments".to_owned(), "app".to_owned(), "not-run".to_owned())]);
        assert_eq!(receipt_status(&green, "verify:no-comments:app"), "not-run");
        assert_eq!(receipt_status(&green, "verify:absent:app"), "red");
        let items = vec!["tests".to_owned(), "no-comments".to_owned()];
        assert_eq!(landing_evidence(&items, &green, "app", "t", &[]), "verifications green at tree t: tests; no-comments not run: unknown to this control plane");
        assert_eq!(landing_evidence(&items[..1], &green, "app", "t", &[]), "verifications green at tree t: tests");
        assert_eq!(landing_evidence(&items[1..], &green, "app", "t", &[]), "no verification ran at tree t: no-comments not run: unknown to this control plane");
        assert_eq!(landing_evidence(&[], &green, "app", "t", &[]), crate::history::NO_VERIFICATION_NOTE);
        let red = vec!["tests: test_div, test_mul".to_owned()];
        assert_eq!(landing_evidence(&items, &green, "app", "t", &red), "verifications at tree t after the rebase: tests green; no-comments not run: unknown to this control plane; landed red on a bot branch, on the landing receipt: tests: test_div, test_mul", "the Evidence column of a landing that carries a red names it");
        let none = BTreeMap::new();
        assert_eq!(landing_evidence(&items, &none, "app", "t", &red), "verifications at tree t after the rebase: landed red on a bot branch, on the landing receipt: tests: test_div, test_mul");
        assert_eq!(landing_evidence(&items[..1], &green, "app", "t", &["no-comments: a finding".to_owned()]), "verifications green at tree t: tests", "a red of another repository is not this landing's evidence");
        assert_eq!(receipt_for(&green, "t")["verdict"], json!("green"), "the cross-check receipt is a green one, never a not-run one");
        let only = BTreeMap::from([("verify:no-comments:app".to_owned(), json!({"verdict": "not-run", "tree": "t"}))]);
        assert_eq!(receipt_for(&only, "t"), Value::Null);
    }

    #[test]
    fn a_sandbar_only_change_does_not_run_the_gateway_item_and_a_gateway_only_change_does() {
        let items = vec![
            ("control-tests".to_owned(), "sandbar".to_owned(), "./verify.sh".to_owned()),
            ("gateway-tests".to_owned(), "sandbar-gateway".to_owned(), "./verify.sh".to_owned()),
        ];
        let sandbar = BTreeMap::from([("sandbar".to_owned(), "c1".to_owned())]);
        let only: Vec<&str> = verifications_for_changed(&items, &sandbar).into_iter().map(|(i, ..)| i.as_str()).collect();
        assert_eq!(only, vec!["control-tests"]);

        let gateway = BTreeMap::from([("sandbar-gateway".to_owned(), "c2".to_owned())]);
        let only: Vec<&str> = verifications_for_changed(&items, &gateway).into_iter().map(|(i, ..)| i.as_str()).collect();
        assert_eq!(only, vec!["gateway-tests"]);
    }
