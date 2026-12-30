        use super::*;
        use crate::store::TaskRow;

        fn repo() -> (PathBuf, String, String) {
            let d = crate::test_dir("land-test");
            std::fs::create_dir_all(&d).unwrap();
            let g = |a: &[&str]| crate::project::git(&d, a).unwrap();
            g(&["init", "-q", "-b", "main"]);
            std::fs::write(d.join("f"), "one").unwrap();
            g(&["add", "-A"]);
            g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
            std::fs::write(d.join("f"), "two").unwrap();
            g(&["add", "-A"]);
            g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "two"]);
            (d.clone(), g(&["rev-parse", "HEAD"]), g(&["rev-parse", "HEAD^{tree}"]))
        }

        fn store() -> Store {
            let d = crate::test_dir("land-db-test");
            Store::open(&d).unwrap()
        }

        fn task(s: &Store, id: &str) {
            s.insert_task(&TaskRow { id: id.into(), project: "p".into(), created_by: "t".into(), owner: None, created_at: crate::store::now(), tags: json!([]), title: "t".into(), desc: "".into(), spec_files: json!([]), model_overrides: json!({}), workflow: "quickdev".into(), workflow_id: Some("task-x".into()), worktrees: json!([]), rounds: 0, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}) }).unwrap();
        }

        fn verify_row(s: &Store, task: &str, item: &str, status: &str, tree: &str, fp: &str, run: &str) -> i64 {
            let a = s.start_activity(task, &format!("verify:{item}"), Some(1)).unwrap();
            s.finish_activity(a, 0.2, status, None, None).unwrap();
            s.set_activity_result(a, &json!({"verdict": status, "item": item, "tree": tree, "fingerprint": fp, "workflow_id": "task-x", "run_id": run})).unwrap();
            a
        }

        fn fabricated(task: &str, tree: &str) -> Value {
            json!({"verdict": "green", "ticket": task, "tree": tree, "env": {"fingerprint": "fp-same-image"}, "reds": []})
        }

        fn q<'a>(task: &'a str, tree: &'a str, run: &'a str, receipt: &'a Value, items: &'a [String]) -> LandingQuery<'a> {
            LandingQuery { task, repo: "app", tree, run_id: run, receipt, expected_items: items, reds: &[], earned_on: None }
        }

        #[test]
        fn a_fabricated_green_receipt_is_refused_when_no_verification_ran() {
            let s = store();
            task(&s, "t1");
            let r = check_landing(&s, &q("t1", "tree-a", "run-1", &fabricated("t1", "tree-a"), &["tests".into()]));
            let e = r.err().unwrap().to_string();
            assert!(e.contains("land refused") && e.contains("no green verification row for item \"tests\""), "{e}");
        }

        #[test]
        fn a_fabricated_green_receipt_is_refused_when_the_verification_was_red() {
            let s = store();
            task(&s, "t2");
            verify_row(&s, "t2", "tests", "red", "tree-a", "fp-same-image", "run-1");
            let r = check_landing(&s, &q("t2", "tree-a", "run-1", &fabricated("t2", "tree-a"), &["tests".into()]));
            assert!(r.err().unwrap().to_string().contains("no green verification row"), "a red row must not be upgraded by a green receipt");
        }

        #[test]
        fn a_landing_after_a_resolved_rebase_conflict_still_needs_a_green_verify_row() {
            let s = store();
            task(&s, "t2r");
            let rebase = s.start_activity("t2r", "rebase", Some(1)).unwrap();
            s.finish_activity(rebase, 0.1, "conflict", None, None).unwrap();
            s.set_activity_result(rebase, &json!({"outcome": "conflict", "onto": "main-tip", "conflicts": ["ui/core/src/strings.rs"]})).unwrap();
            verify_row(&s, "t2r", "tests", "red", "tree-a", "fp-same-image", "run-1");
            let e = check_landing(&s, &q("t2r", "tree-a", "run-1", &fabricated("t2r", "tree-a"), &["tests".into()])).err().unwrap().to_string();
            assert!(e.contains("no green verification row for item \"tests\""), "a resolved conflict does not waive the verify gate: {e}");
        }

        #[test]
        fn a_green_row_for_another_tree_or_run_does_not_count() {
            let s = store();
            task(&s, "t3");
            verify_row(&s, "t3", "tests", "green", "tree-other", "fp-same-image", "run-1");
            verify_row(&s, "t3", "tests", "green", "tree-a", "fp-same-image", "run-EARLIER");
            let r = check_landing(&s, &q("t3", "tree-a", "run-1", &fabricated("t3", "tree-a"), &["tests".into()]));
            assert!(r.err().unwrap().to_string().contains("no green verification row"), "a green on another tree or an earlier run is not evidence for this landing");
        }

        #[test]
        fn a_receipt_that_disagrees_with_the_recorded_rows_is_refused() {
            let s = store();
            task(&s, "t4");
            verify_row(&s, "t4", "tests", "green", "tree-a", "fp-real", "run-1");
            let mut r = fabricated("t4", "tree-a");
            r["env"]["fingerprint"] = json!("fp-forged");
            let e = check_landing(&s, &q("t4", "tree-a", "run-1", &r, &["tests".into()])).err().unwrap().to_string();
            assert!(e.contains("fingerprint"), "{e}");
            let mut r2 = fabricated("t4", "tree-a");
            r2["verdict"] = json!("red");
            assert!(check_landing(&s, &q("t4", "tree-a", "run-1", &r2, &["tests".into()])).is_err());
        }

        #[test]
        fn every_declared_item_needs_its_own_green_row() {
            let s = store();
            task(&s, "t5");
            verify_row(&s, "t5", "tests", "green", "tree-a", "fp-same-image", "run-1");
            let items = vec!["tests".to_owned(), "lint".to_owned()];
            let e = check_landing(&s, &q("t5", "tree-a", "run-1", &fabricated("t5", "tree-a"), &items)).err().unwrap().to_string();
            assert!(e.contains("\"lint\"") && !e.contains("\"tests\""), "{e}");
        }

        #[test]
        fn recorded_green_rows_for_this_tree_and_run_let_it_land() {
            let s = store();
            task(&s, "t6");
            verify_row(&s, "t6", "tests", "green", "tree-a", "fp-same-image", "run-1");
            verify_row(&s, "t6", "tests", "red", "tree-a", "fp-same-image", "run-0"); // an earlier red attempt
            let ok = check_landing(&s, &q("t6", "tree-a", "run-1", &fabricated("t6", "tree-a"), &["tests".into()])).unwrap();
            assert_eq!(ok.fingerprints, vec!["fp-same-image".to_owned()]);
        }

        #[test]
        fn a_rust_gate_receipt_cross_checks_against_its_activity_row() {
            let s = store();
            task(&s, "t12");
            verify_row(&s, "t12", "tests", "green", "tree-a", "fp-rust", "run-1");
            let receipt = json!({
                "ticket": "t12",
                "activity": "run_gate",
                "verdict": "green",
                "command": "./verify.sh",
                "exit_code": 0,
                "reds": [],
                "tree": "tree-a",
                "env": {
                    "runner": "runner-host",
                    "image": "sandbar-runner:gw-s20",
                    "image_id": "sha256:abc",
                    "toolchain": "rustc 1.92.0; cargo 1.92.0; git 2.39",
                    "fingerprint": "fp-rust",
                },
            });
            let ok = check_landing(&s, &q("t12", "tree-a", "run-1", &receipt, &["tests".into()])).unwrap();
            assert_eq!(ok.fingerprints, vec!["fp-rust".to_owned()]);
        }

        #[test]
        fn a_green_row_for_the_previous_commit_does_not_cover_the_next_one() {
            let (d, head, head_tree) = repo();
            let parent_tree = crate::project::git(&d, &["rev-parse", &format!("{head}^^{{tree}}")]).unwrap();
            let s = store();
            task(&s, "t7");
            verify_row(&s, "t7", "tests", "green", &parent_tree, "fp-same-image", "run-1");
            let e = check_landing(&s, &q("t7", &head_tree, "run-1", &fabricated("t7", &head_tree), &["tests".into()])).err().unwrap().to_string();
            assert!(e.contains("no green verification row"), "{e}");
        }

        #[test]
        fn a_repository_with_no_declared_item_needs_neither_a_green_row_nor_a_receipt() {
            let s = store();
            task(&s, "t8");
            let none = Value::Null;
            let ok = check_landing(&s, &q("t8", "tree-a", "run-1", &none, &[])).unwrap();
            assert!(ok.fingerprints.is_empty());
        }

        #[test]
        fn a_branch_tip_already_at_the_commit_is_already_landed_before_the_precondition() {
            let (d, head, tree) = repo();
            let s = store();
            task(&s, "t9");
            let none = Value::Null;
            let decision = precheck(&s, &q("t9", &tree, "run-1", &none, &["tests".into()]), &d, "main", &head).unwrap();
            assert_eq!(decision, LandingDecision::AlreadyLanded(head), "no green row was needed");
        }

        #[test]
        fn a_tip_that_descends_from_the_commit_is_already_landed() {
            let (d, head, _tree) = repo();
            let parent = crate::project::git(&d, &["rev-parse", &format!("{head}^")]).unwrap();
            let parent_tree = crate::project::git(&d, &["rev-parse", &format!("{parent}^{{tree}}")]).unwrap();
            let s = store();
            task(&s, "t10");
            let none = Value::Null;
            let decision = precheck(&s, &q("t10", &parent_tree, "run-1", &none, &["tests".into()]), &d, "main", &parent).unwrap();
            assert_eq!(decision, LandingDecision::AlreadyLanded(parent), "the task's commit is already on the branch");
        }

        #[test]
        fn an_amended_copy_on_the_branch_is_already_landed() {
            let d = crate::test_dir("land-amended-test");
            std::fs::create_dir_all(&d).unwrap();
            let g = |a: &[&str]| crate::project::git(&d, a).unwrap();
            g(&["init", "-q", "-b", "main"]);
            std::fs::write(d.join("f"), "base").unwrap();
            g(&["add", "-A"]);
            g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "base"]);
            std::fs::write(d.join("f"), "task").unwrap();
            g(&["add", "-A"]);
            g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "ticket t-amended: work"]);
            let commit = g(&["rev-parse", "HEAD"]);
            let tree = g(&["rev-parse", "HEAD^{tree}"]);
            let parent = g(&["rev-parse", "HEAD^"]);
            let amended = g(&["-c", "user.name=sandbar-control", "-c", "user.email=control@sandbar.invalid", "commit-tree", &tree, "-p", &parent, "-m", "ticket t-amended: work\n\nWhat: work\nWhy: test"]);
            g(&["update-ref", "refs/heads/main", &amended, &commit]);
            let s = store();
            task(&s, "t-amended");
            let decision = precheck(&s, &q("t-amended", &tree, "run-1", &Value::Null, &[]), &d, "main", &commit).unwrap();
            assert_eq!(decision, LandingDecision::AlreadyLanded(amended), "the amended copy is this task's landing");
        }

        #[test]
        fn a_gateway_only_change_refuses_to_land_when_its_row_is_red() {
            let s = store();
            task(&s, "t11");
            verify_row(&s, "t11", "gateway-tests", "red", "tree-gateway", "fp-same-image", "run-1");
            let e = check_landing(&s, &q("t11", "tree-gateway", "run-1", &fabricated("t11", "tree-gateway"), &["gateway-tests".into()])).err().unwrap().to_string();
            assert!(e.contains("no green verification row for item \"gateway-tests\""), "{e}");
        }

        fn ctx_of(s: &Store, tag: &str) -> crate::activities::Ctx {
            crate::activities::Ctx { store: s.clone(), events: crate::events::EventLog::new(), gateway: crate::gateway::Gateway::new("http://127.0.0.1:1"), gateway_proxy: String::new(), data_dir: crate::test_dir(tag) }
        }

        fn verify_input(task: &str, item: &str, tool: &str, worktree: &Path, commit: &str) -> crate::types::VerifyIn {
            crate::types::VerifyIn { task: task.into(), item: item.into(), repo: crate::types::RepoTarget { id: "app".into(), branch: "main".into(), mode: "fast-forward".into(), base_commit: "b".into(), worktree: worktree.to_string_lossy().into_owned() }, commit: commit.into(), command: String::new(), tool: Some(tool.into()), workspace: "/nowhere".into(), timeout_s: 60, runtime: crate::types::RUNTIME_HOST.into(), run_dir: "/nowhere/run".into() }
        }

        #[test]
        fn a_builtin_scan_reads_the_tip_the_task_was_rebased_onto_from_its_own_rows() {
            let s = store();
            task(&s, "t-span");
            let repo = crate::types::RepoTarget { id: "app".into(), branch: "main".into(), mode: "fast-forward".into(), base_commit: "b".into(), worktree: "/nowhere/app".into() };
            let none = crate::activities::Acts::repo_diff_for_task(&s, "t-span", &repo, "c").unwrap();
            assert_eq!((none.base.as_str(), none.head.as_str(), none.landing_base.as_deref()), ("b", "c", None), "a task that never rebased is read from its base");
            let rebased = |status: &str, repo_id: &str, onto: &str| {
                let a = s.start_activity("t-span", "rebase", Some(1)).unwrap();
                s.finish_activity(a, 0.1, status, None, None).unwrap();
                s.set_activity_result(a, &json!({"repo": repo_id, "onto": onto, "outcome": status})).unwrap();
            };
            rebased("rebased", "app", "m1");
            rebased("conflict", "app", "m2");
            rebased("rebased", "elsewhere", "m3");
            rebased("up-to-date", "app", "m4");
            let one = crate::activities::Acts::repo_diff_for_task(&s, "t-span", &repo, "c").unwrap();
            assert_eq!(one.landing_base.as_deref(), Some("m2"), "the newest rebase outcome of this repository names the span, a conflict's onto included: {:?}", one.landing_base);
            rebased("rebased", "app", "m5");
            let two = crate::activities::Acts::repo_diff_for_task(&s, "t-span", &repo, "c").unwrap();
            assert_eq!(two.landing_base.as_deref(), Some("m5"), "the newest rebase wins: {:?}", two.landing_base);
        }

        #[test]
        fn an_unknown_verification_item_is_recorded_as_not_run_and_the_landing_takes_its_row() {
            let (d, head, tree) = repo();
            let tree = tree.as_str();
            let s = store();
            task(&s, "t-unknown");
            let c = ctx_of(&s, "not-run-db");
            let act = s.start_activity("t-unknown", "verify:no-comments", Some(1)).unwrap();
            let out = futures::executor::block_on(crate::activities::Acts::record_not_run(&c, act, Instant::now(), &verify_input("t-unknown", "no-comments", "builtin.no-comments", &d, &head), "builtin.no-comments", Some("wf".into()), Some("run-1".into()))).unwrap();
            assert_eq!(out.receipt["verdict"], json!("not-run"), "never green, never red: {}", out.receipt);
            assert_eq!(out.receipt["note"], json!("not run: unknown to this control plane"));
            assert_eq!(out.receipt["tree"], json!(tree), "the row names the tree it did not run on");
            let row = s.activities_of("t-unknown").unwrap().into_iter().find(|a| a.id == act).unwrap();
            assert_eq!(row.status.as_deref(), Some("not-run"));
            assert_eq!(row.reason.as_deref(), Some("not run: unknown to this control plane"));
            assert_eq!(row.result.as_ref().and_then(|r| r.get("unknown")), Some(&json!(true)));
            assert_eq!(row.result.as_ref().and_then(|r| r.get("run_id")).and_then(Value::as_str), Some("run-1"));

            let items = vec!["tests".to_owned(), "no-comments".to_owned()];
            let e = check_landing(&s, &q("t-unknown", tree, "run-1", &Value::Null, &items)).err().unwrap().to_string();
            assert!(e.contains("\"tests\"") && !e.contains("\"no-comments\""), "the not-run row stands for its own item only: {e}");
            verify_row(&s, "t-unknown", "tests", "green", tree, "fp-same-image", "run-1");
            let ok = check_landing(&s, &q("t-unknown", tree, "run-1", &fabricated("t-unknown", tree), &items)).unwrap();
            assert_eq!(ok.fingerprints, vec!["fp-same-image".to_owned()]);
            let e = check_landing(&s, &q("t-unknown", tree, "run-EARLIER", &fabricated("t-unknown", tree), &items)).err().unwrap().to_string();
            assert!(e.contains("\"no-comments\""), "a not-run row of another run is not this landing's: {e}");
            let only = vec!["no-comments".to_owned()];
            assert!(check_landing(&s, &q("t-unknown", tree, "run-1", &fabricated("t-unknown", tree), &only)).is_ok(), "an item that was not run does not block the landing");

            let s_alone = store();
            task(&s_alone, "t-alone");
            let c = ctx_of(&s_alone, "not-run-alone");
            let act = s_alone.start_activity("t-alone", "verify:no-comments", Some(1)).unwrap();
            futures::executor::block_on(crate::activities::Acts::record_not_run(&c, act, Instant::now(), &verify_input("t-alone", "no-comments", "builtin.no-comments", &d, &head), "builtin.no-comments", Some("wf".into()), Some("run-1".into()))).unwrap();
            assert!(check_landing(&s_alone, &q("t-alone", tree, "run-1", &Value::Null, &only)).is_ok(), "a repository whose only item was not run lands without any receipt");
            let _ = std::fs::remove_dir_all(&d);
        }

        const DECLARATION_FILE: &str = "version = 1\nname = \"demo\"\n[[repositories]]\nid = \"app\"\nbranch = \"main\"\nmode = \"fast-forward\"\n[workflows.quickdev]\ndefinition = \"builtin.quickdev\"\n[[verifications]]\nid = \"tests\"\nrepo = \"app\"\nrun = \"./gate.sh\"\n";

        fn declaration_workspace(tag: &str, added: &str) -> (PathBuf, PathBuf, String, String) {
            let ws = crate::test_dir(tag);
            let d = ws.join("knowledge");
            std::fs::create_dir_all(&d).unwrap();
            let g = |a: &[&str]| crate::project::git(&d, a).unwrap();
            g(&["init", "-q", "-b", "main"]);
            std::fs::write(d.join("sandbar.project"), DECLARATION_FILE).unwrap();
            g(&["add", "-A"]);
            g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "base"]);
            g(&["checkout", "-q", "--detach"]);
            std::fs::write(d.join("sandbar.project"), format!("{DECLARATION_FILE}{added}")).unwrap();
            g(&["add", "-A"]);
            g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "declaration"]);
            let commit = g(&["rev-parse", "HEAD"]);
            let tree = g(&["rev-parse", "HEAD^{tree}"]);
            (ws.clone(), d, commit, tree)
        }

        fn declaration_store(ws: &Path, task: &str, repos: &[&str]) -> Store {
            let s = store();
            s.upsert_project("demo", &ws.to_string_lossy()).unwrap();
            s.insert_task(&TaskRow { id: task.into(), project: "demo".into(), created_by: "t".into(), owner: None, created_at: crate::store::now(), tags: json!([]), title: "t".into(), desc: "".into(), spec_files: json!([]), model_overrides: json!({}), workflow: "quickdev".into(), workflow_id: Some("task-x".into()), worktrees: json!(repos.iter().map(|r| json!({"repo": r, "branch": "main", "base_commit": "b", "commit": null})).collect::<Vec<_>>()), rounds: 0, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}) }).unwrap();
            s
        }

        fn control_worktree(ws: &Path, task: &str, base_tools: &[&str], base_workflows: &[&str], tools: &[&str], workflows: &[&str]) -> String {
            let d = crate::types::task_worktree_dir(&ws.join(".sandbar/runs").join(task), task, "sandbar");
            std::fs::create_dir_all(d.join("control/src")).unwrap();
            let g = |a: &[&str]| crate::project::git(&d, a).unwrap();
            g(&["init", "-q", "-b", "main"]);
            let quoted = |names: &[&str]| names.iter().map(|n| format!("\"{n}\"")).collect::<Vec<_>>().join(", ");
            let write = |tools: &[&str], workflows: &[&str]| {
                std::fs::write(d.join("control/src/builtin.rs"), format!("pub const BUILTIN_TOOLS: &[&str] = &[{}];\n", quoted(tools))).unwrap();
                std::fs::write(d.join("control/src/project.rs"), format!("pub const BUILTIN_WORKFLOWS: &[&str] = &[{}];\n", quoted(workflows))).unwrap();
            };
            write(base_tools, base_workflows);
            g(&["add", "-A"]);
            g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "base"]);
            let base = g(&["rev-parse", "HEAD"]);
            write(tools, workflows);
            if !g(&["status", "--porcelain"]).is_empty() {
                g(&["add", "-A"]);
                g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "control"]);
            }
            base
        }

        #[test]
        fn a_declaration_naming_an_unknown_built_in_lands_only_with_the_control_change_that_defines_it() {
            let added = "\n[workflows.release]\ndefinition = \"builtin.release-check\"\n\n[[verifications]]\nid = \"x-check\"\ntool = \"builtin.not-there\"\nrepo = \"*\"\n";
            let (ws, d, commit, tree) = declaration_workspace("land-declaration", added);
            let names = declaration_names_added(&d, "main", &commit).unwrap();
            assert_eq!(names, vec!["builtin.not-there".to_owned(), "builtin.release-check".to_owned()], "only the names this change adds");
            let s = declaration_store(&ws, "t-decl", &["knowledge"]);
            let e = precheck(&s, &q("t-decl", &tree, "run-1", &Value::Null, &[]), &d, "main", &commit).err().unwrap().to_string();
            assert!(e.contains("this declaration names builtin.not-there, which this control plane does not know; land the control change first or in the same task"), "{e}");
            assert!(e.contains("this declaration names builtin.release-check, which this control plane does not know"), "every unknown name is named: {e}");
            assert!(!e.contains("land refused"), "the declaration refusal is its own sentence: {e}");

            let base = control_worktree(&ws, "t-decl", &["builtin.no-secrets"], &["builtin.quickdev"], &["builtin.no-secrets", "builtin.not-there"], &["builtin.quickdev", "builtin.release-check"]);
            let e = precheck(&s, &q("t-decl", &tree, "run-1", &Value::Null, &[]), &d, "main", &commit).err().unwrap().to_string();
            assert!(e.contains("does not know"), "a control change in a worktree the task does not list does not count: {e}");
            s.set_worktrees("t-decl", &[json!({"repo": "knowledge", "branch": "main", "base_commit": "b", "commit": null}), json!({"repo": "sandbar", "branch": "main", "base_commit": base, "commit": null})]).unwrap();
            assert_eq!(precheck(&s, &q("t-decl", &tree, "run-1", &Value::Null, &[]), &d, "main", &commit).unwrap(), LandingDecision::Checked(Checked { fingerprints: Vec::new(), measured: tree.clone() }), "the same change lands with the control diff that defines it");
            let (ws2, d2, commit2, tree2) = declaration_workspace("land-declaration-known", "\n[workflows.merge]\ndefinition = \"builtin.merge\"\napprove = \"landing\"\n");
            let s2 = declaration_store(&ws2, "t-known", &["knowledge"]);
            assert!(precheck(&s2, &q("t-known", &tree2, "run-1", &Value::Null, &[]), &d2, "main", &commit2).is_ok(), "a name the running binary knows needs no control change");
            let _ = std::fs::remove_dir_all(&ws);
            let _ = std::fs::remove_dir_all(&ws2);
        }

        #[test]
        fn a_name_already_in_the_control_base_is_not_defined_by_this_task() {
            let added = "\n[[verifications]]\nid = \"x-check\"\ntool = \"builtin.not-there\"\nrepo = \"*\"\n";
            let (ws, d, commit, tree) = declaration_workspace("land-declaration-base-has-name", added);
            let base = control_worktree(&ws, "t-base", &["builtin.no-secrets", "builtin.not-there"], &["builtin.quickdev"], &["builtin.no-secrets", "builtin.not-there"], &["builtin.quickdev"]);
            let s = declaration_store(&ws, "t-base", &["knowledge"]);
            s.set_worktrees("t-base", &[json!({"repo": "knowledge", "branch": "main", "base_commit": "b", "commit": null}), json!({"repo": "sandbar", "branch": "main", "base_commit": base, "commit": null})]).unwrap();
            let e = precheck(&s, &q("t-base", &tree, "run-1", &Value::Null, &[]), &d, "main", &commit).err().unwrap().to_string();
            assert!(e.contains("this declaration names builtin.not-there, which this control plane does not know; land the control change first or in the same task"), "the base's copy is not this task's diff: {e}");
            let _ = std::fs::remove_dir_all(&ws);
        }

        #[test]
        fn a_landing_that_names_the_commit_its_checks_were_earned_on_reads_them_from_its_tree_only_behind_its_own_rebases() {
            let (d, head, head_tree) = repo();
            let g = |a: &[&str]| crate::project::git(&d, a).unwrap();
            let parent = g(&["rev-parse", &format!("{head}^")]);
            let parent_tree = g(&["rev-parse", &format!("{parent}^{{tree}}")]);
            g(&["branch", "develop", &parent]);
            g(&["branch", "bot/nightwatch", &parent]);
            let s = store();
            task(&s, "t-earned");
            verify_row(&s, "t-earned", "tests", "green", &parent_tree, "fp-same-image", "run-1");
            let items = vec!["tests".to_owned()];
            let earned_receipt = fabricated("t-earned", &parent_tree);
            let mut earned = q("t-earned", &head_tree, "run-1", &earned_receipt, &items);
            earned.earned_on = Some(parent.as_str());
            let e = precheck(&s, &earned, &d, "develop", &head).err().unwrap().to_string();
            assert!(e.contains(&format!("the checks earned on {parent} stand only for a landing on a bot's own branch, not on develop")), "{e}");
            let e = precheck(&s, &earned, &d, "bot/nightwatch", &head).err().unwrap().to_string();
            assert!(e.contains(&format!("no rebase of this task carries {parent}, the commit the checks were earned on, to {head}")), "nothing carried the checked commit to the one to land: {e}");
            let rebase = s.start_activity("t-earned", "rebase", Some(1)).unwrap();
            s.finish_activity(rebase, 0.1, "rebased", None, None).unwrap();
            s.set_activity_result(rebase, &json!({"repo": "app", "branch": "bot/nightwatch", "old_commit": parent, "new_commit": head, "onto": parent, "checks_stand": true})).unwrap();
            match precheck(&s, &earned, &d, "bot/nightwatch", &head).unwrap() {
                LandingDecision::Checked(c) => assert_eq!((c.measured.as_str(), c.fingerprints.clone()), (parent_tree.as_str(), vec!["fp-same-image".to_owned()])),
                other => panic!("the rebased commit lands on the checks earned before the rebase: {other:?}"),
            }
            let own = q("t-earned", &parent_tree, "run-1", &earned_receipt, &items);
            assert_eq!(precheck(&s, &own, &d, "bot/nightwatch", &head).unwrap(), LandingDecision::Checked(Checked { fingerprints: vec!["fp-same-image".to_owned()], measured: parent_tree.clone() }), "with no earned commit named, the tree the landing names is the tree it reads, and no rebase is asked for");
            let rebased_receipt = fabricated("t-earned", &head_tree);
            let mut stale_receipt = q("t-earned", &head_tree, "run-1", &rebased_receipt, &items);
            stale_receipt.earned_on = Some(parent.as_str());
            let e = precheck(&s, &stale_receipt, &d, "bot/nightwatch", &head).err().unwrap().to_string();
            assert!(e.contains(&format!("receipt tree {head_tree} is not the tree the checks were earned on ({})", short_of(&parent_tree))), "the receipt must name the earned tree: {e}");
            s.set_activity_result(rebase, &json!({"repo": "app", "branch": "bot/nightwatch", "old_commit": parent, "new_commit": head, "onto": parent, "round_commit": parent, "worktree_commit": head, "checks_stand": true})).unwrap();
            let e = precheck(&s, &earned, &d, "bot/nightwatch", &head).err().unwrap().to_string();
            assert!(e.contains(&format!("the rebase that carried {parent} landed the worktree's commit {head} with the round's {parent}, so the checks earned on {parent} do not stand for {head}")), "a rebase that took the bot's own commit does not carry the checks: {e}");
            let _ = std::fs::remove_dir_all(&d);
        }

        fn short_of(s: &str) -> String {
            s.get(..12.min(s.len())).unwrap_or(s).to_owned()
        }
