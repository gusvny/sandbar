        use super::*;

        fn g(dir: &Path, a: &[&str]) -> String {
            crate::project::git(dir, a).unwrap()
        }

        fn commit(dir: &Path, msg: &str) {
            g(dir, &["add", "-A"]);
            g(dir, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", msg]);
        }

        fn repo(tag: &str) -> (PathBuf, String, String) {
            let d = crate::test_dir(tag);
            std::fs::create_dir_all(&d).unwrap();
            g(&d, &["init", "-q", "-b", "main"]);
            std::fs::write(d.join("f"), "one\n").unwrap();
            commit(&d, "base");
            let main = g(&d, &["rev-parse", "HEAD"]);
            g(&d, &["checkout", "-q", "-b", "bot/nightwatch"]);
            std::fs::write(d.join("f"), "two\n").unwrap();
            commit(&d, "bot work");
            let bot = g(&d, &["rev-parse", "HEAD"]);
            g(&d, &["checkout", "-q", "main"]);
            (d, main, bot)
        }

        #[test]
        fn a_fast_forward_moves_the_project_branch_and_leaves_main_s_ancestor_intact() {
            let (d, main, bot) = repo("merge-ff");
            let (target_tip, source_tip) = check(&d, "main", "bot/nightwatch", &bot).unwrap();
            assert_eq!((target_tip.as_str(), source_tip.as_str()), (main.as_str(), bot.as_str()));
            fast_forward(&d, "main", &source_tip, &target_tip, "t-merge").unwrap();
            assert_eq!(g(&d, &["rev-parse", "refs/heads/main"]), bot, "main is exactly the bot branch tip");
        }

        #[test]
        fn a_merge_brings_a_main_checkout_left_behind_along_and_leaves_one_with_a_person_s_edit_alone() {
            let (d, main, bot) = repo("merge-checkout");
            let wt = d.join("runs").join("t").join("app");
            crate::worktrees::create(&d, &wt, &main).unwrap();
            g(&d, &["update-ref", "-m", "sandbar merge t", "refs/heads/main", &bot, &main]);
            assert!(g(&d, &["status", "--porcelain", "--untracked-files=no"]).starts_with("M  f"), "precondition: the merge's work as a staged reversion; got {:?}", g(&d, &["status", "--porcelain", "--untracked-files=no"]));
            let refreshed = update_main_checkout(&wt, "main", &main, &bot);
            assert!(refreshed.note.contains("refreshed to"), "{}", refreshed.note);
            assert_eq!(g(&d, &["status", "--porcelain", "--untracked-files=no"]), "", "the checkout holds the merged tree");
            assert_eq!(std::fs::read_to_string(d.join("f")).unwrap(), "two\n");
            let _ = std::fs::remove_dir_all(&d);

            let (d, main, bot) = repo("merge-checkout-edit");
            let wt = d.join("runs").join("t").join("app");
            crate::worktrees::create(&d, &wt, &main).unwrap();
            std::fs::write(d.join("f"), "mine\n").unwrap();
            g(&d, &["update-ref", "-m", "sandbar merge t", "refs/heads/main", &bot, &main]);
            let refreshed = update_main_checkout(&wt, "main", &main, &bot);
            assert!(refreshed.note.contains("left alone: the checkout has uncommitted work"), "{}", refreshed.note);
            assert!(refreshed.note.contains("the checkout is 1 landing(s) behind"), "{}", refreshed.note);
            assert_eq!(std::fs::read_to_string(d.join("f")).unwrap(), "mine\n", "the person's edit is untouched");
            assert_eq!(g(&d, &["rev-parse", "refs/heads/main"]), bot, "the merge moved the branch whatever the checkout holds");
            let _ = std::fs::remove_dir_all(&d);
        }

        #[test]
        fn a_diverged_branch_is_refused_with_a_reason_and_nothing_moves() {
            let (d, _main, _bot) = repo("merge-diverged");
            g(&d, &["checkout", "-q", "main"]);
            std::fs::write(d.join("other"), "main moved\n").unwrap();
            commit(&d, "main moved");
            let main_tip = g(&d, &["rev-parse", "refs/heads/main"]);
            let bot = g(&d, &["rev-parse", "refs/heads/bot/nightwatch"]);
            let e = check(&d, "main", "bot/nightwatch", &bot).unwrap_err();
            assert!(e.reason().contains("not a fast-forward") && e.reason().contains("nothing moved"), "{}", e.reason());
            assert_eq!(g(&d, &["rev-parse", "refs/heads/main"]), main_tip, "the target did not move");
        }

        #[test]
        fn a_bot_branch_that_moved_after_the_verifications_is_refused() {
            let (d, main, bot) = repo("merge-moved");
            let old = &bot[..12];
            let moved = check(&d, "main", "bot/nightwatch", old).unwrap_err();
            assert!(moved.reason().contains("moved from"), "{}", moved.reason());
            assert_eq!(g(&d, &["rev-parse", "refs/heads/main"]), main, "the target did not move");
        }

        const DECLARATION_FILE: &str = "version = 1\nname = \"demo\"\n[[repositories]]\nid = \"app\"\nbranch = \"main\"\nmode = \"fast-forward\"\n[workflows.quickdev]\ndefinition = \"builtin.quickdev\"\n[[verifications]]\nid = \"tests\"\nrepo = \"app\"\nrun = \"./gate.sh\"\n";

        fn declaration_repo(tag: &str, added: &str) -> (PathBuf, PathBuf, String) {
            let ws = crate::test_dir(tag);
            let d = ws.join("knowledge");
            std::fs::create_dir_all(&d).unwrap();
            g(&d, &["init", "-q", "-b", "main"]);
            std::fs::write(d.join("sandbar.project"), DECLARATION_FILE).unwrap();
            commit(&d, "base");
            g(&d, &["checkout", "-q", "-b", "bot/nightwatch"]);
            std::fs::write(d.join("sandbar.project"), format!("{DECLARATION_FILE}{added}")).unwrap();
            commit(&d, "declaration");
            let bot = g(&d, &["rev-parse", "HEAD"]);
            g(&d, &["checkout", "-q", "main"]);
            (ws, d, bot)
        }

        fn store_with_task(ws: &Path, task: &str, repos: &[&str]) -> Store {
            let s = Store::open(&crate::test_dir(&format!("{task}-db"))).unwrap();
            s.upsert_project("demo", &ws.to_string_lossy()).unwrap();
            s.insert_task(&crate::store::TaskRow { id: task.into(), project: "demo".into(), created_by: "t".into(), owner: None, created_at: crate::store::now(), tags: json!([]), title: "t".into(), desc: "".into(), spec_files: json!([]), model_overrides: json!({}), workflow: "quickdev".into(), workflow_id: Some("task-x".into()), worktrees: json!(repos.iter().map(|r| json!({"repo": r, "branch": "main", "base_commit": "b", "commit": null})).collect::<Vec<_>>()), rounds: 0, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}) }).unwrap();
            s
        }

        fn control_worktree(ws: &Path, task: &str, base_tools: &[&str], base_workflows: &[&str], tools: &[&str], workflows: &[&str]) -> String {
            let d = crate::types::task_worktree_dir(&ws.join(".sandbar/runs").join(task), task, "sandbar");
            std::fs::create_dir_all(d.join("control/src")).unwrap();
            g(&d, &["init", "-q", "-b", "main"]);
            let quoted = |names: &[&str]| names.iter().map(|n| format!("\"{n}\"")).collect::<Vec<_>>().join(", ");
            let write = |tools: &[&str], workflows: &[&str]| {
                std::fs::write(d.join("control/src/builtin.rs"), format!("pub const BUILTIN_TOOLS: &[&str] = &[{}];\n", quoted(tools))).unwrap();
                std::fs::write(d.join("control/src/project.rs"), format!("pub const BUILTIN_WORKFLOWS: &[&str] = &[{}];\n", quoted(workflows))).unwrap();
            };
            write(base_tools, base_workflows);
            g(&d, &["add", "-A"]);
            g(&d, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "base"]);
            let base = g(&d, &["rev-parse", "HEAD"]);
            write(tools, workflows);
            if !g(&d, &["status", "--porcelain"]).is_empty() {
                g(&d, &["add", "-A"]);
                g(&d, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "control"]);
            }
            base
        }

        #[test]
        fn a_merge_candidate_adding_an_unknown_built_in_is_refused_until_its_control_diff_defines_it() {
            let added = "\n[workflows.release]\ndefinition = \"builtin.release-check\"\n";
            let (ws, d, bot) = declaration_repo("merge-declaration", added);
            let base = g(&d, &["rev-parse", "refs/heads/main"]);
            let s = store_with_task(&ws, "t-merge-decl", &["knowledge"]);
            let repo = MergeRepo { id: "knowledge".into(), mode: "fast-forward".into(), target: "main".into(), source: "bot/nightwatch".into(), commit: bot.clone(), worktree: d.to_string_lossy().into_owned() };
            let e = check_all(&s, "t-merge-decl", &[repo.clone()]).unwrap_err().reason();
            assert!(e.contains("this declaration names builtin.release-check, which this control plane does not know; land the control change first or in the same task"), "{e}");
            assert_eq!(g(&d, &["rev-parse", "refs/heads/main"]), base, "the merge check moves nothing");

            let base = control_worktree(&ws, "t-merge-decl", &["builtin.no-secrets"], &["builtin.quickdev"], &["builtin.no-secrets"], &["builtin.quickdev", "builtin.release-check"]);
            let e = check_all(&s, "t-merge-decl", &[repo.clone()]).unwrap_err().reason();
            assert!(e.contains("does not know"), "a control change in a worktree the task does not list does not count: {e}");
            s.set_worktrees("t-merge-decl", &[json!({"repo": "knowledge", "branch": "main", "base_commit": "b", "commit": null}), json!({"repo": "sandbar", "branch": "main", "base_commit": base, "commit": null})]).unwrap();
            assert_eq!(check_all(&s, "t-merge-decl", &[repo]).unwrap().len(), 1, "the same candidate lands with the control diff that defines it");

            let _ = std::fs::remove_dir_all(&ws);
        }
