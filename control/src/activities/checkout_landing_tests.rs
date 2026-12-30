    use super::*;
    use crate::store::{Store, TaskRow};

    const TASK: &str = "261210-V1ew";

    struct Fixture {
        d: PathBuf,
        main: PathBuf,
        wt: PathBuf,
        base: String,
        store: Store,
    }

    fn g(dir: &Path, a: &[&str]) -> String {
        crate::project::git(dir, a).unwrap()
    }

    fn commit(dir: &Path, msg: &str) -> String {
        g(dir, &["add", "-A"]);
        g(dir, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", msg]);
        g(dir, &["rev-parse", "HEAD"])
    }

    fn fixture(tag: &str) -> Fixture {
        let d = crate::test_dir(tag);
        let main = d.join("app");
        std::fs::create_dir_all(&main).unwrap();
        g(&main, &["init", "-q", "-b", "main"]);
        std::fs::write(main.join("calc.py"), "def add(a, b):\n    return a + b\n").unwrap();
        let base = commit(&main, "base");
        let wt = crate::types::task_worktree_dir(&d.join("runs").join(TASK), TASK, "app");
        crate::worktrees::create(&main, &wt, &base).unwrap();
        std::fs::write(wt.join("calc.py"), "def add(a, b):\n    return a + b  # this task's work\n").unwrap();
        commit(&wt, &format!("ticket {TASK}: the sum"));
        let store = Store::open(&d.join("home")).unwrap();
        store
            .insert_task(&TaskRow {
                id: TASK.into(), project: "demo".into(), created_by: "host".into(), owner: None, created_at: crate::store::now(),
                tags: json!([]), title: "t".into(), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}),
                workflow: "quickdev".into(), workflow_id: Some("wf".into()),
                worktrees: json!([{"repo": "app", "branch": "main", "base_commit": base, "commit": null}]),
                rounds: 1, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
            })
            .unwrap();
        Fixture { d, main, wt, base, store }
    }

    impl Fixture {
        fn ctx(&self) -> Ctx {
            Ctx { store: self.store.clone(), events: EventLog::new(), gateway: Gateway::new("http://127.0.0.1:1"), gateway_proxy: String::new(), data_dir: self.d.join("home") }
        }

        fn repo(&self) -> RepoTarget {
            RepoTarget { id: "app".into(), branch: "main".into(), mode: "fast-forward".into(), base_commit: self.base.clone(), worktree: self.wt.to_string_lossy().into_owned() }
        }

        fn another_landing(&self, file: &str) {
            let other = self.d.join("other");
            let tip = g(&self.main, &["rev-parse", "refs/heads/main"]);
            g(&self.main, &["worktree", "add", "--detach", "-q", &other.to_string_lossy(), "refs/heads/main"]);
            std::fs::write(other.join(file), format!("pub fn {}() {{}}\n", file.replace('.', "_"))).unwrap();
            let landed = commit(&other, &format!("ticket other: {file}"));
            g(&self.main, &["update-ref", "-m", "sandbar land other", "refs/heads/main", &landed, &tip]);
            g(&self.main, &["worktree", "remove", "--force", &other.to_string_lossy()]);
        }

        fn land(&self, run: &str) -> LandOut {
            let ctx = self.ctx();
            let head = g(&self.wt, &["rev-parse", "HEAD"]);
            let rebased = Acts::rebase_step(&ctx, RebaseIn { task: TASK.into(), repo: self.repo(), commit: head.clone(), base_branch: Some("main".into()), round: 1 }).unwrap();
            let commit = rebased.new_commit.clone().unwrap_or(head);
            let tree = g(&self.wt, &["rev-parse", &format!("{commit}^{{tree}}")]);
            let act = self.store.start_activity(TASK, "verify:control-tests", Some(1)).unwrap();
            self.store.finish_activity(act, 0.0, "green", None, None).unwrap();
            self.store.set_activity_result(act, &json!({
                "verdict": "green", "item": "control-tests", "repo": "app", "tree": tree, "fingerprint": "fp-runner",
                "workflow_id": "wf", "run_id": run, "reds": [], "findings": [], "builtin": false,
            })).unwrap();
            let input = LandIn {
                task: TASK.into(),
                repo: self.repo(),
                commit,
                summary: BTreeMap::new(),
                receipt: json!({"verdict": "green", "ticket": TASK, "tree": tree, "env": {"fingerprint": "fp-runner"}}),
                verifications: vec!["control-tests".to_owned()],
                run_dir: String::new(),
                reds: Vec::new(),
                round_commit: None,
                worktree_commit: None,
                earned_on: None,
            };
            Acts::land_step(&ctx, run, input).unwrap()
        }

        fn last_land(&self) -> Value {
            self.store.activities_of(TASK).unwrap().into_iter().filter(|a| a.kind == "land").last().unwrap().result.unwrap()
        }
    }

    #[test]
    fn a_checkout_behind_two_landings_with_an_untracked_file_is_refreshed_and_the_next_landing_refreshes_it_again() {
        let f = fixture("land-checkout-behind");
        f.another_landing("one.rs");
        f.another_landing("two.rs");
        std::fs::write(f.main.join("notes.txt"), "mine\n").unwrap();
        assert_eq!(g(&f.main, &["status", "--porcelain"]), "D  one.rs\nD  two.rs\n?? notes.txt", "precondition of the bug: the branch's own landed files as staged deletions");

        let first = f.land("run-1");
        assert_eq!(first.outcome, "green", "the checkout never decides whether a landing lands: {first:?}");
        let row = f.last_land();
        let note = row["main_checkout"].as_str().unwrap();
        assert!(note.contains("refreshed to"), "the checkout followed the branch: {row}");
        assert!(row.get("main_checkout_warning").is_none(), "{row}");
        let landed = g(&f.main, &["rev-parse", "refs/heads/main"]);
        assert_eq!(landed, first.landed["commit"].as_str().unwrap());
        assert_eq!(std::fs::read_to_string(f.main.join("calc.py")).unwrap(), "def add(a, b):\n    return a + b  # this task's work\n", "the checkout holds the landed work");
        assert!(f.main.join("one.rs").exists() && f.main.join("two.rs").exists(), "the older landings are there too");
        assert_eq!(g(&f.main, &["status", "--porcelain"]), "?? notes.txt", "nothing staged, nothing modified, and the person's file where it was");
        assert_eq!(std::fs::read_to_string(f.main.join("notes.txt")).unwrap(), "mine\n");

        assert_eq!(g(&f.wt, &["rev-parse", "HEAD"]), landed, "the worktree followed the landing's own commit");
        std::fs::write(f.wt.join("three.rs"), "pub fn three() {}\n").unwrap();
        commit(&f.wt, "ticket 261210-V1ew: one more");
        std::fs::write(f.main.join("notes2.txt"), "mine too\n").unwrap();
        let second = f.land("run-2");
        assert_eq!(second.outcome, "green");
        let row = f.last_land();
        assert!(row["main_checkout"].as_str().unwrap().contains("refreshed to"), "{row}");
        assert_eq!(g(&f.main, &["status", "--porcelain"]), "?? notes.txt\n?? notes2.txt", "both untracked files are untouched; nothing of the branch is staged");
        assert!(f.main.join("three.rs").exists(), "the second landing's file is in the checkout");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[test]
    fn a_checkout_with_a_person_s_own_edit_is_left_alone_and_the_row_says_how_far_behind_it_is() {
        let f = fixture("land-checkout-edit");
        let first = f.land("run-1");
        assert_eq!(first.outcome, "green");
        assert_eq!(g(&f.main, &["status", "--porcelain"]), "", "the checkout was refreshed to the first landing");
        std::fs::write(f.wt.join("four.rs"), "pub fn four() {}\n").unwrap();
        commit(&f.wt, "ticket 261210-V1ew: one more");
        let mine = "def add(a, b):\n    return a + b  # mine\n";
        std::fs::write(f.main.join("calc.py"), mine).unwrap();
        let second = f.land("run-2");
        assert_eq!(second.outcome, "green", "a person's edit in the checkout does not stop the landing: {second:?}");
        let row = f.last_land();
        let note = row["main_checkout"].as_str().unwrap();
        assert!(note.contains("left alone: the checkout has uncommitted work"), "{row}");
        let warning = row["main_checkout_warning"].as_str().unwrap();
        assert!(warning.starts_with("main checkout NOT refreshed") && warning.contains("reset --hard main"), "{warning}");
        assert!(warning.contains("the checkout is 1 landing(s) behind"), "the row says how far behind the index is: {warning}");
        assert_eq!(std::fs::read_to_string(f.main.join("calc.py")).unwrap(), mine, "the person's edit is untouched");
        assert!(!f.main.join("four.rs").exists(), "and nothing of the landing was written over it");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[test]
    fn a_checkout_with_the_person_s_own_staged_work_is_left_alone_and_the_row_says_how_far_behind_it_is() {
        let f = fixture("land-checkout-staged");
        let first = f.land("run-1");
        assert_eq!(first.outcome, "green");
        assert_eq!(g(&f.main, &["status", "--porcelain"]), "", "the checkout was refreshed to the first landing");
        std::fs::write(f.wt.join("four.rs"), "pub fn four() {}\n").unwrap();
        commit(&f.wt, "ticket 261210-V1ew: one more");
        std::fs::write(f.main.join("mine.rs"), "pub fn mine() {}\n").unwrap();
        g(&f.main, &["add", "mine.rs"]);
        let second = f.land("run-2");
        assert_eq!(second.outcome, "green", "a person's staged work in the checkout does not stop the landing: {second:?}");
        let row = f.last_land();
        let warning = row["main_checkout_warning"].as_str().unwrap();
        assert!(warning.contains("the checkout has uncommitted work (staged changes)") && warning.contains("the checkout is 1 landing(s) behind"), "{warning}");
        let status = g(&f.main, &["status", "--porcelain"]);
        assert!(status.contains("D  four.rs") && status.contains("A  mine.rs"), "the landing's own file as a staged deletion and the person's own file: {status:?}");
        assert!(!f.main.join("four.rs").exists(), "nothing of the landing was written over the checkout");
        let _ = std::fs::remove_dir_all(f.d);
    }
