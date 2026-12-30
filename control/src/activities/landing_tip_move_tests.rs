    use super::*;
    use crate::store::{Store, TaskRow};

    fn g(dir: &Path, a: &[&str]) -> String {
        crate::project::git(dir, a).unwrap()
    }

    fn commit(dir: &Path, msg: &str) {
        g(dir, &["add", "-A"]);
        g(dir, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", msg]);
    }

    fn summary() -> BTreeMap<String, String> {
        BTreeMap::from([
            ("What".to_owned(), "C1: the second task".to_owned()),
            ("Why".to_owned(), "two tasks at one base".to_owned()),
            ("Evidence".to_owned(), "verifications green".to_owned()),
            ("Rulings".to_owned(), "none".to_owned()),
            ("Leftovers".to_owned(), "none".to_owned()),
        ])
    }

    struct SameBase {
        d: PathBuf,
        main: PathBuf,
        one: PathBuf,
        two: PathBuf,
        base: String,
        one_commit: String,
        two_commit: String,
        one_task: String,
        two_task: String,
    }

    fn same_base(tag: &str) -> SameBase {
        let d = crate::test_dir(tag);
        let main = d.join("app");
        std::fs::create_dir_all(&main).unwrap();
        g(&main, &["init", "-q", "-b", "main"]);
        std::fs::write(main.join("calc.py"), "def div(a, b):\n    return a / b\n").unwrap();
        commit(&main, "base");
        let base = g(&main, &["rev-parse", "HEAD"]);
        let mut made = Vec::new();
        for (task, file, text) in [
            ("261130-one", "docs/DIV.md", "div: exact quotient\n"),
            ("261130-two", "mathx.py", "def mul(a, b):\n    return a * b\n"),
        ] {
            let wt = d.join("runs").join(task).join(format!("{task}-app"));
            crate::worktrees::create(&main, &wt, &base).unwrap();
            if let Some(parent) = wt.join(file).parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(wt.join(file), text).unwrap();
            commit(&wt, task);
            let head = g(&wt, &["rev-parse", "HEAD"]);
            made.push((wt, head));
        }
        let (one, one_commit) = made.remove(0);
        let (two, two_commit) = made.remove(0);
        SameBase { d, main, one, two, base, one_commit, two_commit, one_task: "261130-one".into(), two_task: "261130-two".into() }
    }

    fn insert_task(store: &Store, task: &str, base: &str) {
        store
            .insert_task(&TaskRow {
                id: task.into(), project: "demo".into(), created_by: "host".into(), owner: None, created_at: crate::store::now(),
                tags: json!([]), title: "t".into(), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}),
                workflow: "quickdev".into(), workflow_id: Some("wf".into()),
                worktrees: json!([{"repo": "app", "branch": "main", "base_commit": base, "commit": null}]),
                rounds: 0, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
            })
            .unwrap();
    }

    fn record_rebase_row(store: &Store, task: &str, repo: &str, r: &rebase::SyncResult) -> i64 {
        let act = store.start_activity(task, "rebase", Some(1)).unwrap();
        store.finish_activity(act, 0.0, &r.outcome, None, None).unwrap();
        store.set_activity_reason(act, r.reason.as_deref()).unwrap();
        store.set_activity_result(act, &json!({
            "repo": repo, "branch": "main", "outcome": r.outcome, "old_commit": r.old_commit,
            "new_commit": r.new_commit, "onto": r.onto, "tree": r.tree, "conflicts": r.conflicts,
            "reason": r.reason, "activity_id": act,
        })).unwrap();
        act
    }

    fn record_green_verify(store: &Store, task: &str, item: &str, repo: &str, tree: &str, run: &str) {
        let act = store.start_activity(task, &format!("verify:{item}"), Some(1)).unwrap();
        store.finish_activity(act, 0.0, "green", None, None).unwrap();
        store.set_activity_result(act, &json!({
            "verdict": "green", "item": item, "repo": repo, "tree": tree,
            "fingerprint": "fp-runner", "workflow_id": "wf", "run_id": run,
            "reds": [], "findings": [], "builtin": false,
        })).unwrap();
    }

    fn application(problem: LandProblem) -> ApplicationFailure {
        match problem.into_activity_error() {
            ActivityError::Application(app) => *app,
            other => panic!("the landing must fail with an application failure: {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_task_whose_tip_moved_after_its_rebase_check_rebases_reverifies_and_completes() {
        let f = same_base("land-c1-second-task");
        let store = Store::open(&f.d.join("home")).unwrap();
        let run_id = "run-c1";
        insert_task(&store, &f.two_task, &f.base);

        let early = rebase::sync(&f.two, "main", &f.two_commit, Some(&f.two_task)).unwrap();
        assert_eq!(early.outcome, "up-to-date", "{early:?}");

        let first = unverified::land_commit(&f.one, "main", &f.one_commit, &f.one_task, &summary()).unwrap();
        assert_eq!(g(&f.main, &["rev-parse", "refs/heads/main"]), first.commit);

        let tip = stale_base(&f.two, "main", &f.two_commit, &f.two_task).expect("the check runs");
        assert_eq!(tip.as_deref(), Some(first.commit.as_str()), "the landing sees the tip the first task left");
        let problem = LandProblem::StaleBase(unverified::non_fast_forward("main", &first.commit, &f.two_commit));
        let reason = problem.reason();
        assert!(reason.contains(&format!("commit {} is not a descendant of main tip {}", f.two_commit, first.commit)), "{reason}");
        assert!(reason.contains("landing would not be a fast-forward"), "{reason}");
        let failure = application(problem);
        assert_eq!(failure.type_name(), Some(LAND_REFUSED));
        assert!(failure.is_non_retryable(), "the stale outcome is not rescheduled: the workflow loops back");
        assert_eq!(g(&f.main, &["rev-parse", "refs/heads/main"]), first.commit, "nothing moved");

        let synced = rebase::sync(&f.two, "main", &f.two_commit, Some(&f.two_task)).unwrap();
        assert_eq!(synced.outcome, "rebased", "{synced:?}");
        let rebased = synced.new_commit.clone().expect("a rebased commit");
        let rebased_tree = synced.tree.clone().expect("the rebased tree");
        record_rebase_row(&store, &f.two_task, "app", &synced);

        let items = vec!["control-tests".to_owned()];
        record_green_verify(&store, &f.two_task, "control-tests", "app", &rebased_tree, run_id);
        let receipt = json!({"verdict": "green", "ticket": f.two_task, "tree": rebased_tree, "env": {"fingerprint": "fp-runner"}});
        let q = check::LandingQuery { task: &f.two_task, repo: "app", tree: &rebased_tree, run_id, receipt: &receipt, expected_items: &items, reds: &[], earned_on: None };
        match check::precheck(&store, &q, &f.two, "main", &rebased).unwrap() {
            check::LandingDecision::Checked(_) => {}
            other => panic!("the rebased tree has fresh evidence: {other:?}"),
        }
        let landed = unverified::land_checked(&f.two, "main", &rebased, &f.two_task, &summary(), &mut |_| {}).unwrap();
        assert!(!landed.already);
        assert_eq!(g(&f.main, &["rev-parse", "refs/heads/main"]), landed.commit);
        assert!(g(&f.main, &["show", &format!("{}:docs/DIV.md", landed.commit)]).contains("exact quotient"), "the first task's file is on main");
        assert!(g(&f.main, &["show", &format!("{}:mathx.py", landed.commit)]).contains("def mul"), "the second task's file is on main");

        let (row, _) = store.start_land_activity(&f.two_task, Some(1)).unwrap();
        store.finish_land_activity(row, 0.0, "green", None).unwrap();
        store.set_worktree_commit(&f.two_task, "app", &landed.commit).unwrap();
        let run_dir = f.d.join("runs").join(&f.two_task).join("run");
        std::fs::create_dir_all(&run_dir).unwrap();
        let ctx = Ctx { store: store.clone(), events: EventLog::new(), gateway: Gateway::new("http://127.0.0.1:1"), gateway_proxy: String::new(), data_dir: f.d.join("home") };
        let closed = perform_close(&ctx, CloseIn {
            task: f.two_task.clone(), project: "demo".into(), workspace: f.d.to_string_lossy().into_owned(),
            title: "t".into(), desc: "two tasks at one base".into(), spec_files: Vec::new(),
            close_state: "completed".into(), reason: None,
            landed: vec![("app".to_owned(), landed.commit.clone())],
            history: json!({"kind": "local", "dir": f.d.join("history").to_string_lossy(), "run_dir": run_dir.to_string_lossy()}),
            token_ids: Vec::new(), rounds: 1, no_checks: false, actor: None, review_note: None,
        }).await.unwrap();
        assert_eq!(closed.close_state, "completed", "the second task completes: {:?}", closed.reason);
        let history = std::fs::read_to_string(&closed.history_path).unwrap();
        assert!(history.contains("## Rebase"), "the history names the rebase:\n{history}");
        assert!(history.contains(&format!("rebased onto `{}` as `{}`", first.commit, rebased)), "the history names the original and rebased commits:\n{history}");
        assert!(history.contains("| control-tests | green |"), "the re-verification is in the history:\n{history}");
        assert!(history.contains(&landed.commit), "the landed commit is in the history:\n{history}");

        let rows = store.activities_of(&f.two_task).unwrap();
        assert!(rows.iter().any(|r| r.kind == "rebase" && r.status.as_deref() == Some("rebased")), "a rebase row was recorded");
        assert!(rows.iter().any(|r| r.kind == "verify:control-tests" && r.status.as_deref() == Some("green")), "the rebased tree was verified again");
        assert!(!rows.iter().any(|r| r.kind == "approval"), "nobody was asked: {:?}", rows.iter().map(|r| r.kind.clone()).collect::<Vec<_>>());
        let _ = std::fs::remove_dir_all(f.d);
    }

    fn repo_with_ancestors(tag: &str) -> (PathBuf, String, String, String) {
        let d = crate::test_dir(tag);
        std::fs::create_dir_all(&d).unwrap();
        g(&d, &["init", "-q", "-b", "main"]);
        std::fs::write(d.join("f"), "a").unwrap();
        commit(&d, "a");
        let a = g(&d, &["rev-parse", "HEAD"]);
        std::fs::write(d.join("f"), "b").unwrap();
        commit(&d, "b");
        let b = g(&d, &["rev-parse", "HEAD"]);
        g(&d, &["checkout", "-q", "--detach"]);
        std::fs::write(d.join("task.py"), "def mul(a, b):\n    return a * b\n").unwrap();
        commit(&d, "task");
        let c = g(&d, &["rev-parse", "HEAD"]);
        (d, a, b, c)
    }

    #[test]
    fn a_compare_and_swap_failure_is_retried_once_and_the_retry_lands() {
        let (d, a, b, c) = repo_with_ancestors("land-cas-retried");
        let mut before_cas = 0;
        let mut hook = |dir: &Path| {
            before_cas += 1;
            if before_cas == 1 {
                g(dir, &["update-ref", "refs/heads/main", &a]);
            }
        };
        let landed = unverified::land_checked(&d, "main", &c, "t-cas", &summary(), &mut hook).unwrap();
        assert_eq!(before_cas, 2, "the landing check restarted exactly once");
        assert!(!landed.already);
        assert_eq!(landed.previous_tip, a, "the retry read the tip the other writer left");
        assert_eq!(g(&d, &["rev-parse", "refs/heads/main"]), landed.commit);
        assert_eq!(g(&d, &["rev-parse", &format!("{}^", landed.commit)]), b, "the amended commit keeps its parent");
        assert_eq!(g(&d, &["rev-parse", &format!("{}^{{tree}}", landed.commit)]), g(&d, &["rev-parse", &format!("{c}^{{tree}}")]), "the tree is unchanged");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_second_compare_and_swap_failure_waits_for_a_person_with_the_named_reason() {
        let (d, a, b, c) = repo_with_ancestors("land-cas-twice");
        let mut before_cas = 0;
        let mut hook = |dir: &Path| {
            before_cas += 1;
            let to = if before_cas == 1 { a.clone() } else { b.clone() };
            g(dir, &["update-ref", "refs/heads/main", &to]);
        };
        let problem = unverified::land_checked(&d, "main", &c, "t-cas2", &summary(), &mut hook).unwrap_err();
        let reason = problem.reason();
        assert!(matches!(problem, LandProblem::Refused(_)), "the second failure is a refusal that waits, not a stale base: {reason}");
        assert!(reason.contains("cannot move refs/heads/main from"), "{reason}");
        assert!(reason.contains("the branch tip moved again on the retry: waiting for a person"), "{reason}");
        assert_eq!(before_cas, 2, "one retry, not an endless race");
        assert_eq!(g(&d, &["rev-parse", "refs/heads/main"]), b, "the second writer's tip is left alone");
        let failure = application(problem);
        assert_eq!(failure.type_name(), Some(LAND_REFUSED));
        assert!(failure.is_non_retryable(), "the workflow turns this into a wait with the reason");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_rebase_conflict_still_waits_with_the_conflicting_file_named() {
        let d = crate::test_dir("land-c1-conflict");
        let main = d.join("app");
        std::fs::create_dir_all(&main).unwrap();
        g(&main, &["init", "-q", "-b", "main"]);
        std::fs::write(main.join("calc.py"), "def div(a, b):\n    return a / b\n").unwrap();
        commit(&main, "base");
        let base = g(&main, &["rev-parse", "HEAD"]);
        let mut wts = Vec::new();
        for (task, text) in [("261130-one", "    return a // b\n"), ("261130-two", "    return a / b  # task two\n")] {
            let wt = d.join("runs").join(task).join(format!("{task}-app"));
            crate::worktrees::create(&main, &wt, &base).unwrap();
            std::fs::write(wt.join("calc.py"), format!("def div(a, b):\n{text}")).unwrap();
            commit(&wt, task);
            let head = g(&wt, &["rev-parse", "HEAD"]);
            wts.push((wt, head));
        }
        let (one, one_commit) = wts.remove(0);
        let (two, two_commit) = wts.remove(0);
        let first = unverified::land_commit(&one, "main", &one_commit, "261130-one", &summary()).unwrap();
        assert_eq!(g(&main, &["rev-parse", "refs/heads/main"]), first.commit);

        let synced = rebase::sync(&two, "main", &two_commit, Some("261130-two")).unwrap();
        assert_eq!(synced.outcome, "conflict", "{synced:?}");
        assert_eq!(synced.conflicts, vec!["calc.py".to_owned()], "the conflicting file is named");
        let reason = synced.reason.clone().unwrap_or_default();
        assert!(reason.contains("rebase conflict on main") && reason.contains("calc.py"), "{reason}");
        assert_eq!(g(&two, &["rev-parse", "HEAD"]), two_commit, "the approved commit is restored");
        assert!(std::fs::read_to_string(two.join("calc.py")).unwrap().contains("task two"), "the approved tree is restored");
        assert!(crate::project::operation_in_progress(&two).is_none(), "no rebase is left in progress");
        assert_eq!(g(&main, &["rev-parse", "refs/heads/main"]), first.commit, "nothing of the conflicted task landed");
        assert_eq!(stale_base(&two, "main", &two_commit, "261130-two").unwrap().as_deref(), Some(first.commit.as_str()));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_landing_target_is_the_branch_stored_at_creation_whatever_happens_to_the_owner() {
        let d = crate::test_dir("activities-landing-target");
        let store = Store::open(&d).unwrap();
        let task = "261204-hand".to_owned();
        let row = |id: &str, created_by: &str, owner: Option<&str>, branch: &str| crate::store::TaskRow {
            id: id.into(), project: "demo".into(), created_by: created_by.into(), owner: owner.map(str::to_owned), created_at: crate::store::now(),
            tags: json!([]), title: "t".into(), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}),
            workflow: "quickdev".into(), workflow_id: Some("wf".into()),
            worktrees: json!([{"repo": "app", "branch": branch, "base_commit": "b", "commit": null}, {"repo": "lib", "branch": branch, "base_commit": "b", "commit": null}]),
            rounds: 1, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        };
        store.insert_task(&row(&task, "nightwatch", Some("nightwatch"), "bot/nightwatch")).unwrap();
        assert_eq!(landing_target(&store, &task, "app", "main"), "bot/nightwatch", "a bot's task lands on the branch stored when it was created");
        assert_eq!(landing_target(&store, &task, "lib", "main"), "bot/nightwatch", "the same target in every repository");

        let record = json!({"actor": "host", "from": "nightwatch", "to": "watcher", "line": "watcher took this task from nightwatch"});
        store.assign_owner(&task, Some("watcher"), &record).unwrap();
        assert_eq!(landing_target(&store, &task, "app", "main"), "bot/nightwatch", "handed to another bot: who decides moves, where it lands does not");

        let record = json!({"actor": "host", "from": "watcher", "to": null, "line": "you took this back from watcher"});
        store.assign_owner(&task, None, &record).unwrap();
        assert_eq!(landing_target(&store, &task, "app", "main"), "bot/nightwatch", "handed back: still the creating bot's branch");
        let t = store.task(&task).unwrap().unwrap();
        assert_eq!(landing_branches(&t), vec![("app".to_owned(), "bot/nightwatch".to_owned()), ("lib".to_owned(), "bot/nightwatch".to_owned())], "the row task show reads still names the target");
        assert!(lands_on_a_bot_branch(&t));

        store.insert_task(&row("261204-pers", "host", None, "main")).unwrap();
        assert_eq!(landing_target(&store, "261204-pers", "app", "main"), "main", "a person's task keeps the project's branch");
        assert!(!lands_on_a_bot_branch(&store.task("261204-pers").unwrap().unwrap()));

        assert_eq!(landing_target(&store, "261204-gone", "app", "main"), "main", "a task row that cannot be read keeps the branch its input carried");
        assert_eq!(landing_target(&store, &task, "unlisted", "trunk"), "trunk", "a repository the row does not list keeps the branch its input carried");
        let _ = std::fs::remove_dir_all(d);
    }

    fn record_red_verify(store: &Store, task: &str, item: &str, repo: &str, tree: &str, run: &str) {
        let act = store.start_activity(task, &format!("verify:{item}"), Some(1)).unwrap();
        store.finish_activity(act, 0.0, "red", None, None).unwrap();
        store.set_activity_reason(act, Some(&format!("verification {item}: red (test_a, test_b)"))).unwrap();
        store.set_activity_result(act, &json!({
            "verdict": "red", "item": item, "repo": repo, "tree": tree, "fingerprint": "fp-runner", "workflow_id": "wf", "run_id": run,
            "reds": ["test_a", "test_b"], "findings": [], "builtin": false,
        })).unwrap();
    }

    fn land_input(task: &str, wt: &Path, commit: &str, items: &[&str], reds: &[&str], receipt: Value) -> LandIn {
        LandIn {
            task: task.into(),
            repo: RepoTarget { id: "app".into(), branch: "main".into(), mode: "fast-forward".into(), base_commit: "b".into(), worktree: wt.to_string_lossy().into_owned() },
            commit: commit.into(),
            summary: summary(),
            receipt,
            verifications: items.iter().map(|i| i.to_string()).collect(),
            run_dir: String::new(),
            reds: reds.iter().map(|r| r.to_string()).collect(),
            round_commit: None,
            worktree_commit: None,
            earned_on: None,
        }
    }

    #[test]
    fn a_landing_on_a_bot_branch_that_carries_a_red_reverification_lands_with_the_red_on_its_receipt_and_row() {
        let f = same_base("land-bot-red");
        let store = Store::open(&f.d.join("home")).unwrap();
        store
            .insert_task(&TaskRow {
                id: f.two_task.clone(), project: "demo".into(), created_by: "nightwatch".into(), owner: None, created_at: crate::store::now(),
                tags: json!([]), title: "t".into(), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}),
                workflow: "quickdev".into(), workflow_id: Some("wf".into()),
                worktrees: json!([{"repo": "app", "branch": "bot/nightwatch", "base_commit": f.base, "commit": null}]),
                rounds: 0, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
            })
            .unwrap();
        rebase::create_branch(&f.two, "bot/nightwatch", &f.base).unwrap();
        let tree = g(&f.two, &["rev-parse", &format!("{}^{{tree}}", f.two_commit)]);
        let run = "run-bot-red";
        record_green_verify(&store, &f.two_task, "no-comments", "app", &tree, run);
        record_red_verify(&store, &f.two_task, "control-tests", "app", &tree, run);
        let ctx = Ctx { store: store.clone(), events: EventLog::new(), gateway: Gateway::new("http://127.0.0.1:1"), gateway_proxy: String::new(), data_dir: f.d.join("home") };

        let refused = Acts::land_step(&ctx, run, land_input(&f.two_task, &f.two, &f.two_commit, &["no-comments", "control-tests"], &[], Value::Null)).unwrap_err();
        assert!(matches!(refused, LandProblem::Refused(_)) && refused.reason().contains("no green verification row for item \"control-tests\""), "a red that is not carried still refuses the landing: {}", refused.reason());
        assert_eq!(g(&f.two, &["rev-parse", "refs/heads/bot/nightwatch"]), f.base, "nothing moved");

        let out = Acts::land_step(&ctx, run, land_input(&f.two_task, &f.two, &f.two_commit, &["no-comments", "control-tests"], &["control-tests: test_a, test_b"], Value::Null)).unwrap();
        assert_eq!(out.outcome, "red", "the landing happened, and its verdict is red: {out:?}");
        assert_eq!(out.receipt["verdict"], json!("red"));
        assert_eq!(out.receipt["tree"], json!(tree));
        assert_eq!(out.receipt["reds"], json!(["control-tests: test_a, test_b"]), "the red is on the receipt: {}", out.receipt);
        assert_eq!(out.receipt["items"], json!([{"item": "control-tests", "verdict": "red", "reds": ["test_a", "test_b"], "findings": [], "error": null, "reason": "verification control-tests: red (test_a, test_b)"}]), "with what the red row said: {}", out.receipt);
        assert!(out.receipt["detail"].as_str().unwrap().contains("landed on a bot branch with the red re-verification: control-tests: test_a, test_b"), "{}", out.receipt);
        let landed = g(&f.two, &["rev-parse", "refs/heads/bot/nightwatch"]);
        assert_eq!((out.landed["commit"].as_str(), out.landed["branch"].as_str()), (Some(landed.as_str()), Some("bot/nightwatch")));
        assert!(rebase::is_descendant(&f.two, &f.base, &landed).unwrap(), "the branch fast-forwarded");
        assert_eq!(g(&f.two, &["rev-parse", "HEAD"]), landed, "the worktree followed");
        assert!(g(&f.two, &["show", &format!("{landed}:mathx.py")]).contains("def mul"), "the task's work is on the bot's branch");
        assert_eq!(g(&f.main, &["rev-parse", "refs/heads/main"]), f.base, "the project's branch did not move");
        let t = store.task(&f.two_task).unwrap().unwrap();
        assert_eq!((t.worktrees[0]["commit"].as_str(), t.worktrees[0]["branch"].as_str()), (Some(landed.as_str()), Some("bot/nightwatch")), "the row records where it landed");
        let rows = store.activities_of(&f.two_task).unwrap();
        let lands: Vec<_> = rows.iter().filter(|r| r.kind == "land").collect();
        assert_eq!(lands.iter().map(|r| r.status.as_deref()).collect::<Vec<_>>(), vec![Some("error"), Some("red")], "one row per attempt, the landing's own verdict on the last");
        assert_eq!(lands[1].reason.as_deref(), Some("landed with the red re-verification on its receipt: control-tests: test_a, test_b"));
        assert_eq!((lands[1].result.as_ref().unwrap()["reds"].clone(), lands[1].result.as_ref().unwrap()["branch"].as_str()), (json!(["control-tests: test_a, test_b"]), Some("bot/nightwatch")));
        assert!(!rows.iter().any(|r| r.kind == "approval"), "no approval wait was opened for it: {:?}", rows.iter().map(|r| r.kind.clone()).collect::<Vec<_>>());
        let log = format!("{:?}", ctx.events.after(0).iter().map(|e| e.kind.clone()).collect::<Vec<_>>());
        assert!(!log.contains("approved"), "nobody approved: {log}");

        let again = Acts::land_step(&ctx, run, land_input(&f.two_task, &f.two, &f.two_commit, &["no-comments", "control-tests"], &["control-tests: test_a, test_b"], Value::Null)).unwrap();
        assert_eq!(again.outcome, "already-landed", "a retry finds the branch at the task's commit and moves nothing: {again:?}");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[test]
    fn a_person_s_task_that_carries_no_red_lands_green_as_before_and_a_missing_row_still_refuses() {
        let f = same_base("land-person-green");
        let store = Store::open(&f.d.join("home")).unwrap();
        insert_task(&store, &f.two_task, &f.base);
        let tree = g(&f.two, &["rev-parse", &format!("{}^{{tree}}", f.two_commit)]);
        let ctx = Ctx { store: store.clone(), events: EventLog::new(), gateway: Gateway::new("http://127.0.0.1:1"), gateway_proxy: String::new(), data_dir: f.d.join("home") };
        let carried = Acts::land_step(&ctx, "run-1", land_input(&f.two_task, &f.two, &f.two_commit, &["control-tests"], &["lint: no receipt (the worker died)"], Value::Null)).unwrap_err();
        assert!(carried.reason().contains("no green verification row for item \"control-tests\"") && !carried.reason().contains("lint"), "a carried red excuses only the item it names: {}", carried.reason());
        record_green_verify(&store, &f.two_task, "control-tests", "app", &tree, "run-1");
        let green_receipt = json!({"verdict": "green", "ticket": f.two_task, "tree": tree, "env": {"fingerprint": "fp-runner"}});
        let out = Acts::land_step(&ctx, "run-1", land_input(&f.two_task, &f.two, &f.two_commit, &["control-tests"], &[], green_receipt)).unwrap();
        assert_eq!(out.outcome, "green", "a person's task with every item green lands as it always did: {out:?}");
        assert_eq!(out.receipt["verdict"], json!("green"));
        assert!(out.receipt.get("reds").is_none(), "nothing red is invented on a green receipt: {}", out.receipt);
        assert_eq!(g(&f.main, &["rev-parse", "refs/heads/main"]), out.landed["commit"].as_str().unwrap(), "on the project's branch");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[test]
    fn the_tip_a_resolution_round_resolved_against_is_read_from_the_conflict_row_once_a_round_ran_after_it() {
        let d = crate::test_dir("resolution-against");
        let store = Store::open(&d).unwrap();
        let task = "261206-rEsO";
        insert_task(&store, task, "b");
        let row = |kind: &str, round: i64, status: &str, result: Value| {
            let a = store.start_activity(task, kind, Some(round)).unwrap();
            store.finish_activity(a, 0.0, status, None, None).unwrap();
            store.set_activity_result(a, &result).unwrap();
        };
        assert_eq!(resolution_against(&store, task, "app").unwrap(), None, "no conflict yet");
        row("rebase", 1, "conflict", json!({"repo": "app", "outcome": "conflict", "onto": "tip-1"}));
        assert_eq!(resolution_against(&store, task, "app").unwrap(), None, "a conflict nobody has resolved yet is left to the ordinary rebase");
        assert_eq!(resolution_against(&store, task, "lib").unwrap(), None, "another repository's conflict is not this one's");
        row("agent", 2, "done", json!({"kind": "agent"}));
        assert_eq!(resolution_against(&store, task, "app").unwrap(), Some("tip-1".to_owned()), "the round resolved against the tip its rebase aimed at");
        row("rebase", 2, "rebased", json!({"repo": "app", "outcome": "rebased", "onto": "tip-1", "old_commit": "r", "new_commit": "c"}));
        assert_eq!(resolution_against(&store, task, "app").unwrap(), Some("tip-1".to_owned()), "the committed resolution is still the same round's");
        row("rebase", 3, "conflict", json!({"repo": "app", "outcome": "conflict", "onto": "tip-3"}));
        assert_eq!(resolution_against(&store, task, "app").unwrap(), None, "a newer conflict no round has resolved yet is the ordinary rebase's");
        row("agent", 3, "done", json!({"kind": "agent"}));
        assert_eq!(resolution_against(&store, task, "app").unwrap(), Some("tip-3".to_owned()), "the round after it resolved against the newer tip");
        let _ = std::fs::remove_dir_all(d);
    }
