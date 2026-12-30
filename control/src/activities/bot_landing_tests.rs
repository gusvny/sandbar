    use super::*;
    use crate::store::{Store, TaskRow};

    struct Landing {
        d: PathBuf,
        main: PathBuf,
        wt: PathBuf,
        base: String,
        round_commit: String,
        store: Store,
        task: String,
    }

    fn g(dir: &Path, a: &[&str]) -> String {
        crate::project::git(dir, a).unwrap()
    }

    fn commit(dir: &Path, msg: &str) -> String {
        g(dir, &["add", "-A"]);
        g(dir, &["-c", "user.name=Orca", "-c", "user.email=orca@bots.invalid", "commit", "-qm", msg]);
        g(dir, &["rev-parse", "HEAD"])
    }

    fn landing(tag: &str, bot: Option<&str>) -> Landing {
        let d = crate::test_dir(tag);
        let main = d.join("app");
        std::fs::create_dir_all(&main).unwrap();
        g(&main, &["init", "-q", "-b", "main"]);
        std::fs::write(main.join("doctor.rs"), "fn tool_script() {}\n").unwrap();
        commit(&main, "base");
        let base = g(&main, &["rev-parse", "HEAD"]);
        let task = "261205-NblY".to_owned();
        let wt = crate::types::task_worktree_dir(&d.join("runs").join(&task), &task, "app");
        crate::worktrees::create(&main, &wt, &base).unwrap();
        std::fs::write(wt.join("doctor.rs"), "fn tool_script() { run_before_the_write_lands() }\n").unwrap();
        let round_commit = commit(&wt, "ticket 261205-NblY: the round's work");
        let store = Store::open(&d.join("home")).unwrap();
        store
            .insert_task(&TaskRow {
                id: task.clone(), project: "demo".into(), created_by: bot.unwrap_or("host").into(), owner: bot.map(str::to_owned), created_at: crate::store::now(),
                tags: json!([]), title: "t".into(), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}),
                workflow: "quickdev".into(), workflow_id: Some("wf".into()),
                worktrees: json!([{"repo": "app", "branch": bot.map(crate::types::bot_branch).unwrap_or_else(|| "main".into()), "base_commit": base, "commit": null}]),
                rounds: 1, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
            })
            .unwrap();
        Landing { d, main, wt, base, round_commit, store, task }
    }

    impl Landing {
        fn ctx(&self) -> Ctx {
            Ctx { store: self.store.clone(), events: EventLog::new(), gateway: Gateway::new("http://127.0.0.1:1"), gateway_proxy: String::new(), data_dir: self.d.join("home") }
        }

        fn repo(&self) -> RepoTarget {
            RepoTarget { id: "app".into(), branch: "main".into(), mode: "fast-forward".into(), base_commit: self.base.clone(), worktree: self.wt.to_string_lossy().into_owned() }
        }

        fn rebase_in(&self, commit: &str) -> RebaseIn {
            RebaseIn { task: self.task.clone(), repo: self.repo(), commit: commit.to_owned(), base_branch: Some("main".to_owned()), round: 1 }
        }

        fn land_in(&self, commit: &str, round_commit: Option<&str>, worktree_commit: Option<&str>) -> LandIn {
            self.landing(commit, round_commit, worktree_commit, None)
        }

        fn landing(&self, commit: &str, round_commit: Option<&str>, worktree_commit: Option<&str>, earned_on: Option<&str>) -> LandIn {
            let measured = earned_on.unwrap_or(commit);
            let tree = g(&self.wt, &["rev-parse", &format!("{measured}^{{tree}}")]);
            LandIn {
                task: self.task.clone(),
                repo: self.repo(),
                commit: commit.to_owned(),
                summary: BTreeMap::from([
                    ("What".to_owned(), "The doctor test".to_owned()),
                    ("Why".to_owned(), "It failed at the landing".to_owned()),
                    ("Evidence".to_owned(), "control-tests green".to_owned()),
                    ("Rulings".to_owned(), "none".to_owned()),
                    ("Leftovers".to_owned(), "none".to_owned()),
                ]),
                receipt: json!({"verdict": "green", "ticket": self.task, "tree": tree, "env": {"fingerprint": "fp-runner"}}),
                verifications: vec!["control-tests".to_owned()],
                run_dir: String::new(),
                reds: Vec::new(),
                round_commit: round_commit.map(str::to_owned),
                worktree_commit: worktree_commit.map(str::to_owned),
                earned_on: earned_on.map(str::to_owned),
            }
        }

        fn green_on(&self, commit: &str, run: &str) {
            let tree = g(&self.wt, &["rev-parse", &format!("{commit}^{{tree}}")]);
            let act = self.store.start_activity(&self.task, "verify:control-tests", Some(1)).unwrap();
            self.store.finish_activity(act, 0.0, "green", None, None).unwrap();
            self.store.set_activity_result(act, &json!({
                "verdict": "green", "item": "control-tests", "repo": "app", "tree": tree,
                "fingerprint": "fp-runner", "workflow_id": "wf", "run_id": run,
                "reds": [], "findings": [], "builtin": false,
            })).unwrap();
        }

        fn row_of(&self, kind: &str) -> crate::store::ActivityRow {
            self.store.activities_of(&self.task).unwrap().into_iter().filter(|a| a.kind == kind).last().unwrap()
        }
    }

    const FIXED: &str = "fn tool_script() { let script = write_it_first(); run(script); }\n";

    #[test]
    fn a_bot_s_commit_outside_a_round_is_what_lands_and_the_land_row_names_the_round_s_commit_and_the_worktree_s() {
        let f = landing("land-bot-commit", Some("nightwatch"));
        std::fs::write(f.wt.join("doctor.rs"), FIXED).unwrap();
        let fix = commit(&f.wt, "the doctor test waits for its write");

        let out = Acts::rebase_step(&f.ctx(), f.rebase_in(&f.round_commit)).unwrap();
        assert_eq!(out.outcome, "rebased", "the landing branch did not exist and is created from main: {out:?}");
        assert_eq!((out.old_commit.as_str(), out.new_commit.as_deref()), (f.round_commit.as_str(), Some(fix.as_str())), "from the round's commit to the worktree's");
        assert_eq!((out.round_commit.as_deref(), out.worktree_commit.as_deref()), (Some(f.round_commit.as_str()), Some(fix.as_str())));
        let reason = out.reason.clone().unwrap();
        assert!(reason.contains(&format!("the landing takes the worktree's HEAD {fix} (the round recorded {})", f.round_commit)), "{reason}");
        assert!(reason.contains("every verification will run again"), "{reason}");
        assert!(!out.checks_stand, "the commit that lands is the bot's own outside the round, which no check has seen: {out:?}");
        assert_eq!(g(&f.wt, &["rev-parse", "refs/heads/bot/nightwatch"]), f.base, "created from main's tip");
        assert_eq!(g(&f.wt, &["rev-parse", "HEAD"]), fix, "the worktree is not touched");
        assert_eq!(g(&f.wt, &["status", "--porcelain", "--untracked-files=all"]), "");
        let result = f.row_of("rebase").result.clone().unwrap();
        assert_eq!((result["round_commit"].clone(), result["worktree_commit"].clone(), result["committed"].clone()), (json!(f.round_commit), json!(fix), Value::Null), "the rebase row names both and committed nothing: {result}");
        assert_eq!(g(&f.main, &["rev-parse", "refs/heads/main"]), f.base, "main did not move");

        f.green_on(&fix, "run-1");
        let landed = Acts::land_step(&f.ctx(), "run-1", f.land_in(&fix, Some(&f.round_commit), Some(&fix))).unwrap();
        assert_eq!(landed.outcome, "green");
        let sha = landed.landed["commit"].as_str().unwrap().to_owned();
        assert_eq!(g(&f.main, &["rev-parse", "refs/heads/bot/nightwatch"]), sha, "landed on the bot's branch");
        assert_eq!(g(&f.main, &["rev-parse", "refs/heads/main"]), f.base, "and only there");
        assert!(rebase::is_descendant(&f.wt, &f.base, &sha).unwrap(), "the branch fast-forwarded");
        assert!(g(&f.wt, &["show", &format!("{sha}:doctor.rs")]).contains("write_it_first"), "the fix rides along");
        assert_eq!(g(&f.wt, &["log", "-1", "--format=%an%n%s", &sha]), "Orca\nthe doctor test waits for its write", "the bot's commit keeps its author and subject");
        let land = f.row_of("land");
        let row = land.result.clone().unwrap();
        assert_eq!((row["commit"].clone(), row["round_commit"].clone(), row["worktree_commit"].clone()), (json!(sha), json!(f.round_commit), json!(fix)), "the land row names the round's commit and the worktree's: {row}");
        let detail = landed.receipt["detail"].as_str().unwrap();
        assert!(detail.contains(&format!("the worktree's commit {fix} was taken for this bot's task (the round recorded {})", f.round_commit)), "{detail}");
        assert_eq!(land.status.as_deref(), Some("green"));
        let t = f.store.task(&f.task).unwrap().unwrap();
        assert_eq!((t.worktrees[0]["commit"].as_str(), t.worktrees[0]["branch"].as_str()), (Some(sha.as_str()), Some("bot/nightwatch")));
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[test]
    fn a_bot_branch_landing_says_nothing_about_a_main_checkout_it_did_not_move() {
        let f = landing("land-bot-checkout", Some("nightwatch"));
        std::fs::write(f.wt.join("doctor.rs"), FIXED).unwrap();
        let fix = commit(&f.wt, "the doctor test waits for its write");
        let out = Acts::rebase_step(&f.ctx(), f.rebase_in(&f.round_commit)).unwrap();
        assert_eq!(out.outcome, "rebased", "{out:?}");

        f.green_on(&fix, "run-1");
        let landed = Acts::land_step(&f.ctx(), "run-1", f.land_in(&fix, Some(&f.round_commit), Some(&fix))).unwrap();
        assert_eq!(landed.outcome, "green");
        let row = f.row_of("land").result.clone().unwrap();
        assert!(row.get("main_checkout_warning").is_none(), "the main checkout holds main, not the bot branch this landing moved: {row}");
        assert_eq!(row["main_checkout_not_on_branch"], json!(true), "{row}");
        let note = row["main_checkout"].as_str().unwrap();
        assert!(note.contains("not on branch bot/nightwatch") && note.contains("on branch main"), "{note}");
        assert_eq!(g(&f.main, &["rev-parse", "HEAD"]), f.base, "the main checkout is where it was");
        assert_eq!(g(&f.main, &["status", "--porcelain"]), "", "and holds what it held");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[test]
    fn a_dirty_worktree_at_the_landing_of_a_bot_task_is_committed_by_the_control_plane_as_its_own_commit_and_lands_with_it() {
        let f = landing("land-bot-dirty", Some("nightwatch"));
        std::fs::write(f.wt.join("doctor.rs"), FIXED).unwrap();
        std::fs::write(f.wt.join("notes.txt"), "untracked too\n").unwrap();

        let out = Acts::rebase_step(&f.ctx(), f.rebase_in(&f.round_commit)).unwrap();
        let committed = out.worktree_commit.clone().expect("the worktree's commit after the control plane committed");
        assert_ne!(committed, f.round_commit, "a commit of its own");
        assert_eq!(g(&f.wt, &["rev-parse", &format!("{committed}^")]), f.round_commit, "on top of the round's commit");
        assert_eq!(g(&f.wt, &["rev-parse", "HEAD"]), committed);
        assert_eq!(g(&f.wt, &["status", "--porcelain", "--untracked-files=all"]), "", "clean, so the verification can run");
        assert_eq!(
            g(&f.wt, &["log", "-1", "--format=%an <%ae>%n%cn <%ce>%n%s", &committed]),
            "sandbar-control <control@sandbar.invalid>\nsandbar-control <control@sandbar.invalid>\nworktree changes by nightwatch at the landing",
            "committed by the control plane, and the message says whose change it is"
        );
        let body = g(&f.wt, &["log", "-1", "--format=%B", &committed]);
        assert!(body.contains(&format!("ticket {}: the control plane committed what this bot's task held uncommitted in the worktree at the landing", f.task)), "{body}");
        assert!(body.trim_end().ends_with("(2 file(s))"), "{body}");
        assert_eq!(out.round_commit.as_deref(), Some(f.round_commit.as_str()));
        assert_eq!(out.new_commit.as_deref(), Some(committed.as_str()), "the workflow verifies and lands the commit the landing made");
        let result = f.row_of("rebase").result.clone().unwrap();
        assert_eq!(result["committed"]["before"], json!(f.round_commit));
        assert_eq!(result["committed"]["commit"], json!(committed));
        assert_eq!(result["committed"]["message"], json!("worktree changes by nightwatch at the landing"));
        assert_eq!(result["committed"]["files"], json!(["doctor.rs", "notes.txt"]), "{}", result);
        assert_eq!((result["round_commit"].clone(), result["worktree_commit"].clone()), (json!(f.round_commit), json!(committed)));
        let reason = result["reason"].as_str().unwrap();
        assert!(reason.starts_with(&format!("the worktree held uncommitted changes at the landing: the control plane committed them as {committed} on top of {} (worktree changes by nightwatch at the landing)", f.round_commit)), "{reason}");

        f.green_on(&committed, "run-1");
        let landed = Acts::land_step(&f.ctx(), "run-1", f.land_in(&committed, Some(&f.round_commit), Some(&committed))).unwrap();
        assert_eq!(landed.outcome, "green");
        let sha = landed.landed["commit"].as_str().unwrap().to_owned();
        assert_eq!(g(&f.main, &["rev-parse", "refs/heads/bot/nightwatch"]), sha);
        assert!(g(&f.wt, &["show", &format!("{sha}:doctor.rs")]).contains("write_it_first"), "the fix rides along");
        assert_eq!(g(&f.wt, &["log", "-1", "--format=%s", &sha]), "worktree changes by nightwatch at the landing");
        let row = f.row_of("land").result.clone().unwrap();
        assert_eq!((row["round_commit"].clone(), row["worktree_commit"].clone()), (json!(f.round_commit), json!(committed)));
        assert_eq!(g(&f.main, &["rev-parse", "refs/heads/main"]), f.base, "main did not move");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[test]
    fn a_ticket_rebased_onto_ten_foreign_commits_records_that_tip_and_shows_only_its_own_files() {
        let f = landing("land-ten-foreign", None);
        std::fs::write(f.wt.join("own.rs"), "pub fn own() {}\n").unwrap();
        let own = commit(&f.wt, "ticket 261205-NblY: my own file");
        let old_base = f.base.clone();
        let mut tip = f.base.clone();
        for i in 0..10 {
            std::fs::write(f.main.join(format!("foreign-{i}.rs")), format!("pub fn foreign_{i}() {{}}\n")).unwrap();
            tip = commit(&f.main, &format!("ticket other {i}: a foreign commit"));
        }
        let out = Acts::rebase_step(&f.ctx(), f.rebase_in(&own)).unwrap();
        assert_eq!(out.outcome, "rebased", "{out:?}");
        assert_eq!(out.onto, tip, "the rebase landed on the tip main had reached");
        let task = f.store.task(&f.task).unwrap().unwrap();
        assert_eq!(task.worktrees[0]["base_commit"], tip.as_str(), "the worktree's base follows the branch onto the tip it was rebased onto");
        let rebased = out.new_commit.clone().unwrap();
        assert_eq!(g(&f.wt, &["rev-parse", "HEAD"]), rebased);
        let (files, additions, deletions) = numstat(&f.wt, &tip, &rebased, None).unwrap();
        let rows: Vec<(&str, u64, u64)> = files.iter().map(|x| (x.path.as_str(), x.additions, x.deletions)).collect();
        assert_eq!(rows, vec![("doctor.rs", 1, 1), ("own.rs", 1, 0)], "the task's own files, not the ten foreign commits");
        assert_eq!((additions, deletions), (2, 1));
        let diff = crate::live::standing_diff(&f.wt, &tip, None, true).unwrap();
        assert!(diff.contains("doctor.rs") && diff.contains("own.rs") && !diff.contains("foreign-"), "the diff a person reads names only the task's files: {diff}");
        let (old_files, _, _) = numstat(&f.wt, &old_base, &rebased, None).unwrap();
        assert_eq!(old_files.len(), 12, "the old base would have counted the ten foreign commits too: {old_files:?}");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[test]
    fn a_landing_on_the_base_it_was_created_from_leaves_the_recorded_base_as_it_was() {
        let f = landing("land-rebase-free", None);
        let out = Acts::rebase_step(&f.ctx(), f.rebase_in(&f.round_commit)).unwrap();
        assert_eq!(out.outcome, "up-to-date", "{out:?}");
        let task = f.store.task(&f.task).unwrap().unwrap();
        assert_eq!(task.worktrees[0]["base_commit"], f.base.as_str(), "nothing moved, so the base is exactly what it was");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[test]
    fn an_already_landed_rebase_leaves_the_recorded_base_where_it_is() {
        let f = landing("land-already", None);
        g(&f.main, &["update-ref", "refs/heads/main", &f.round_commit]);
        let sentinel = "1111111111111111111111111111111111111111";
        f.store.set_worktree_base(&f.task, "app", sentinel).unwrap();
        let out = Acts::rebase_step(&f.ctx(), f.rebase_in(&f.round_commit)).unwrap();
        assert_eq!(out.outcome, "up-to-date", "{out:?}");
        assert!(out.reason.as_deref().is_some_and(|r| r.starts_with("already landed:")), "{out:?}");
        let task = f.store.task(&f.task).unwrap().unwrap();
        assert_eq!(task.worktrees[0]["base_commit"], sentinel, "a rebase that lands nothing leaves the base where it is");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[test]
    fn a_no_comments_run_names_the_range_it_measured_and_judges_only_the_ticket_s_own_lines() {
        let f = landing("land-no-comments", None);
        std::fs::write(f.main.join("foreign.rs"), "// a comment another ticket landed\npub fn other() {}\n").unwrap();
        let tip = commit(&f.main, "ticket other: a comment on main");
        let out = Acts::rebase_step(&f.ctx(), f.rebase_in(&f.round_commit)).unwrap();
        assert_eq!(out.outcome, "rebased", "{out:?}");
        let rebased = out.new_commit.clone().unwrap();
        let task = f.store.task(&f.task).unwrap().unwrap();
        assert_eq!(task.worktrees[0]["base_commit"], tip.as_str(), "the record followed the branch onto main's tip");
        let stale = f.repo();
        assert_eq!(stale.base_commit, f.base, "the target the workflow holds still names the base the task was created from");
        let measured = Acts::repo_diff_for_task(&f.store, &f.task, &stale, &rebased).unwrap();
        assert_eq!(measured.measured_range(), format!("{tip}..{rebased}"), "the range the receipt names is the task's own span");
        let green = crate::builtin::no_comments(&[measured], std::time::Duration::from_secs(60)).unwrap();
        assert!(green.is_empty(), "the comment main added is not this ticket's: {green:?}");
        let old = crate::builtin::RepoDiff::new("app", f.wt.clone(), f.base.clone(), rebased.clone());
        let blamed = crate::builtin::no_comments(&[old], std::time::Duration::from_secs(60)).unwrap();
        assert_eq!(blamed.iter().map(|x| (x.file.as_str(), x.line)).collect::<Vec<_>>(), vec![("foreign.rs", 1)], "from the old base main's comment is read as the ticket's: {blamed:?}");
        std::fs::write(f.wt.join("own.rs"), "// mine\npub fn own() {}\n").unwrap();
        let mine = commit(&f.wt, "ticket 261205-NblY: my own file");
        let measured = Acts::repo_diff_for_task(&f.store, &f.task, &stale, &mine).unwrap();
        let red = crate::builtin::no_comments(&[measured], std::time::Duration::from_secs(60)).unwrap();
        assert_eq!(red.iter().map(|x| (x.file.as_str(), x.line)).collect::<Vec<_>>(), vec![("own.rs", 1)], "the comment the ticket added is a finding: {red:?}");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[test]
    fn a_person_s_task_is_refused_as_before_for_a_dirty_worktree_and_for_a_commit_by_hand() {
        let f = landing("land-person-dirty", None);
        std::fs::write(f.wt.join("doctor.rs"), FIXED).unwrap();
        f.green_on(&f.round_commit, "run-1");
        let out = Acts::rebase_step(&f.ctx(), f.rebase_in(&f.round_commit)).unwrap();
        assert_eq!(out.outcome, "up-to-date");
        assert_eq!((out.round_commit, out.worktree_commit, out.new_commit), (None, None, None), "nothing of a bot's landing is recorded for a person's task");
        assert_eq!(g(&f.wt, &["rev-parse", "HEAD"]), f.round_commit, "the control plane commits nothing for a person");
        assert!(g(&f.wt, &["status", "--porcelain"]).starts_with("M doctor.rs"), "the edit is still uncommitted: {:?}", g(&f.wt, &["status", "--porcelain", "--untracked-files=all"]));
        assert!(f.row_of("rebase").result.as_ref().unwrap()["round_commit"].is_null());
        let refused = Acts::land_step(&f.ctx(), "run-1", f.land_in(&f.round_commit, None, None)).unwrap_err();
        assert!(matches!(refused, LandProblem::Refused(_)));
        assert!(refused.reason().starts_with("workspace is not clean:\nM doctor.rs"), "{}", refused.reason());
        assert_eq!(g(&f.main, &["rev-parse", "refs/heads/main"]), f.base, "nothing landed");
        let land = f.row_of("land");
        assert_eq!(land.status.as_deref(), Some("error"));
        assert!(land.result.as_ref().unwrap()["round_commit"].is_null(), "a person's land row names no bot's commits");

        let hand = commit(&f.wt, "a commit by hand");
        let refused = Acts::rebase_step(&f.ctx(), f.rebase_in(&f.round_commit)).unwrap_err();
        assert!(refused.to_string().contains(&format!("worktree {} is at {hand}, not the approved commit {}; not rebasing", f.wt.display(), f.round_commit)), "{refused}");
        assert_eq!(g(&f.wt, &["rev-parse", "HEAD"]), hand, "the hand-made commit is left where it is");
        let last = f.store.activities_of(&f.task).unwrap().pop().unwrap();
        assert_eq!((last.kind.as_str(), last.status.as_deref()), ("rebase", Some("error")));
        assert!(last.result.as_ref().unwrap()["round_commit"].is_null());
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[test]
    fn a_key_like_string_in_the_uncommitted_changes_is_never_committed() {
        let f = landing("land-bot-secret", Some("nightwatch"));
        let key = format!("token = sk-{}\n", "a1b2c3d4e5f6g7h8i9j0");
        std::fs::write(f.wt.join("notes.txt"), &key).unwrap();
        let refused = Acts::rebase_step(&f.ctx(), f.rebase_in(&f.round_commit)).unwrap_err();
        assert!(refused.to_string().starts_with("the worktree of this bot's task holds uncommitted changes the control plane does not commit: key-like string in file(s) that would be committed: notes.txt (openai-like key); nothing was staged"), "{refused}");
        assert_eq!(g(&f.wt, &["rev-parse", "HEAD"]), f.round_commit, "no commit was made");
        assert_eq!(std::fs::read_to_string(f.wt.join("notes.txt")).unwrap(), key, "the file is left as it was");
        assert!(g(&f.wt, &["status", "--porcelain"]).starts_with("?? notes.txt"), "and nothing was staged");
        let last = f.store.activities_of(&f.task).unwrap().pop().unwrap();
        assert_eq!((last.kind.as_str(), last.status.as_deref()), ("rebase", Some("error")));
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[test]
    fn the_taken_worktree_commit_is_rebased_onto_a_bot_branch_that_moved() {
        let f = landing("land-bot-moved", Some("nightwatch"));
        std::fs::write(f.wt.join("doctor.rs"), FIXED).unwrap();
        let fix = commit(&f.wt, "the doctor test waits for its write");
        std::fs::write(f.main.join("other.rs"), "pub fn other() {}\n").unwrap();
        let tip = commit(&f.main, "another task of the same bot landed");
        rebase::create_branch(&f.wt, "bot/nightwatch", &tip).unwrap();
        let out = Acts::rebase_step(&f.ctx(), f.rebase_in(&f.round_commit)).unwrap();
        assert_eq!(out.outcome, "rebased", "{out:?}");
        let rebased = out.new_commit.clone().unwrap();
        assert_eq!(g(&f.wt, &["rev-parse", &format!("{rebased}~2")]), tip, "the round's work and the bot's commit, on top of the branch tip");
        assert_eq!(out.old_commit, f.round_commit, "the row still reads from the round's commit");
        assert_eq!(out.onto, tip);
        let reason = out.reason.clone().unwrap();
        assert!(reason.contains(&format!("the landing takes the worktree's HEAD {fix} (the round recorded {})", f.round_commit)) && reason.contains(&format!("bot/nightwatch had moved to {tip}: rebased {fix} onto it as {rebased}")), "{reason}");
        assert!(!out.checks_stand, "the landing takes the bot's own commit with the approved work: the gate runs on it, as before: {out:?}");
        assert_eq!(g(&f.wt, &["rev-parse", "HEAD"]), rebased);
        assert_eq!(g(&f.main, &["rev-parse", "refs/heads/bot/nightwatch"]), tip, "the branch itself waits for the landing");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[test]
    fn a_conflict_on_the_taken_worktree_commit_restores_it_and_goes_to_a_resolution_round_as_before() {
        let f = landing("land-bot-conflict", Some("nightwatch"));
        std::fs::write(f.wt.join("doctor.rs"), FIXED).unwrap();
        let fix = commit(&f.wt, "the doctor test waits for its write");
        std::fs::write(f.main.join("doctor.rs"), "fn tool_script() { main_changed_this() }\n").unwrap();
        let tip = commit(&f.main, "main moved on the same file");
        rebase::create_branch(&f.wt, "bot/nightwatch", &tip).unwrap();
        let out = Acts::rebase_step(&f.ctx(), f.rebase_in(&f.round_commit)).unwrap();
        assert_eq!(out.outcome, "conflict", "{out:?}");
        assert_eq!(out.conflicts, vec!["doctor.rs".to_owned()]);
        assert_eq!(g(&f.wt, &["rev-parse", "HEAD"]), fix, "restored to the worktree's HEAD, not the round's commit");
        assert!(g(&f.wt, &["show", "HEAD:doctor.rs"]).contains("write_it_first"), "the bot's fix is kept");
        assert!(rebase::in_progress(&f.wt).unwrap() == false, "no rebase is left under way");
        assert_eq!(out.new_commit, None, "nothing is handed to the verification: the workflow starts a resolution round");
        assert_eq!((out.old_commit.as_str(), out.round_commit.as_deref(), out.worktree_commit.as_deref()), (fix.as_str(), Some(f.round_commit.as_str()), Some(fix.as_str())));
        let reason = out.reason.clone().unwrap();
        assert!(reason.contains(&format!("rebase conflict on bot/nightwatch (onto {tip}): doctor.rs; the worktree was restored to the approved commit {fix}")), "the conflict names the branch that moved, not main: {reason}");
        assert!(!reason.contains("on main"), "{reason}");
        assert_eq!(g(&f.main, &["rev-parse", "refs/heads/bot/nightwatch"]), tip, "nothing moved");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[test]
    fn the_resolution_round_after_a_conflict_on_the_taken_commit_starts_at_that_commit_and_its_tree_lands_with_the_fix() {
        let f = landing("land-bot-conflict-round", Some("nightwatch"));
        std::fs::write(f.wt.join("doctor.rs"), FIXED).unwrap();
        let fix = commit(&f.wt, "the doctor test waits for its write");
        std::fs::write(f.main.join("doctor.rs"), "fn tool_script() { main_changed_this() }\n").unwrap();
        let tip = commit(&f.main, "main moved on the same file");
        rebase::create_branch(&f.wt, "bot/nightwatch", &tip).unwrap();
        let out = Acts::rebase_step(&f.ctx(), f.rebase_in(&f.round_commit)).unwrap();
        assert_eq!(out.outcome, "conflict", "{out:?}");

        let mut changed = BTreeMap::from([("app".to_owned(), f.round_commit.clone())]);
        let mut trees = BTreeMap::new();
        crate::workflow::note_rebase("app", out, &mut changed, &mut trees);
        assert_eq!(changed["app"], g(&f.wt, &["rev-parse", "HEAD"]), "what the workflow holds for the repository is the commit the worktree is at");
        assert_eq!(changed["app"], fix, "the bot's commit, not the round's");
        let round = crate::workflow::round_repo(&f.repo(), &changed);
        assert_eq!(round.base_commit, fix, "the resolution round is told to start where the rebase left the worktree: the runtime finds HEAD there and moves nothing");

        std::fs::write(f.wt.join("doctor.rs"), "fn tool_script() { let script = write_it_first(); main_changed_this(); run(script); }\n").unwrap();
        let resolved = commit(&f.wt, "ticket 261205-NblY: resolved the landing conflict");
        assert_eq!(g(&f.wt, &["rev-parse", &format!("{resolved}^")]), fix, "the round's commit sits on the bot's fix, which the round was started at");
        let agent = f.store.start_activity(&f.task, "agent", Some(2)).unwrap();
        f.store.finish_activity(agent, 0.0, "done", None, None).unwrap();

        let out = Acts::rebase_step(&f.ctx(), f.rebase_in(&resolved)).unwrap();
        assert_eq!(out.outcome, "rebased", "{out:?}");
        let landed_commit = out.new_commit.clone().expect("the round's tree, committed on the tip");
        assert_eq!((out.old_commit.as_str(), out.onto.as_str()), (resolved.as_str(), tip.as_str()), "{out:?}");
        assert_eq!(g(&f.wt, &["rev-parse", "HEAD"]), landed_commit, "the worktree follows");
        assert!(rebase::is_descendant(&f.wt, &tip, &landed_commit).unwrap(), "on top of the branch tip");
        let landed_file = g(&f.wt, &["show", &format!("{landed_commit}:doctor.rs")]);
        assert!(landed_file.contains("write_it_first") && landed_file.contains("main_changed_this"), "both sides' intent: {landed_file}");

        f.green_on(&landed_commit, "run-2");
        let landed = Acts::land_step(&f.ctx(), "run-2", f.land_in(&landed_commit, Some(&resolved), Some(&resolved))).unwrap();
        assert_eq!(landed.outcome, "green");
        let sha = landed.landed["commit"].as_str().unwrap().to_owned();
        assert_eq!(g(&f.main, &["rev-parse", &format!("{sha}^{{tree}}")]), g(&f.wt, &["rev-parse", &format!("{landed_commit}^{{tree}}")]), "what lands is the resolved tree, as the landing's own commit");
        assert_eq!(g(&f.main, &["rev-parse", &format!("{sha}^")]), tip, "on top of the branch tip");
        assert_eq!(g(&f.main, &["rev-parse", "refs/heads/bot/nightwatch"]), sha, "landed on the bot's branch");
        assert!(g(&f.main, &["show", &format!("{sha}:doctor.rs")]).contains("write_it_first"), "the bot's fix rides along");
        assert_eq!(g(&f.main, &["rev-parse", "refs/heads/main"]), tip, "main did not move");
        let _ = std::fs::remove_dir_all(f.d);
    }

    fn moved_branch(f: &Landing) -> String {
        std::fs::write(f.main.join("other.rs"), "pub fn other() {}\n").unwrap();
        let tip = commit(&f.main, "another task of the same bot landed");
        rebase::create_branch(&f.wt, "bot/nightwatch", &tip).unwrap();
        tip
    }

    async fn close_with_history(f: &Landing, sha: &str) -> String {
        let run_dir = f.d.join("runs").join(&f.task).join("run");
        std::fs::create_dir_all(&run_dir).unwrap();
        let closed = perform_close(&f.ctx(), CloseIn {
            task: f.task.clone(), project: "demo".into(), workspace: f.d.to_string_lossy().into_owned(),
            title: "t".into(), desc: "d".into(), spec_files: Vec::new(),
            close_state: "completed".into(), reason: None,
            landed: vec![("app".to_owned(), sha.to_owned())],
            history: json!({"kind": "local", "dir": f.d.join("history").to_string_lossy(), "run_dir": run_dir.to_string_lossy()}),
            token_ids: Vec::new(), rounds: 1, no_checks: false, actor: None, review_note: None,
        }).await.unwrap();
        assert_eq!(closed.close_state, "completed", "the task completes: {:?}", closed.reason);
        std::fs::read_to_string(&closed.history_path).unwrap()
    }

    #[tokio::test]
    async fn on_a_bot_s_own_branch_a_rebase_that_moves_the_tree_reruns_the_checks_on_the_tree_that_lands() {
        let f = landing("land-bot-earned", Some("nightwatch"));
        let tip = moved_branch(&f);

        let out = Acts::rebase_step(&f.ctx(), f.rebase_in(&f.round_commit)).unwrap();
        assert_eq!(out.outcome, "rebased", "{out:?}");
        let rebased = out.new_commit.clone().unwrap();
        assert_eq!((out.old_commit.as_str(), out.onto.as_str()), (f.round_commit.as_str(), tip.as_str()), "{out:?}");
        assert_eq!((out.round_commit.as_deref(), out.worktree_commit.as_deref()), (Some(f.round_commit.as_str()), Some(f.round_commit.as_str())), "nothing of the bot's from outside the round is taken");
        assert!(!out.checks_stand, "the rebase moved the tree, so the pre-rebase greens cannot stand for it: {out:?}");
        let reason = out.reason.clone().unwrap();
        assert!(reason.contains(&format!("bot/nightwatch had moved to {tip}: rebased {} onto it as {rebased}", f.round_commit)), "the branch and the commit that moved are named: {reason}");
        assert!(reason.ends_with("every verification will run again on the rebased tree"), "{reason}");
        assert!(!reason.contains("main had moved"), "{reason}");
        let row = f.row_of("rebase").result.clone().unwrap();
        assert_eq!((row["branch"].clone(), row["checks_stand"].clone()), (json!("bot/nightwatch"), json!(false)), "the row carries the decision: {row}");

        f.green_on(&f.round_commit, "run-1");
        let tree1 = g(&f.wt, &["rev-parse", &format!("{rebased}^{{tree}}")]);
        let refused = Acts::land_step(&f.ctx(), "run-1", f.land_in(&rebased, Some(&f.round_commit), Some(&f.round_commit))).unwrap_err();
        assert!(refused.reason().contains(&format!("no green verification row for item \"control-tests\" on tree {}", &tree1[..12])), "the landing reads the rebased tree, where nothing has run yet: {}", refused.reason());
        assert_eq!(g(&f.main, &["rev-parse", "refs/heads/bot/nightwatch"]), tip, "nothing moved");

        f.green_on(&rebased, "run-1");
        let landed = Acts::land_step(&f.ctx(), "run-1", f.land_in(&rebased, Some(&f.round_commit), Some(&f.round_commit))).unwrap();
        assert_eq!(landed.outcome, "green", "{landed:?}");
        let sha = landed.landed["commit"].as_str().unwrap().to_owned();
        assert_eq!(g(&f.main, &["rev-parse", &format!("{sha}^")]), tip, "on top of the tip that moved");
        assert_eq!(g(&f.main, &["rev-parse", "refs/heads/bot/nightwatch"]), sha, "landed on the bot's own branch");
        assert!(landed.receipt.get("earned_on").is_none(), "no pre-rebase commit is named as the measured one: {}", landed.receipt);
        assert_eq!(landed.receipt["tree"], json!(tree1), "the receipt names the tree that landed and was checked");
        assert!(landed.receipt["detail"].as_str().unwrap().contains(&format!("gate receipt covered tree {tree1}")), "{}", landed.receipt);
        assert_eq!(f.store.verification_rows(&f.task, &tree1, "run-1").unwrap().len(), 1, "the verification ran on the rebased tree");

        let history = close_with_history(&f, &sha).await;
        assert!(history.contains("## Rebase"), "{history}");
        assert!(history.contains(&format!("`bot/nightwatch` had moved to `{tip}` while the task waited to land. The change was rebased onto the tip that moved.")), "{history}");
        assert!(history.contains(&format!("- `app` (`bot/nightwatch`): the approved commit `{}` was rebased onto `{tip}` as `{rebased}`; the checks were run again on the rebased tree.", f.round_commit)), "{history}");
        assert!(history.contains("Every verification was run again on the rebased tree.") && !history.contains("stand for the landing"), "{history}");
        assert!(!history.contains("main had moved"), "{history}");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[tokio::test]
    async fn a_tip_that_moves_again_before_the_landing_rechecks_each_moved_tree() {
        let f = landing("land-bot-earned-twice", Some("nightwatch"));
        let tip = moved_branch(&f);
        let first = Acts::rebase_step(&f.ctx(), f.rebase_in(&f.round_commit)).unwrap();
        let once = first.new_commit.clone().unwrap();
        assert!(!first.checks_stand, "{first:?}");
        f.green_on(&once, "run-1");
        std::fs::write(f.main.join("more.rs"), "pub fn more() {}\n").unwrap();
        let again = commit(&f.main, "another task landed while this one was landing");
        g(&f.wt, &["update-ref", "refs/heads/bot/nightwatch", &again]);
        let second = Acts::rebase_step(&f.ctx(), f.rebase_in(&once)).unwrap();
        assert_eq!((second.outcome.as_str(), second.old_commit.as_str(), second.onto.as_str()), ("rebased", once.as_str(), again.as_str()), "{second:?}");
        assert!(!second.checks_stand, "{second:?}");
        let twice = second.new_commit.clone().unwrap();

        f.green_on(&f.round_commit, "run-1");
        let tree_of_twice = g(&f.wt, &["rev-parse", &format!("{twice}^{{tree}}")]);
        let refused = Acts::land_step(&f.ctx(), "run-1", f.land_in(&twice, Some(&f.round_commit), Some(&f.round_commit))).unwrap_err();
        assert!(refused.reason().contains(&format!("no green verification row for item \"control-tests\" on tree {}", &tree_of_twice[..12])), "greens from before the second rebase do not cover the tree that lands: {}", refused.reason());
        f.green_on(&twice, "run-1");
        let landed = Acts::land_step(&f.ctx(), "run-1", f.land_in(&twice, Some(&f.round_commit), Some(&f.round_commit))).unwrap();
        assert_eq!(landed.outcome, "green", "{landed:?}");
        let sha = landed.landed["commit"].as_str().unwrap().to_owned();
        assert_eq!(g(&f.main, &["rev-parse", &format!("{sha}^")]), again, "on top of the second tip");
        assert!(landed.receipt.get("earned_on").is_none(), "{}", landed.receipt);
        assert_eq!(landed.receipt["tree"], json!(tree_of_twice), "{}", landed.receipt);
        let rows = f.store.activities_of(&f.task).unwrap();
        assert_eq!(rows.iter().filter(|r| r.kind == "verify:control-tests").count(), 3, "the gate ran on the round's tree and on each rebased tree: {:?}", rows.iter().map(|r| r.kind.clone()).collect::<Vec<_>>());

        let history = close_with_history(&f, &sha).await;
        assert!(history.contains(&format!("`bot/nightwatch` had moved to `{tip}` and `bot/nightwatch` had moved to `{again}` while the task waited to land.")), "{history}");
        assert!(history.contains(&format!("- `app` (`bot/nightwatch`): the approved commit `{once}` was rebased onto `{again}` as `{twice}`; the checks were run again on the rebased tree.")), "{history}");
        assert!(history.contains("Every verification was run again on the rebased tree."), "{history}");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[tokio::test]
    async fn the_earned_checks_are_read_only_where_the_task_s_own_rebases_carry_them_to_the_commit_to_land() {
        let f = landing("land-bot-earned-stray", Some("nightwatch"));
        let tip = moved_branch(&f);
        let rebased = Acts::rebase_step(&f.ctx(), f.rebase_in(&f.round_commit)).unwrap().new_commit.clone().unwrap();
        f.green_on(&f.round_commit, "run-1");
        let stray = Acts::land_step(&f.ctx(), "run-1", f.landing(&rebased, Some(&f.round_commit), Some(&f.round_commit), Some(&f.base))).unwrap_err();
        assert!(stray.reason().contains(&format!("no rebase of this task carries {}, the commit the checks were earned on, to {rebased}", f.base)), "a commit no rebase of this task carried is not evidence for this landing: {}", stray.reason());
        assert_eq!(g(&f.main, &["rev-parse", "refs/heads/bot/nightwatch"]), tip, "nothing moved");
        let _ = std::fs::remove_dir_all(f.d);

        let taken = landing("land-bot-earned-taken", Some("nightwatch"));
        let tip = moved_branch(&taken);
        std::fs::write(taken.wt.join("doctor.rs"), FIXED).unwrap();
        let fix = commit(&taken.wt, "the doctor test waits for its write");
        let out = Acts::rebase_step(&taken.ctx(), taken.rebase_in(&taken.round_commit)).unwrap();
        let rebased = out.new_commit.clone().unwrap();
        assert!(!out.checks_stand, "the landing takes the bot's own commit, which no check has seen: {out:?}");
        assert!(out.reason.as_deref().unwrap().contains(&format!("bot/nightwatch had moved to {tip}: rebased {fix} onto it as {rebased}; every verification will run again on the rebased tree")), "{}", out.reason.as_deref().unwrap());
        taken.green_on(&taken.round_commit, "run-1");
        let refused = Acts::land_step(&taken.ctx(), "run-1", taken.landing(&rebased, Some(&taken.round_commit), Some(&fix), Some(&taken.round_commit))).unwrap_err();
        assert!(refused.reason().contains(&format!("the rebase that carried {} landed the worktree's commit {fix} with the round's {}, so the checks earned on {} do not stand for {rebased}", taken.round_commit, taken.round_commit, taken.round_commit)), "checks earned on the round's commit do not cover the bot's own: {}", refused.reason());
        assert_eq!(g(&taken.main, &["rev-parse", "refs/heads/bot/nightwatch"]), tip, "nothing moved");
        taken.green_on(&rebased, "run-1");
        let landed = Acts::land_step(&taken.ctx(), "run-1", taken.land_in(&rebased, Some(&taken.round_commit), Some(&fix))).unwrap();
        assert_eq!(landed.outcome, "green", "the gate on the rebased commit is what lands it, as before: {landed:?}");
        assert!(landed.receipt.get("earned_on").is_none(), "{}", landed.receipt);
        let _ = std::fs::remove_dir_all(taken.d);
    }

    #[tokio::test]
    async fn on_the_project_s_branch_the_rebase_still_brings_the_whole_gate_and_no_earned_commit_is_read() {
        let f = landing("land-person-rebased", None);
        std::fs::write(f.main.join("other.rs"), "pub fn other() {}\n").unwrap();
        let tip = commit(&f.main, "another task landed on main");
        let out = Acts::rebase_step(&f.ctx(), f.rebase_in(&f.round_commit)).unwrap();
        assert_eq!(out.outcome, "rebased", "{out:?}");
        let rebased = out.new_commit.clone().unwrap();
        assert!(!out.checks_stand, "{out:?}");
        assert_eq!(out.reason.clone().unwrap(), format!("main had moved to {tip}: rebased {} onto it as {rebased}; every verification will run again on the rebased tree", f.round_commit), "the project's branch keeps today's rule, and the message names the branch and the commit that moved");
        assert_eq!(f.row_of("rebase").result.as_ref().unwrap()["checks_stand"], json!(false));

        f.green_on(&f.round_commit, "run-1");
        let refused = Acts::land_step(&f.ctx(), "run-1", f.landing(&rebased, None, None, Some(&f.round_commit))).unwrap_err();
        assert!(refused.reason().contains(&format!("the checks earned on {} stand only for a landing on a bot's own branch, not on main", f.round_commit)), "{}", refused.reason());
        assert_eq!(g(&f.main, &["rev-parse", "refs/heads/main"]), tip, "nothing moved");

        f.green_on(&rebased, "run-1");
        let landed = Acts::land_step(&f.ctx(), "run-1", f.land_in(&rebased, None, None)).unwrap();
        assert_eq!(landed.outcome, "green", "{landed:?}");
        assert!(landed.receipt.get("earned_on").is_none(), "{}", landed.receipt);
        let sha = landed.landed["commit"].as_str().unwrap().to_owned();
        assert_eq!(g(&f.main, &["rev-parse", "refs/heads/main"]), sha, "landed on the project's branch");
        let history = close_with_history(&f, &sha).await;
        assert!(history.contains(&format!("`main` had moved to `{tip}` while the task waited to land.")) && history.contains(&format!("- `app` (`main`): the approved commit `{}` was rebased onto `{tip}` as `{rebased}`; the checks were run again on the rebased tree.", f.round_commit)), "{history}");
        assert!(history.contains("Every verification was run again on the rebased tree.") && !history.contains("stand for the landing"), "{history}");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[tokio::test]
    async fn a_bot_branch_created_at_the_landing_leaves_the_checks_standing_when_the_approved_commit_is_all_that_lands() {
        let f = landing("land-bot-created-earned", Some("nightwatch"));
        let out = Acts::rebase_step(&f.ctx(), f.rebase_in(&f.round_commit)).unwrap();
        assert_eq!((out.outcome.as_str(), out.new_commit.as_deref()), ("rebased", Some(f.round_commit.as_str())), "{out:?}");
        assert!(out.checks_stand, "{out:?}");
        let reason = out.reason.clone().unwrap();
        assert!(reason.starts_with("landing branch bot/nightwatch did not exist: created it from main; ") && reason.ends_with(&format!("the checks the task earned on {} stand for the landing: nothing runs again on the rebased tree because the tip moved, and the merge ticket measures the whole branch before anything reaches the project's branch", f.round_commit)), "{reason}");
        f.green_on(&f.round_commit, "run-1");
        let landed = Acts::land_step(&f.ctx(), "run-1", f.land_in(&f.round_commit, Some(&f.round_commit), Some(&f.round_commit))).unwrap();
        assert_eq!(landed.outcome, "green", "{landed:?}");
        assert!(landed.receipt.get("earned_on").is_none(), "the commit to land is the commit that was checked: {}", landed.receipt);
        assert_eq!(g(&f.main, &["rev-parse", "refs/heads/bot/nightwatch"]), landed.landed["commit"].as_str().unwrap(), "landed on the branch created for it");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[test]
    fn a_bot_branch_created_from_a_moved_base_reruns_the_checks_on_the_rebased_tree() {
        let f = landing("land-bot-created-moved", Some("nightwatch"));
        std::fs::write(f.main.join("fix.rs"), "pub fn fix() {}\n").unwrap();
        let tip = commit(&f.main, "a fix landed on main before the bot branch existed");
        let out = Acts::rebase_step(&f.ctx(), f.rebase_in(&f.round_commit)).unwrap();
        assert_eq!(out.outcome, "rebased", "{out:?}");
        assert_eq!(out.onto, tip);
        assert!(!out.checks_stand, "the branch was created from a base tip the checked tree did not carry: {out:?}");
        assert!(out.reason.as_deref().unwrap().ends_with("every verification will run again on the rebased tree"), "{}", out.reason.as_deref().unwrap());
        let rebased = out.new_commit.unwrap();
        f.green_on(&rebased, "run-1");
        let landed = Acts::land_step(&f.ctx(), "run-1", f.land_in(&rebased, Some(&f.round_commit), Some(&f.round_commit))).unwrap();
        assert_eq!(landed.outcome, "green", "{landed:?}");
        assert!(landed.receipt.get("earned_on").is_none());
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[tokio::test]
    async fn a_conflict_on_a_bot_s_own_branch_names_that_branch_and_the_resolution_round_s_own_gate_is_what_lands() {
        let f = landing("land-bot-conflict-earned", Some("nightwatch"));
        std::fs::write(f.main.join("doctor.rs"), "fn tool_script() { main_changed_this() }\n").unwrap();
        let tip = commit(&f.main, "another task changed the same file");
        rebase::create_branch(&f.wt, "bot/nightwatch", &tip).unwrap();
        let out = Acts::rebase_step(&f.ctx(), f.rebase_in(&f.round_commit)).unwrap();
        assert_eq!((out.outcome.as_str(), out.conflicts.clone(), out.checks_stand), ("conflict", vec!["doctor.rs".to_owned()], false), "{out:?}");
        assert_eq!(out.reason.as_deref(), Some(format!("rebase conflict on bot/nightwatch (onto {tip}): doctor.rs; the worktree was restored to the approved commit {}", f.round_commit).as_str()), "the conflict names the branch that moved, not main");
        assert_eq!(g(&f.wt, &["rev-parse", "HEAD"]), f.round_commit, "nothing is handed to a gate: the workflow starts a resolution round");

        std::fs::write(f.wt.join("doctor.rs"), "fn tool_script() { let script = write_it_first(); main_changed_this(); run(script); }\n").unwrap();
        let resolved = commit(&f.wt, "ticket 261205-NblY: resolved the landing conflict");
        let agent = f.store.start_activity(&f.task, "agent", Some(2)).unwrap();
        f.store.finish_activity(agent, 0.0, "done", None, None).unwrap();
        let out = Acts::rebase_step(&f.ctx(), f.rebase_in(&resolved)).unwrap();
        assert_eq!(out.outcome, "rebased", "{out:?}");
        let landed_commit = out.new_commit.clone().unwrap();
        assert_eq!((out.old_commit.as_str(), out.onto.as_str()), (resolved.as_str(), tip.as_str()), "{out:?}");
        assert!(out.checks_stand, "the round's own gate is the full run a conflict keeps; after it the landing needs no other: {out:?}");
        assert!(out.reason.as_deref().unwrap().ends_with(&format!("the checks the task earned on {resolved} stand for the landing: nothing runs again on the rebased tree because the tip moved, and the merge ticket measures the whole branch before anything reaches the project's branch")), "{}", out.reason.as_deref().unwrap());

        f.green_on(&resolved, "run-2");
        let landed = Acts::land_step(&f.ctx(), "run-2", f.landing(&landed_commit, Some(&resolved), Some(&resolved), Some(&resolved))).unwrap();
        assert_eq!(landed.outcome, "green", "{landed:?}");
        let sha = landed.landed["commit"].as_str().unwrap().to_owned();
        assert_eq!(g(&f.main, &["rev-parse", &format!("{sha}^")]), tip, "on top of the tip the round resolved against");
        assert!(g(&f.wt, &["show", &format!("{sha}:doctor.rs")]).contains("write_it_first") && g(&f.wt, &["show", &format!("{sha}:doctor.rs")]).contains("main_changed_this"), "both sides' intent");
        assert_eq!(f.store.activities_of(&f.task).unwrap().iter().filter(|r| r.kind == "verify:control-tests").count(), 1, "the resolution round's gate is the only run");
        let _ = std::fs::remove_dir_all(f.d);
    }
