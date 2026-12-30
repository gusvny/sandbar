        use super::*;

        fn g(dir: &Path, a: &[&str]) -> String {
            crate::project::git(dir, a).unwrap()
        }

        fn repo_with_a_change_off_branch() -> (PathBuf, String, String, String) {
            let d = crate::test_dir("unverified-land");
            std::fs::create_dir_all(&d).unwrap();
            g(&d, &["init", "-q", "-b", "main"]);
            std::fs::write(d.join("f"), "one").unwrap();
            g(&d, &["add", "-A"]);
            g(&d, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "base"]);
            let base = g(&d, &["rev-parse", "HEAD"]);
            g(&d, &["checkout", "-q", "--detach"]);
            std::fs::write(d.join("f"), "two").unwrap();
            g(&d, &["add", "-A"]);
            g(&d, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "task"]);
            let commit = g(&d, &["rev-parse", "HEAD"]);
            let tree = g(&d, &["rev-parse", "HEAD^{tree}"]);
            (d, base, commit, tree)
        }

        fn summary() -> BTreeMap<String, String> {
            BTreeMap::from([
                ("What".to_owned(), "Change the gateway".to_owned()),
                ("Why".to_owned(), "It is the task".to_owned()),
                ("Evidence".to_owned(), crate::history::NO_VERIFICATION_NOTE.to_owned()),
                ("Rulings".to_owned(), "none".to_owned()),
                ("Leftovers".to_owned(), "none".to_owned()),
            ])
        }

        #[test]
        fn an_unverified_repository_lands_and_its_commit_says_why_it_needed_no_gate() {
            let (d, base, commit, tree) = repo_with_a_change_off_branch();
            let landed = land_without_verification(&d, "main", &commit, "t1", &summary()).unwrap();
            assert_eq!(g(&d, &["rev-parse", "refs/heads/main"]), landed);
            assert_ne!(landed, base);
            assert_eq!(g(&d, &["rev-parse", &format!("{landed}^{{tree}}")]), tree, "the land rewrites the message only");
            let log = g(&d, &["log", "-1", "--format=%B"]);
            assert!(log.contains(&format!("Evidence: {}", crate::history::NO_VERIFICATION_NOTE)), "{log}");
            assert!(log.contains("What: Change the gateway"), "{log}");
        }

        #[test]
        fn landing_keeps_the_tree_parent_and_author_and_writes_the_five_columns_in_order() {
            let (d, base, commit, tree) = repo_with_a_change_off_branch();
            let landed = land_commit(&d, "main", &commit, "t2", &summary()).unwrap();
            assert!(!landed.already);
            assert_eq!(landed.previous_tip, base);
            assert_ne!(landed.commit, commit, "amending the message rewrites the sha");
            assert_eq!(g(&d, &["rev-parse", "refs/heads/main"]), landed.commit);
            assert_eq!(g(&d, &["rev-parse", &format!("{}^{{tree}}", landed.commit)]), tree, "the tree is unchanged");
            assert_eq!(g(&d, &["rev-parse", &format!("{}^", landed.commit)]), base, "the parent is unchanged");
            assert_eq!(g(&d, &["log", "-1", "--format=%an", &landed.commit]), "t", "the author is kept");
            assert_eq!(g(&d, &["log", "-1", "--format=%cn", &landed.commit]), "sandbar-control");
            assert_eq!(g(&d, &["rev-parse", "HEAD"]), landed.commit, "a detached HEAD follows the amended commit");
            let log = g(&d, &["log", "-1", "--format=%B", &landed.commit]);
            let order: Vec<usize> = ["What:", "Why:", "Evidence:", "Rulings:", "Leftovers:"].iter().map(|c| log.find(c).unwrap()).collect();
            assert!(order.windows(2).all(|w| w[0] < w[1]), "the columns keep their fixed order: {log}");
            assert!(log.contains("What: Change the gateway") && log.contains("Why: It is the task"), "{log}");
            let _ = std::fs::remove_dir_all(d);
        }

        #[test]
        fn an_already_landed_branch_is_reported_and_moves_nothing() {
            let (d, _base, _commit, _tree) = repo_with_a_change_off_branch();
            g(&d, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "--amend", "-qm", "ticket t3: task"]);
            let commit = g(&d, &["rev-parse", "HEAD"]);
            let first = land_commit(&d, "main", &commit, "t3", &summary()).unwrap();
            let again = land_commit(&d, "main", &commit, "t3", &summary()).unwrap();
            assert!(again.already, "the amended copy on the branch is this task's landing");
            assert_eq!(again.commit, first.commit);
            assert_eq!(again.previous_tip, first.commit);
            assert_eq!(g(&d, &["rev-parse", "refs/heads/main"]), first.commit, "nothing moved");
            let _ = std::fs::remove_dir_all(d);
        }

        #[test]
        fn a_non_fast_forward_is_the_typed_stale_base_outcome_in_the_fault_suite_words() {
            let (d, base, commit, _tree) = repo_with_a_change_off_branch();
            g(&d, &["checkout", "-q", "main"]);
            std::fs::write(d.join("g"), "main moved").unwrap();
            g(&d, &["add", "-A"]);
            g(&d, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "main moved"]);
            let tip = g(&d, &["rev-parse", "main"]);
            assert_ne!(tip, base);
            g(&d, &["checkout", "-q", "--detach", &commit]);
            let problem = land_commit(&d, "main", &commit, "t4", &summary()).unwrap_err();
            let reason = match problem {
                LandProblem::StaleBase(r) => r,
                LandProblem::Refused(r) => panic!("a base that moved is the typed stale outcome, not a refusal: {r}"),
                LandProblem::Infrastructure(e) => panic!("a non-fast-forward is not infrastructure: {e}"),
            };
            assert!(reason.contains(&format!("is not a descendant of main tip {tip}")), "{reason}");
            assert!(reason.contains("landing would not be a fast-forward"), "{reason}");
            assert_eq!(g(&d, &["rev-parse", "main"]), tip, "the branch did not move");
            let _ = std::fs::remove_dir_all(d);
        }

        #[test]
        fn a_compare_and_swap_on_a_stale_tip_refuses_and_leaves_the_branch() {
            let (d, base, commit, _tree) = repo_with_a_change_off_branch();
            g(&d, &["update-ref", "refs/heads/main", &commit, &base]);
            let problem = compare_and_swap(&d, "main", &base, &base, "t5").unwrap_err();
            let reason = match problem {
                LandProblem::Refused(r) => r,
                LandProblem::Infrastructure(e) => panic!("a CAS failure is a refusal: {e}"),
                other => panic!("a CAS failure is a refusal: {other:?}"),
            };
            assert!(reason.contains("branch tip changed while landing"), "{reason}");
            assert_eq!(g(&d, &["rev-parse", "main"]), commit, "the stale compare-and-swap moved nothing");
            let _ = std::fs::remove_dir_all(d);
        }

        #[test]
        fn a_dirty_workspace_is_refused_by_name() {
            let (d, _base, commit, _tree) = repo_with_a_change_off_branch();
            std::fs::write(d.join("dirty"), "not committed").unwrap();
            let problem = land_commit(&d, "main", &commit, "t6", &summary()).unwrap_err();
            let reason = match problem {
                LandProblem::Refused(r) => r,
                LandProblem::Infrastructure(e) => panic!("a dirty workspace is a refusal: {e}"),
                other => panic!("a dirty workspace is a refusal: {other:?}"),
            };
            assert!(reason.contains("workspace is not clean"), "{reason}");
            let _ = std::fs::remove_dir_all(d);
        }
