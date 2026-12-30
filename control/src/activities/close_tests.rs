    use super::*;

    fn w(repo: &str, commit: Option<&str>) -> Value {
        json!({"repo": repo, "branch": "main", "base_commit": "b1", "commit": commit})
    }

    fn decision(worktrees: Vec<Value>, landed: &[(&str, &str)], requested: &str) -> (String, Option<String>) {
        let all = !landed.is_empty() && landed.iter().all(|(r, _)| worktrees.iter().any(|w| w["repo"] == *r && w["commit"].as_str().is_some_and(|s| !s.is_empty())));
        let l: Vec<String> = landed.iter().map(|(r, _)| r.to_string()).collect();
        close_decision(requested, Some("because"), all, &l)
    }

    #[test]
    fn a_two_repository_task_where_one_repo_changed_completes_with_only_that_commit() {
        let wts = vec![w("app", Some("c2")), w("lib", None)];
        let (s, r) = decision(wts.clone(), &[("app", "c2")], "completed");
        assert_eq!((s.as_str(), r.as_deref()), ("completed", Some("because")), "the unchanged repo needs no landing; a caller-supplied note is kept");
        let (s, r) = decision(wts, &[("app", "c2"), ("lib", "c2")], "completed");
        assert!(s == "canceled" && r.unwrap().contains("lib"), "a landed repo without a recorded commit is named");
    }

    #[test]
    fn a_close_with_nothing_landed_is_canceled_with_the_reason() {
        let (s, r) = decision(vec![w("app", None)], &[], "completed");
        assert_eq!(s, "canceled");
        assert!(r.unwrap().contains("none was handed"));
        let (s, r) = decision(vec![w("app", None)], &[], "canceled");
        assert_eq!((s.as_str(), r.as_deref()), ("canceled", Some("because")));
    }

    #[test]
    fn a_verification_timeout_says_its_seconds_and_a_red_names_the_failing_test() {
        assert_eq!(verification_reason("control-tests", &["<timeout>".into()], 1200), "verification control-tests: <timeout after 1200 s>");
        assert_eq!(verification_reason("control-tests", &["test_div".into(), "test_add".into()], 540), "verification control-tests: red (test_div, test_add)");
        assert_eq!(verification_reason("tests", &[], 540), "verification tests: red");
    }

    #[test]
    fn a_partial_multi_repository_landing_cancel_is_not_promoted_to_completed() {
        let wts = vec![w("app", Some("c2")), w("lib", None)];
        let (s, r) = decision(wts, &[], "canceled");
        assert_eq!((s.as_str(), r.as_deref()), ("canceled", Some("because")), "one landed repo out of two is not a completed task");
    }

    #[test]
    fn only_the_cancel_path_promotes_a_fully_landed_cancel() {
        let wts = vec![w("app", Some("c2")), w("lib", Some("c3"))];
        let (s, r) = decision(wts, &[("app", "c2"), ("lib", "c3")], "completed");
        assert_eq!((s.as_str(), r.as_deref()), ("completed", Some("because")));
    }

    #[test]
    fn the_approval_row_records_who_decided_and_leaves_an_old_decision_alone() {
        let decided = approval_record(&Decision { decision: "reject".into(), reason: Some("no".into()), actor: Some("ui".into()) });
        assert_eq!(decided, json!({"decision": "reject", "reason": "no", "actor": "ui"}));
        let old = approval_record(&Decision { decision: "approve".into(), reason: None, actor: None });
        assert_eq!(old["actor"], Value::Null, "no actor is not guessed");
    }

    #[test]
    fn the_history_signs_with_the_approval_rows_actor() {
        let row = |kind: &str, result: Value| crate::store::ActivityRow {
            id: 1, task_id: "t".into(), kind: kind.into(), round: Some(1), started_at: String::new(),
            elapsed_s: Some(0.0), tokens: None, turns: None, status: Some("approved".into()),
            result: Some(result), attempts: None, reason: None, attempt: Some(1),
        };
        let acts = vec![
            row("approval", json!({"decision": "approve", "actor": "nightwatch"})),
            row("land", json!({"status": "green"})),
        ];
        assert_eq!(approved_by(&acts).as_deref(), Some("nightwatch"), "the bot signs as itself");
        let person = vec![row("approval", json!({"decision": "approve", "actor": "host"}))];
        assert_eq!(approved_by(&person).as_deref(), Some("host"));
        let rejected = vec![row("approval", json!({"decision": "reject", "actor": "nightwatch"}))];
        assert_eq!(approved_by(&rejected), None, "a rejected ticket was not signed as landed");
    }

    #[test]
    fn an_item_that_was_not_run_is_not_a_red_stop_in_the_history_but_a_red_row_is() {
        let row = |kind: &str, status: &str, reason: Option<&str>| crate::store::ActivityRow {
            id: 1, task_id: "t".into(), kind: kind.into(), round: Some(1), started_at: String::new(),
            elapsed_s: Some(0.0), tokens: None, turns: None, status: Some(status.into()),
            result: None, attempts: None, reason: reason.map(str::to_owned), attempt: Some(1),
        };
        let approval = row("approval", "approved", None);
        let agent = row("agent", "done", None);
        let review = row("review", "done", None);
        let green = row("verify:tests", "green", None);
        let red = row("verify:tests", "red", Some("verification tests: red (test_div)"));
        let not_run = row("verify:no-comments", crate::builtin::NOT_RUN, Some(crate::builtin::NOT_KNOWN));
        assert_eq!(stopped_for_person(&[agent.clone(), green.clone(), not_run.clone(), approval.clone()]), None, "a task that lands with an item unknown to this control plane did not stop for a person");
        assert_eq!(stopped_for_person(&[agent.clone(), not_run.clone(), approval.clone()]), None, "the task's only item not run: landed, not stopped");
        assert_eq!(stopped_for_person(&[agent.clone(), red.clone(), not_run.clone(), approval.clone()]).as_deref(), Some("verification tests: red (test_div)"), "the red row of the last run is the stop, whatever was not run after it");
        assert_eq!(stopped_for_person(&[red.clone(), agent.clone(), green.clone(), approval.clone()]), None, "a red under the limit is followed by the rework agent, and a later green run clears it");
        assert_eq!(stopped_for_person(&[red.clone(), review.clone(), green.clone(), approval.clone()]), None, "the review row separates the runs too");
        assert_eq!(stopped_for_person(&[agent.clone(), row("verify:tests", "error", None), approval.clone()]).as_deref(), Some("verify:tests: error"), "a row that reached no verdict is still a red for the rework rule");
        assert_eq!(stopped_for_person(&[green, not_run.clone()]), None, "no approval row: nobody was stopped for");
        assert_eq!(stopped_for_person(&[]), None);
    }

    #[tokio::test]
    async fn a_task_that_lands_with_an_item_unknown_to_this_control_plane_closes_with_no_red_stop_in_its_history() {
        let d = crate::test_dir("close-not-run");
        let store = Store::open(&d.join("home")).unwrap();
        async fn history_of(store: &Store, d: &Path, task: &str, not_run: bool) -> String {
            store.insert_task(&crate::store::TaskRow {
                id: task.into(), project: "demo".into(), created_by: "host".into(), owner: None, created_at: crate::store::now(),
                tags: json!([]), title: "t".into(), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}),
                workflow: "quickdev".into(), workflow_id: Some("wf".into()), worktrees: json!([{"repo": "app", "branch": "main", "base_commit": "b1", "commit": "c2"}]), rounds: 1,
                close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
            }).unwrap();
            let agent = store.start_activity(task, "agent", Some(1)).unwrap();
            store.finish_activity(agent, 1.0, "done", None, Some(3)).unwrap();
            let tests = store.start_activity(task, "verify:tests", Some(1)).unwrap();
            store.finish_activity(tests, 0.5, "green", None, None).unwrap();
            store.set_activity_result(tests, &json!({"verdict": "green", "item": "tests", "repo": "app", "tree": "t1"})).unwrap();
            let ctx = Ctx { store: store.clone(), events: EventLog::new(), gateway: Gateway::new("http://127.0.0.1:1"), gateway_proxy: String::new(), data_dir: d.join("home") };
            let item = store.start_activity(task, "verify:no-comments", Some(1)).unwrap();
            if not_run {
                let input = crate::types::VerifyIn { task: task.into(), item: "no-comments".into(), repo: crate::types::RepoTarget { id: "app".into(), branch: "main".into(), mode: "fast-forward".into(), base_commit: "b1".into(), worktree: d.to_string_lossy().into_owned() }, commit: "c2".into(), command: String::new(), tool: Some("builtin.no-comments".into()), workspace: String::new(), timeout_s: 60, runtime: crate::types::RUNTIME_HOST.into(), run_dir: String::new() };
                futures::executor::block_on(Acts::record_not_run(&ctx, item, Instant::now(), &input, "builtin.no-comments", Some("wf".into()), Some("run-1".into()))).unwrap();
            } else {
                store.finish_activity(item, 0.5, "red", None, None).unwrap();
                store.set_activity_reason(item, Some("verification no-comments: red (1 finding(s))")).unwrap();
            }
            let approval = store.start_activity(task, "approval", Some(1)).unwrap();
            store.set_activity_result(approval, &json!({"decision": "approve", "reason": null, "actor": "host"})).unwrap();
            store.finish_activity(approval, 0.0, "approved", None, None).unwrap();
            let out = perform_close(&ctx, CloseIn {
                task: task.into(), project: "demo".into(), workspace: String::new(), title: "t".into(), desc: "d".into(),
                spec_files: Vec::new(), close_state: "completed".into(), reason: None, landed: vec![("app".into(), "c2".into())],
                history: json!({"kind": "local", "dir": d.join("history").to_string_lossy(), "run_dir": d.join(task).join("run").to_string_lossy()}),
                token_ids: Vec::new(), rounds: 1, no_checks: false, actor: None, review_note: None,
            }).await.unwrap();
            assert_eq!(out.close_state, "completed", "{:?}", out.reason);
            std::fs::read_to_string(&out.history_path).unwrap()
        }
        let clean = history_of(&store, &d, "t-not-run", true).await;
        assert!(!clean.contains("stopped for a person after a red verification"), "an item unknown to this control plane did not stop the task:\n{clean}");
        assert!(clean.contains("close_state: **completed**"), "{clean}");
        assert!(clean.contains("| tests | green |") && clean.contains("| no-comments | not-run |"), "the history records the item as not run, never green:\n{clean}");
        let stopped = history_of(&store, &d, "t-red", false).await;
        assert!(stopped.contains("- stopped for a person after a red verification: verification no-comments: red (1 finding(s))"), "a red row before the approval is still the stop:\n{stopped}");
        assert!(stopped.contains("| no-comments | red |"), "{stopped}");
        let _ = std::fs::remove_dir_all(d);
    }

    #[tokio::test]
    async fn a_control_plane_cancel_records_the_actor_on_its_close_row() {
        let d = crate::test_dir("close-actor");
        let store = Store::open(&d.join("home")).unwrap();
        store.insert_task(&crate::store::TaskRow {
            id: "261130-acto".into(), project: "demo".into(), created_by: "host".into(), owner: None, created_at: crate::store::now(),
            tags: json!([]), title: "t".into(), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}),
            workflow: "quickdev".into(), workflow_id: Some("wf".into()), worktrees: json!([]), rounds: 0,
            close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        }).unwrap();
        let ctx = Ctx { store: store.clone(), events: EventLog::new(), gateway: Gateway::new("http://127.0.0.1:1"), gateway_proxy: String::new(), data_dir: d.join("home") };
        let run_dir = d.join("run");
        let out = perform_close(&ctx, CloseIn {
            task: "261130-acto".into(), project: "demo".into(), workspace: String::new(), title: "t".into(), desc: "d".into(),
            spec_files: Vec::new(), close_state: "canceled".into(), reason: Some("cancelled".into()), landed: Vec::new(),
            history: json!({"kind": "local", "dir": d.join("history").to_string_lossy(), "run_dir": run_dir.to_string_lossy()}),
            token_ids: Vec::new(), rounds: 0, no_checks: false, actor: Some("cli".into()), review_note: None,
        }).await.unwrap();
        assert_eq!(out.close_state, "canceled");
        let close = store.last_activity_of_kind("261130-acto", "close").unwrap().unwrap();
        assert_eq!(close.result.unwrap()["actor"], "cli");
        let _ = std::fs::remove_dir_all(d);
    }

    #[tokio::test]
    async fn a_close_stops_a_scratch_process_under_the_task_directory_and_records_it() {
        let d = crate::test_dir("close-sweep-process");
        let store = Store::open(&d.join("home")).unwrap();
        store.insert_task(&crate::store::TaskRow {
            id: "261202-swp2".into(), project: "demo".into(), created_by: "host".into(), owner: None, created_at: crate::store::now(),
            tags: json!([]), title: "t".into(), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}),
            workflow: "quickdev".into(), workflow_id: Some("wf".into()), worktrees: json!([]), rounds: 0,
            close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        }).unwrap();
        let ctx = Ctx { store: store.clone(), events: EventLog::new(), gateway: Gateway::new("http://127.0.0.1:1"), gateway_proxy: String::new(), data_dir: d.join("home") };
        let run_dir = d.join("runs/261202-swp2/run");
        let task_dir = d.join("runs/261202-swp2");
        let task_home = d.join("runs/261202-swp2/scratch-home");
        let other_home = d.join("elsewhere/home");
        std::fs::create_dir_all(&run_dir).unwrap();
        std::fs::create_dir_all(&task_home).unwrap();
        std::fs::create_dir_all(&other_home).unwrap();
        use crate::cli::procs::sweep_checks::{Waiting, assert_stopped, wait_listed_under};
        use std::os::unix::process::CommandExt as _;
        let mut ours = std::process::Command::new("sh");
        ours.env("SANDBAR_HOME", &task_home).arg0(format!("SANDBAR_HOME={} sleep", task_home.display()));
        let mut other = std::process::Command::new("sh");
        other.env("SANDBAR_HOME", &other_home).arg0(format!("SANDBAR_HOME={} sleep", other_home.display()));
        let ours = Waiting::spawn(ours);
        let other = Waiting::spawn(other);
        wait_listed_under(&[task_dir.as_path()], ours.pid);
        let out = perform_close(&ctx, CloseIn {
            task: "261202-swp2".into(), project: "demo".into(), workspace: String::new(), title: "t".into(), desc: "d".into(),
            spec_files: Vec::new(), close_state: "canceled".into(), reason: Some("cancelled".into()), landed: Vec::new(),
            history: json!({"kind": "local", "dir": d.join("history").to_string_lossy(), "run_dir": run_dir.to_string_lossy()}),
            token_ids: Vec::new(), rounds: 0, no_checks: false, actor: None, review_note: None,
        }).await.unwrap();
        assert_eq!(out.close_state, "canceled");
        assert!(crate::cli::procs::alive(other.pid), "a process with another home is left alone");
        let close = store.last_activity_of_kind("261202-swp2", "close").unwrap().unwrap();
        let result = close.result.unwrap();
        let rec = result["processes_stopped"].as_array().and_then(|a| a.iter().find(|r| r["pid"] == json!(ours.pid))).unwrap_or_else(|| panic!("the close row says what it found: {result}"));
        assert_stopped(rec, ours.pid, "the scratch process under the task directory");
        let _ = std::fs::remove_dir_all(d);
    }

    #[tokio::test]
    async fn a_close_sweeps_an_experiment_copy_a_killed_review_left_behind() {
        let d = crate::test_dir("close-sweep-experiment");
        let store = Store::open(&d.join("home")).unwrap();
        let task = "261208-expS";
        store.insert_task(&crate::store::TaskRow {
            id: task.into(), project: "demo".into(), created_by: "host".into(), owner: None, created_at: crate::store::now(),
            tags: json!([]), title: "t".into(), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}),
            workflow: "quickdev".into(), workflow_id: Some("wf".into()),
            worktrees: json!([{"repo": "app", "branch": "main", "base_commit": "b1", "commit": "c2"}]),
            rounds: 1, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        }).unwrap();
        let ctx = Ctx { store: store.clone(), events: EventLog::new(), gateway: Gateway::new("http://127.0.0.1:1"), gateway_proxy: String::new(), data_dir: d.join("home") };
        let main = d.join("runs/repo/app");
        std::fs::create_dir_all(&main).unwrap();
        let git = |dir: &Path, args: &[&str]| crate::project::git_clean(dir, args).unwrap();
        git(&main, &["init", "-q", "-b", "main"]);
        std::fs::write(main.join("calc.py"), "def add(a, b):\n    return a + b\n").unwrap();
        git(&main, &["add", "-A"]);
        git(&main, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "init"]);
        let base = git(&main, &["rev-parse", "HEAD"]).trim().to_owned();
        let run_dir = d.join("runs").join(task).join("run");
        std::fs::create_dir_all(&run_dir).unwrap();
        let wt = crate::types::task_worktree_dir(run_dir.parent().unwrap(), task, "app");
        crate::worktrees::create(&main, &wt, &base).unwrap();
        let copy = run_dir.join("state/review-1/experiment/app");
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        git(&wt, &["worktree", "add", "--detach", "-q", &copy.to_string_lossy(), &base]);
        std::fs::write(copy.join("calc.py"), "def add(a, b):\n    return a - b\n").unwrap();
        assert!(copy.join(".git").is_file(), "the killed round left a real worktree of the repository");
        let out = perform_close(&ctx, CloseIn {
            task: task.into(), project: "demo".into(), workspace: String::new(), title: "t".into(), desc: "d".into(),
            spec_files: Vec::new(), close_state: "canceled".into(), reason: Some("cancelled".into()), landed: Vec::new(),
            history: json!({"kind": "local", "dir": d.join("history").to_string_lossy(), "run_dir": run_dir.to_string_lossy()}),
            token_ids: Vec::new(), rounds: 1, no_checks: false, actor: None, review_note: None,
        }).await.unwrap();
        assert_eq!(out.close_state, "canceled");
        let close = store.last_activity_of_kind(task, "close").unwrap().unwrap();
        let result = close.result.unwrap();
        let cleanup = result["cleanup"].as_array().cloned().unwrap_or_default();
        assert!(cleanup.iter().any(|c| c == "pi state removed"), "the sweep removed the state the copy lived in: {result}");
        assert!(!copy.exists(), "the copy is gone with the state directory");
        assert!(!wt.exists(), "the task worktree is gone too");
        let listed = git(&main, &["worktree", "list", "--porcelain"]);
        assert_eq!(listed.matches("worktree ").count(), 1, "only the repository's own checkout is registered: {listed}");
        assert!(!listed.contains("state/review-"), "no administrative entry is left for the copy: {listed}");
        let _ = std::fs::remove_dir_all(d);
    }

    #[tokio::test]
    async fn a_close_with_nowhere_to_write_records_no_history_and_still_closes() {
        let d = crate::test_dir("close-no-history");
        let store = Store::open(&d.join("home")).unwrap();
        store.insert_task(&crate::store::TaskRow {
            id: "261202-noHi".into(), project: "gone".into(), created_by: "host".into(), owner: None, created_at: crate::store::now(),
            tags: json!([]), title: "t".into(), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}),
            workflow: "quickdev".into(), workflow_id: Some("wf".into()), worktrees: json!([]), rounds: 0,
            close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        }).unwrap();
        let ctx = Ctx { store: store.clone(), events: EventLog::new(), gateway: Gateway::new("http://127.0.0.1:1"), gateway_proxy: String::new(), data_dir: d.join("home") };
        let out = perform_close(&ctx, CloseIn {
            task: "261202-noHi".into(), project: "gone".into(), workspace: String::new(), title: "t".into(), desc: "d".into(),
            spec_files: Vec::new(), close_state: "canceled".into(), reason: Some("project gone removed (--force)".into()), landed: Vec::new(),
            history: Value::Null,
            token_ids: Vec::new(), rounds: 0, no_checks: false, actor: None, review_note: None,
        }).await.unwrap();
        assert_eq!(out.close_state, "canceled", "the task closes even with nowhere to write");
        assert_eq!(out.history_path, "", "no history file was written");
        let skipped = out.history_skipped.clone().unwrap_or_default();
        assert!(skipped.contains("not written") && skipped.contains("workspace is gone"), "{skipped}");
        let t = store.task("261202-noHi").unwrap().unwrap();
        assert_eq!(t.close_state.as_deref(), Some("canceled"));
        let close = store.last_activity_of_kind("261202-noHi", "close").unwrap().unwrap();
        let result = close.result.unwrap();
        assert_eq!(result["history_path"], "");
        assert!(result["history_skipped"].as_str().unwrap_or("").contains("workspace is gone"), "{result}");
        assert!(!d.join("history").exists(), "nothing was written where a history would have gone");
        let _ = std::fs::remove_dir_all(d);
    }

    #[tokio::test]
    async fn a_close_revokes_the_token_a_review_row_recorded() {
        let d = crate::test_dir("close-review-token");
        let store = Store::open(&d.join("home")).unwrap();
        store.insert_task(&crate::store::TaskRow {
            id: "261130-rvTk".into(), project: "demo".into(), created_by: "host".into(), owner: None, created_at: crate::store::now(),
            tags: json!([]), title: "t".into(), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}),
            workflow: "quickdev".into(), workflow_id: Some("wf".into()), worktrees: json!([]), rounds: 0,
            close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        }).unwrap();
        let review = store.start_activity("261130-rvTk", "review", Some(1)).unwrap();
        store.set_activity_tokens(review, &json!({"token_id": "tok-review"}), None).unwrap();
        let ctx = Ctx { store: store.clone(), events: EventLog::new(), gateway: Gateway::new("http://127.0.0.1:1"), gateway_proxy: String::new(), data_dir: d.join("home") };
        let run_dir = d.join("run");
        let out = perform_close(&ctx, CloseIn {
            task: "261130-rvTk".into(), project: "demo".into(), workspace: String::new(), title: "t".into(), desc: "d".into(),
            spec_files: Vec::new(), close_state: "canceled".into(), reason: Some("cancelled".into()), landed: Vec::new(),
            history: json!({"kind": "local", "dir": d.join("history").to_string_lossy(), "run_dir": run_dir.to_string_lossy()}),
            token_ids: Vec::new(), rounds: 0, no_checks: false, actor: Some("cli".into()), review_note: None,
        }).await.unwrap();
        assert!(out.tokens_revoked.iter().any(|r| r.starts_with("tok-review:")), "{:?}", out.tokens_revoked);
        let _ = std::fs::remove_dir_all(d);
    }


    struct KeptFixture {
        d: PathBuf,
        repo: PathBuf,
        wt: PathBuf,
        run_dir: PathBuf,
        base: String,
        task: String,
        store: Store,
    }

    fn kept_fixture(tag: &str) -> KeptFixture {
        let d = crate::test_dir(tag);
        let ws = d.join("ws");
        let repo = ws.join("app");
        std::fs::create_dir_all(&repo).unwrap();
        let g = |a: &[&str]| crate::project::git(&repo, a).unwrap();
        g(&["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("f"), "one").unwrap();
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
        let base = g(&["rev-parse", "HEAD"]);
        let task = "261130-keep".to_owned();
        let run_dir = ws.join(".sandbar/runs").join(&task).join("run");
        std::fs::create_dir_all(&run_dir).unwrap();
        let wt = crate::types::task_worktree_dir(run_dir.parent().unwrap(), &task, "app");
        crate::worktrees::create(&repo, &wt, &base).unwrap();
        let store = Store::open(&d.join("home")).unwrap();
        KeptFixture { d, repo, wt, run_dir, base, task, store }
    }

    fn change(f: &KeptFixture) -> String {
        std::fs::write(f.wt.join("f"), "two").unwrap();
        let g = |a: &[&str]| crate::project::git(&f.wt, a).unwrap();
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "two"]);
        g(&["rev-parse", "HEAD"])
    }

    fn insert(f: &KeptFixture, commit: Option<&str>) {
        f.store.insert_task(&crate::store::TaskRow {
            id: f.task.clone(), project: "demo".into(), created_by: "host".into(), owner: None, created_at: crate::store::now(),
            tags: json!([]), title: "t".into(), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}),
            workflow: "quickdev".into(), workflow_id: Some("wf".into()),
            worktrees: json!([{"repo": "app", "branch": "main", "base_commit": f.base, "commit": commit}]),
            rounds: 0, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        }).unwrap();
    }

    async fn close_it(f: &KeptFixture, close_state: &str, landed: Vec<(String, String)>) -> (CloseOut, String) {
        let ctx = Ctx { store: f.store.clone(), events: EventLog::new(), gateway: Gateway::new("http://127.0.0.1:1"), gateway_proxy: String::new(), data_dir: f.d.join("home") };
        let ws = f.run_dir.parent().unwrap().parent().unwrap().parent().unwrap().parent().unwrap();
        let out = perform_close(&ctx, CloseIn {
            task: f.task.clone(), project: "demo".into(), workspace: ws.to_string_lossy().into_owned(), title: "t".into(), desc: "d".into(),
            spec_files: Vec::new(), close_state: close_state.into(), reason: Some("because".into()), landed,
            history: json!({"kind": "local", "dir": ws.join(".sandbar/history").to_string_lossy(), "run_dir": f.run_dir.to_string_lossy()}),
            token_ids: Vec::new(), rounds: 0, no_checks: false, actor: None, review_note: None,
        }).await.unwrap();
        let md = std::fs::read_to_string(&out.history_path).unwrap();
        (out, md)
    }

    fn branch_tip(f: &KeptFixture) -> Option<String> {
        crate::project::git(&f.repo, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/sandbar/{}", f.task)]).ok()
    }

    #[tokio::test]
    async fn a_canceled_task_keeps_the_agents_commit_on_its_branch_then_removes_the_worktree() {
        let f = kept_fixture("close-keep-canceled");
        let c = change(&f);
        insert(&f, None);
        let (out, md) = close_it(&f, "canceled", Vec::new()).await;
        assert_eq!(out.close_state, "canceled");
        assert_eq!(branch_tip(&f), Some(c.clone()), "the task branch is at the agent's commit");
        assert!(!f.wt.exists(), "the worktree is still removed");
        let t = f.store.task(&f.task).unwrap().unwrap();
        assert_eq!(t.worktrees[0]["kept_branch"], format!("sandbar/{}", f.task));
        assert_eq!(t.worktrees[0]["kept_commit"], c);
        assert_eq!(t.worktrees[0]["kept"], true);
        assert!(md.contains(&format!("Work kept on branch sandbar/{} in app at {c}", f.task)), "{md}");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[tokio::test]
    async fn a_completed_task_keeps_its_branch_too() {
        let f = kept_fixture("close-keep-completed");
        let c = change(&f);
        insert(&f, Some(&c));
        let (out, md) = close_it(&f, "completed", vec![("app".into(), c.clone())]).await;
        assert_eq!(out.close_state, "completed");
        assert_eq!(branch_tip(&f), Some(c.clone()));
        assert!(!f.wt.exists());
        assert!(md.contains(&format!("Work kept on branch sandbar/{} in app at {c}", f.task)), "{md}");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[tokio::test]
    async fn a_close_removes_the_build_output_and_the_close_row_names_its_size() {
        let f = kept_fixture("close-build-output");
        for m in ["control", "agent", "ui"] {
            std::fs::create_dir_all(f.wt.join(m)).unwrap();
            std::fs::write(f.wt.join(m).join("Cargo.toml"), "[package]\n").unwrap();
        }
        let c = change(&f);
        insert(&f, Some(&c));
        let put = |rel: &str, n: usize| {
            let p = f.wt.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "x".repeat(n)).unwrap();
        };
        put("target/debug/x", 4000);
        put("control/target/x", 1000);
        put("agent/target/x", 2000);
        put("ui/target/release/x", 3000);
        let stale = f.run_dir.parent().unwrap().join(format!("{}-gone", f.task));
        std::fs::create_dir_all(stale.join("target")).unwrap();
        std::fs::write(stale.join("target/x"), "y".repeat(500)).unwrap();
        let task_dir = f.run_dir.parent().unwrap().to_path_buf();
        let (_, md) = close_it(&f, "completed", vec![("app".into(), c.clone())]).await;
        assert!(!f.wt.exists(), "the worktree goes");
        assert!(crate::disk::task_targets(&task_dir).is_empty(), "no target directory is left under the task: {:?}", crate::disk::task_targets(&task_dir));
        assert!(!stale.join("target").exists(), "a stale worktree's build output goes too");
        let close = f.store.last_activity_of_kind(&f.task, "close").unwrap().unwrap();
        let result = close.result.clone().unwrap();
        let bytes = result["build_output"]["bytes"].as_u64().unwrap_or(0);
        assert_eq!(bytes, 4000 + 1000 + 2000 + 3000 + 500, "the close row names what the build output held: {result}");
        assert_eq!(result["build_output"]["dirs"], json!(5), "every target directory under the task is named: {result}");
        assert_eq!(result["build_output"]["removed"], json!("10.3 KiB"));
        assert!(
            result["cleanup"].as_array().unwrap().iter().any(|c| c.as_str().unwrap_or("").starts_with("build output removed: 10.3 KiB in 5 target directories")),
            "{result}"
        );
        assert!(!md.contains("target/"), "the kept work is the history and the branch, never the build output");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[tokio::test]
    async fn a_close_sweeps_a_measured_tree_s_build_output_with_the_task_s_and_removes_the_tree_with_its_directory() {
        let f = kept_fixture("close-measured-tree");
        let c = change(&f);
        insert(&f, Some(&c));
        let target = RepoTarget { id: "app".into(), branch: "main".into(), mode: String::new(), base_commit: f.base.clone(), worktree: f.wt.to_string_lossy().into_owned() };
        let at = measured::measured_trees(&measured::MeasuredIn { task: f.task.clone(), repos: vec![target], commits: BTreeMap::from([("app".to_owned(), c.clone())]) }).unwrap();
        let tree = PathBuf::from(&at.repos[0].worktree);
        std::fs::create_dir_all(tree.join("ui")).unwrap();
        std::fs::write(tree.join("ui/Cargo.toml"), "[package]\n").unwrap();
        let put = |root: &Path, rel: &str, n: usize| {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "x".repeat(n)).unwrap();
        };
        put(&tree, "target/debug/x", 4000);
        put(&tree, "ui/target/release/x", 3000);
        put(&f.wt, "target/debug/x", 2000);
        let task_dir = f.run_dir.parent().unwrap();
        let (_, md) = close_it(&f, "completed", vec![("app".into(), c.clone())]).await;
        assert!(!f.wt.exists() && !tree.exists(), "the task's worktree and its measured tree both go");
        assert!(!task_dir.join(MEASURED_TREES_DIR).exists(), "and the directory that held the measured tree: nothing of a measuring outlives the close");
        assert!(crate::disk::task_targets(task_dir).is_empty(), "no target directory is left under the task: {:?}", crate::disk::task_targets(task_dir));
        let close = f.store.last_activity_of_kind(&f.task, "close").unwrap().unwrap();
        let result = close.result.clone().unwrap();
        assert_eq!(result["build_output"]["bytes"], json!(4000 + 3000 + 2000), "the close row names the measured tree's build output with the worktree's: {result}");
        assert_eq!(result["build_output"]["dirs"], json!(3), "every target directory under the task is named, the measured tree's members too: {result}");
        let cleanup: Vec<&str> = result["cleanup"].as_array().unwrap().iter().map(|c| c.as_str().unwrap_or("")).collect();
        assert!(cleanup.contains(&"measured tree app removed"), "{cleanup:?}");
        assert!(!cleanup.iter().any(|c| c.contains("NOT removed")), "{cleanup:?}");
        let listed = crate::project::git(&f.repo, &["worktree", "list", "--porcelain"]).unwrap();
        assert!(!listed.contains(&format!("worktree {}", tree.display())) && !listed.contains(&format!("worktree {}", f.wt.display())), "no administrative entry is left for either: {listed}");
        assert!(!md.contains("target/"), "the kept work is the history and the branch, never the build output");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[tokio::test]
    async fn a_close_removes_the_user_documents_the_control_plane_put_beside_the_task_s_measured_trees() {
        let f = kept_fixture("close-knowledge-beside");
        let c = change(&f);
        let knowledge = f.d.join("ws/knowledge");
        std::fs::create_dir_all(knowledge.join("user/guide")).unwrap();
        std::fs::write(knowledge.join("sandbar.project"), "version = 1\nname = \"demo\"\n\n[[knowledges]]\nid = \"user\"\npath = \"user\"\n").unwrap();
        let g = |a: &[&str]| crate::project::git(&knowledge, a).unwrap();
        g(&["init", "-q", "-b", "main"]);
        std::fs::write(knowledge.join("user/guide/refusals.md"), "one").unwrap();
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
        let opening = g(&["rev-parse", "HEAD"]);
        f.store.upsert_project("demo", f.d.join("ws").to_str().unwrap()).unwrap();
        f.store.insert_task(&crate::store::TaskRow {
            id: f.task.clone(), project: "demo".into(), created_by: "host".into(), owner: None, created_at: crate::store::now(),
            tags: json!([]), title: "t".into(), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}),
            workflow: "quickdev".into(), workflow_id: Some("wf".into()),
            worktrees: json!([{"repo": "app", "branch": "main", "base_commit": f.base, "commit": Some(&c)}]),
            rounds: 0, close_state: None, modified_at: crate::store::now(), interrupts: 0,
            bases: json!({"app": {"branch": "main", "base_commit": f.base}, "knowledge": {"branch": "main", "base_commit": opening}}),
        }).unwrap();
        let target = RepoTarget { id: "app".into(), branch: "main".into(), mode: String::new(), base_commit: f.base.clone(), worktree: f.wt.to_string_lossy().into_owned() };
        let out = measured::measured_trees_of(&f.store, &measured::MeasuredIn { task: f.task.clone(), repos: vec![target], commits: BTreeMap::from([("app".to_owned(), c.clone())]) }).unwrap();
        let tree = PathBuf::from(&out.repos[0].worktree);
        let task_dir = f.run_dir.parent().unwrap();
        let beside = measured::measured_tree_dir(task_dir, &f.task, "knowledge");
        assert!(beside.join(".git").is_file(), "the measuring put the user documents beside the task's tree, for a repository the task did not open");
        let _ = close_it(&f, "completed", vec![("app".into(), c.clone())]).await;
        assert!(!tree.exists() && !beside.exists(), "the close removes the task's measured tree and the user documents beside it");
        assert!(!task_dir.join(MEASURED_TREES_DIR).exists(), "and the directory that held them: nothing of a measuring outlives the close");
        let close = f.store.last_activity_of_kind(&f.task, "close").unwrap().unwrap();
        let cleanup = close.result.as_ref().unwrap()["cleanup"].as_array().unwrap().iter().map(|c| c.as_str().unwrap_or("").to_owned()).collect::<Vec<_>>();
        assert!(cleanup.contains(&"measured tree knowledge removed, the user documents beside the task's trees".to_owned()), "{cleanup:?}");
        assert!(!cleanup.iter().any(|c| c.contains("NOT removed")), "{cleanup:?}");
        let listed = crate::project::git(&knowledge, &["worktree", "list", "--porcelain"]).unwrap();
        assert!(!listed.contains(&format!("worktree {}", beside.display())), "no administrative entry is left for it: {listed}");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[tokio::test]
    async fn a_retried_close_still_names_the_bytes_its_first_attempt_removed() {
        let f = kept_fixture("close-build-output-retry");
        std::fs::create_dir_all(f.wt.join("target/debug")).unwrap();
        std::fs::write(f.wt.join("target/debug/x"), "x".repeat(7000)).unwrap();
        insert(&f, None);
        let ws = f.run_dir.parent().unwrap().parent().unwrap().parent().unwrap().parent().unwrap();
        std::fs::write(f.d.join("blocked"), "not a directory").unwrap();
        let ctx = Ctx { store: f.store.clone(), events: EventLog::new(), gateway: Gateway::new("http://127.0.0.1:1"), gateway_proxy: String::new(), data_dir: f.d.join("home") };
        let first = perform_close(&ctx, CloseIn {
            task: f.task.clone(), project: "demo".into(), workspace: ws.to_string_lossy().into_owned(), title: "t".into(), desc: "d".into(),
            spec_files: Vec::new(), close_state: "canceled".into(), reason: Some("because".into()), landed: Vec::new(),
            history: json!({"kind": "local", "dir": f.d.join("blocked/history").to_string_lossy(), "run_dir": f.run_dir.to_string_lossy()}),
            token_ids: Vec::new(), rounds: 0, no_checks: false, actor: None, review_note: None,
        }).await.unwrap();
        assert!(first.history_error.is_some(), "the history write failed and the close says so: {first:?}");
        assert!(!f.wt.join("target").exists(), "the build output went before the failing step");
        let rows = f.store.activities_of(&f.task).unwrap();
        let first_row = rows.iter().filter(|a| a.kind == "close").next_back().expect("the first attempt's close row").clone();
        assert_eq!(first_row.result.as_ref().and_then(|r| r.get("build_output")).and_then(|b| b.get("bytes")), Some(&json!(7000)), "the attempt that removed it puts the bytes on its row at once");
        assert_eq!(f.store.task(&f.task).unwrap().unwrap().close_state.as_deref(), Some("canceled"), "the task reads closed, so a prune finishes what a crash mid-close leaves behind");
        let (out, _md) = close_it(&f, "canceled", Vec::new()).await;
        assert_eq!(out.close_state, "canceled");
        let row = f.store.last_activity_of_kind(&f.task, "close").unwrap().unwrap();
        let result = row.result.clone().unwrap();
        assert_eq!(result["build_output"]["bytes"], json!(7000), "the retry names the bytes the first attempt removed: {result}");
        assert_eq!(result["build_output"]["dirs"], json!(1));
        assert_eq!(result["build_output"]["earlier_attempt"], json!(first_row.id));
        assert!(result["cleanup"].as_array().unwrap().iter().any(|c| c.as_str().unwrap_or("").contains("removed by an earlier attempt of this close")), "{result}");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[tokio::test]
    async fn a_close_that_cannot_write_its_history_is_recorded_on_the_task() {
        let f = kept_fixture("close-history-error");
        let c = change(&f);
        insert(&f, Some(&c));
        let ctx = Ctx { store: f.store.clone(), events: EventLog::new(), gateway: Gateway::new("http://127.0.0.1:1"), gateway_proxy: String::new(), data_dir: f.d.join("home") };
        let ws = f.run_dir.parent().unwrap().parent().unwrap().parent().unwrap().parent().unwrap();
        let history = json!({"kind": "knowledge", "repo_dir": f.repo.to_string_lossy(), "sub_dir": ws.join("history").to_string_lossy(), "run_dir": f.run_dir.to_string_lossy()});
        let out = perform_close(&ctx, CloseIn {
            task: f.task.clone(), project: "demo".into(), workspace: ws.to_string_lossy().into_owned(), title: "t".into(), desc: "d".into(),
            spec_files: Vec::new(), close_state: "completed".into(), reason: None, landed: vec![("app".to_owned(), c.clone())],
            history, token_ids: Vec::new(), rounds: 1, no_checks: false, actor: None, review_note: None,
        }).await.expect("a history the close cannot write is recorded, not thrown away");
        assert_eq!(out.close_state, "completed");
        assert_eq!(out.history_path, "", "no history file was written");
        let err = out.history_error.clone().expect("the close answers with the reason the history is not there");
        assert!(err.contains("is not inside"), "the reason names the path problem: {err}");
        assert_eq!(f.store.task(&f.task).unwrap().unwrap().close_state.as_deref(), Some("completed"));
        let close = f.store.last_activity_of_kind(&f.task, "close").unwrap().unwrap();
        assert!(close.status.clone().unwrap_or_default().contains("history not written"), "{:?}", close.status);
        let result = close.result.clone().unwrap();
        assert_eq!(result["history_error"], json!(err));
        assert_eq!(result["history_path"], "");
        assert_eq!(crate::history::history_error(&f.store.activities_of(&f.task).unwrap()), Some(err.clone()));
        let events = ctx.events.after(0);
        assert!(events.iter().any(|e| e.change["state"] == "closed" && e.change["history_error"] == json!(err)), "the close event says why: {events:?}");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[tokio::test]
    async fn a_close_leaves_build_output_out_of_the_kept_uncommitted_work() {
        let f = kept_fixture("close-build-output-wip");
        insert(&f, None);
        std::fs::write(f.wt.join("f"), "dirty").unwrap();
        std::fs::create_dir_all(f.wt.join("target/debug")).unwrap();
        std::fs::write(f.wt.join("target/debug/big"), "x".repeat(9000)).unwrap();
        let (out, _) = close_it(&f, "canceled", Vec::new()).await;
        assert_eq!(out.close_state, "canceled");
        let tip = branch_tip(&f).expect("the WIP branch exists");
        let files = crate::project::git(&f.repo, &["ls-tree", "-r", "--name-only", &tip]).unwrap();
        assert!(files.lines().any(|l| l == "f"), "the source is kept: {files}");
        assert!(!files.contains("target/"), "the build output is not kept: {files}");
        let close = f.store.last_activity_of_kind(&f.task, "close").unwrap().unwrap();
        assert_eq!(close.result.unwrap()["build_output"]["bytes"], json!(9000));
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[tokio::test]
    async fn a_task_with_no_change_leaves_no_branch() {
        let f = kept_fixture("close-keep-unchanged");
        insert(&f, None);
        let (_, md) = close_it(&f, "canceled", Vec::new()).await;
        assert_eq!(branch_tip(&f), None, "an unchanged worktree gets no task branch");
        assert!(!f.wt.exists());
        let t = f.store.task(&f.task).unwrap().unwrap();
        assert!(t.worktrees[0]["kept_branch"].is_null());
        assert_eq!(t.worktrees[0]["kept"], false);
        assert!(!md.contains("Work kept on branch"), "{md}");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[tokio::test]
    async fn a_cancel_keeps_uncommitted_work_on_the_task_branch_before_removing_the_worktree() {
        let f = kept_fixture("close-keep-wip");
        insert(&f, None);
        std::fs::write(f.wt.join("f"), "dirty").unwrap();
        std::fs::write(f.wt.join("new.txt"), "new").unwrap();
        let head_before = crate::project::git(&f.wt, &["rev-parse", "HEAD"]).unwrap();
        let (out, md) = close_it(&f, "canceled", Vec::new()).await;
        assert_eq!(out.close_state, "canceled");
        let tip = branch_tip(&f).expect("the WIP branch exists");
        let parent = crate::project::git(&f.repo, &["rev-parse", &format!("{tip}^")]).unwrap();
        assert_eq!(parent, head_before, "the WIP commit sits on the worktree HEAD, which was never moved");
        let msg = crate::project::git(&f.repo, &["log", "-1", "--format=%B", &tip]).unwrap();
        assert!(msg.starts_with("wip: canceled: because"), "{msg}");
        assert!(msg.contains(&format!("branch sandbar/{}", f.task)), "{msg}");
        assert_eq!(crate::project::git(&f.repo, &["show", &format!("{tip}:f")]).unwrap(), "dirty");
        assert_eq!(crate::project::git(&f.repo, &["show", &format!("{tip}:new.txt")]).unwrap(), "new");
        assert!(!f.wt.exists(), "the worktree is still removed after the work is kept");
        let t = f.store.task(&f.task).unwrap().unwrap();
        assert_eq!(t.worktrees[0]["kept"], true);
        assert_eq!(t.worktrees[0]["kept_commit"], tip);
        assert_eq!(t.worktrees[0]["wip_commit"], tip);
        assert!(md.contains(&format!("Work kept on branch sandbar/{} in app", f.task)), "{md}");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[tokio::test]
    async fn a_cancel_writes_a_patch_when_the_task_branch_cannot_be_used() {
        let f = kept_fixture("close-keep-wip-patch");
        insert(&f, None);
        let g = |a: &[&str]| crate::project::git(&f.repo, a).unwrap();
        let tree = g(&["rev-parse", "HEAD^{tree}"]);
        let unrelated = g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit-tree", &tree, "-m", "someone else"]);
        g(&["update-ref", &format!("refs/heads/sandbar/{}", f.task), &unrelated]);
        std::fs::write(f.wt.join("f"), "dirty").unwrap();
        let (out, _md) = close_it(&f, "canceled", Vec::new()).await;
        assert_eq!(out.close_state, "canceled");
        assert_eq!(branch_tip(&f), Some(unrelated), "the unrelated branch is left alone");
        let patch = f.run_dir.join("agent-wip.patch");
        assert!(patch.is_file(), "the uncommitted work is in agent-wip.patch");
        assert!(std::fs::read_to_string(&patch).unwrap().contains("dirty"));
        let t = f.store.task(&f.task).unwrap().unwrap();
        assert_eq!(t.worktrees[0]["wip_patch"], patch.to_string_lossy().as_ref());
        let close = f.store.last_activity_of_kind(&f.task, "close").unwrap().unwrap();
        assert_eq!(close.result.unwrap()["wip"][0]["patch"], patch.to_string_lossy().as_ref());
        assert!(!f.wt.exists());
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[tokio::test]
    async fn an_existing_branch_pointing_elsewhere_is_left_alone_and_the_close_records_it() {
        let f = kept_fixture("close-keep-existing");
        let g = |a: &[&str]| crate::project::git(&f.repo, a).unwrap();
        std::fs::write(f.repo.join("other"), "other").unwrap();
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "other"]);
        let other = g(&["rev-parse", "HEAD"]);
        g(&["branch", &format!("sandbar/{}", f.task), &other]);
        let c = change(&f);
        insert(&f, None);
        let (_, md) = close_it(&f, "canceled", Vec::new()).await;
        assert_eq!(branch_tip(&f), Some(other.clone()), "a branch a person could have moved is not moved");
        assert_ne!(branch_tip(&f), Some(c));
        assert!(!f.wt.exists());
        let t = f.store.task(&f.task).unwrap().unwrap();
        assert_eq!(t.worktrees[0]["kept"], false);
        assert_eq!(t.worktrees[0]["kept_commit"], other);
        assert!(t.worktrees[0]["kept_note"].as_str().unwrap().contains("not moved"), "{}", t.worktrees[0]);
        assert!(md.contains("Work NOT kept on branch") && md.contains("not moved"), "{md}");
        let _ = std::fs::remove_dir_all(f.d);
    }
