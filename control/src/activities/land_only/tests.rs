        use super::*;

        fn repo() -> PathBuf {
            let d = crate::test_dir("land-only");
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            let g = |a: &[&str]| crate::project::git(&d, a).unwrap();
            g(&["init", "-q", "-b", "main"]);
            std::fs::write(d.join("calc.py"), "def add(a, b):\n    return a + b\n").unwrap();
            g(&["add", "-A"]);
            g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "init"]);
            d
        }

        #[test]
        fn a_clean_checkout_is_skipped_as_nothing_to_land() {
            let d = repo();
            match examine(&d, "main").unwrap() {
                Examination::Skip { reason } => assert!(reason.starts_with("nothing to land"), "{reason}"),
                _ => panic!("a clean checkout has nothing to land"),
            }
            let (state, reason) = close_decision(&[], &[("app".into(), "nothing to land: the checkout is clean".into())]);
            assert_eq!(state, "canceled");
            assert!(reason.unwrap().starts_with("nothing to land (app: nothing to land"));
        }

        #[test]
        fn a_checkout_on_another_branch_is_skipped_with_the_reason() {
            let d = repo();
            std::fs::write(d.join("calc.py"), "edited").unwrap();
            crate::project::git(&d, &["checkout", "-q", "-b", "dev"]).unwrap();
            match examine(&d, "main").unwrap() {
                Examination::Skip { reason } => assert!(reason.contains(r#"on branch "dev""#) && reason.contains(r#"landing branch "main""#), "{reason}"),
                _ => panic!("nothing must be committed on another branch"),
            }
            assert_eq!(std::fs::read_to_string(d.join("calc.py")).unwrap(), "edited", "the edit stays uncommitted");
        }

        #[test]
        fn a_checkout_mid_rebase_is_skipped() {
            let d = repo();
            std::fs::create_dir_all(d.join(".git/rebase-merge")).unwrap();
            match examine(&d, "main").unwrap() {
                Examination::Skip { reason } => assert!(reason.contains("mid-rebase"), "{reason}"),
                _ => panic!("a mid-rebase checkout is never committed to"),
            }
        }

        #[test]
        fn a_stale_shape_from_a_landing_is_refreshed_not_committed() {
            let d = repo();
            let g = |a: &[&str]| crate::project::git(&d, a).unwrap();
            let base = g(&["rev-parse", "HEAD"]);
            std::fs::write(d.join("calc.py"), "def add(a, b):\n    return a + b  # landed\n").unwrap();
            g(&["add", "-A"]);
            g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "landed"]);
            let landed = g(&["rev-parse", "HEAD"]);
            g(&["read-tree", "-u", "--reset", &base]);
            assert!(g(&["status", "--porcelain"]).starts_with("M  calc.py"), "precondition: the stale shape");
            match examine(&d, "main").unwrap() {
                Examination::Skip { reason } => assert_eq!(reason, "checkout refreshed to HEAD; nothing to land"),
                _ => panic!("the stale shape must not be committed as a reversal"),
            }
            assert_eq!(g(&["rev-parse", "HEAD"]), landed, "HEAD is unchanged");
            assert_eq!(g(&["status", "--porcelain"]), "", "the checkout is clean after the repair");
            assert_eq!(std::fs::read_to_string(d.join("calc.py")).unwrap(), "def add(a, b):\n    return a + b  # landed\n");
            let (state, reason) = close_decision(&[], &[("app".into(), "checkout refreshed to HEAD; nothing to land".into())]);
            assert_eq!(state, "canceled", "a refreshed checkout has nothing to land");
            assert!(reason.unwrap().contains("checkout refreshed to HEAD; nothing to land"));
        }

        #[test]
        fn a_stale_shape_beside_the_person_s_untracked_file_is_refreshed_and_the_file_still_lands() {
            let d = repo();
            let g = |a: &[&str]| crate::project::git(&d, a).unwrap();
            let base = g(&["rev-parse", "HEAD"]);
            std::fs::write(d.join("calc.py"), "def add(a, b):\n    return a + b  # landed\n").unwrap();
            g(&["add", "-A"]);
            g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "landed"]);
            let landed = g(&["rev-parse", "HEAD"]);
            g(&["read-tree", "-u", "--reset", &base]);
            std::fs::write(d.join("notes.md"), "a note the session wrote\n").unwrap();
            assert_eq!(g(&["status", "--porcelain"]), "M  calc.py\n?? notes.md", "precondition: the stale index beside the person's file");
            match examine(&d, "main").unwrap() {
                Examination::Dirty { head } => assert_eq!(head, landed, "the stale reversion is gone; the note is what is left to land"),
                Examination::Skip { reason } => panic!("a note beside a refreshed checkout is still something to land: {reason}"),
            }
            assert_eq!(g(&["status", "--porcelain"]), "?? notes.md", "the repair left the note where it was: {}", g(&["status", "--porcelain"]));
            let commit = commit_all(&d, "What: the session's note").unwrap();
            assert_eq!(g(&["show", "--name-only", "--format=", &commit]), "notes.md", "only the person's file is committed");
            assert_eq!(std::fs::read_to_string(d.join("calc.py")).unwrap(), "def add(a, b):\n    return a + b  # landed\n", "the branch's own work is not undone");
        }

        fn stale_landing_repo(tag: &str) -> (PathBuf, String, String) {
            let d = crate::test_dir(tag);
            std::fs::create_dir_all(&d).unwrap();
            let g = |a: &[&str]| crate::project::git(&d, a).unwrap();
            g(&["init", "-q", "-b", "main"]);
            std::fs::write(d.join("f"), "one\n").unwrap();
            g(&["add", "-A"]);
            g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
            let base = g(&["rev-parse", "HEAD"]);
            std::fs::write(d.join("new.py"), "the landing's new.py\n").unwrap();
            g(&["add", "-A"]);
            g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "landed"]);
            let landed = g(&["rev-parse", "HEAD"]);
            g(&["read-tree", "-u", "--reset", &base]);
            assert!(g(&["status", "--porcelain"]).starts_with("D  new.py"), "precondition: the landing moved HEAD and left the index and working tree at its previous tip");
            (d, landed, base)
        }

        #[test]
        fn a_stale_checkout_with_a_person_s_edit_is_not_committed_as_a_reversal() {
            let (d, landed, _) = stale_landing_repo("land-only-stale-edit");
            let g = |a: &[&str]| crate::project::git(&d, a).unwrap();
            std::fs::write(d.join("f"), "the person's edit\n").unwrap();
            assert_eq!(g(&["status", "--porcelain"]), "M f\nD  new.py", "precondition: the person's edit on the stale index");
            match examine(&d, "main").unwrap() {
                Examination::Skip { reason } => {
                    assert!(reason.contains("behind its branch") && reason.contains("uncommitted work"), "{reason}");
                    assert!(reason.contains("main checkout NOT refreshed") && reason.contains("landing(s) behind"), "{reason}");
                    assert!(reason.contains("nothing was committed"), "{reason}");
                    assert!(!reason.contains("reset --hard"), "the remedy must not be the command that throws the person's work away: {reason}");
                }
                Examination::Dirty { .. } => panic!("a checkout behind its branch must not be committed as a reversal"),
            }
            assert_eq!(g(&["rev-parse", "HEAD"]), landed, "nothing was committed");
            assert_eq!(std::fs::read_to_string(d.join("f")).unwrap(), "the person's edit\n", "the person's edit is untouched");
            let _ = std::fs::remove_dir_all(d);
        }

        #[test]
        fn a_stale_checkout_is_not_refreshed_over_an_untracked_file_the_branch_now_tracks() {
            let (d, landed, _) = stale_landing_repo("land-only-stale-collision");
            let g = |a: &[&str]| crate::project::git(&d, a).unwrap();
            std::fs::write(d.join("new.py"), "the person's own new.py\n").unwrap();
            assert_eq!(g(&["status", "--porcelain"]), "D  new.py\n?? new.py", "precondition: the person's untracked new.py where the branch tracks one");
            match examine(&d, "main").unwrap() {
                Examination::Skip { reason } => {
                    assert!(reason.contains("now tracks a path: new.py") && reason.contains("nothing was committed"), "{reason}");
                    assert!(!reason.contains("reset --hard"), "the remedy must not be the command that writes over the person's file: {reason}");
                }
                Examination::Dirty { .. } => panic!("the refresh would overwrite the person's file, so nothing is landed"),
            }
            assert_eq!(std::fs::read_to_string(d.join("new.py")).unwrap(), "the person's own new.py\n", "the person's file is not overwritten by the landed one");
            assert_eq!(g(&["rev-parse", "HEAD"]), landed, "nothing moved");
            let _ = std::fs::remove_dir_all(d);
        }

        #[test]
        fn a_stale_shape_after_a_rebase_uses_head_s_first_parent() {
            let d = repo();
            let g = |a: &[&str]| crate::project::git(&d, a).unwrap();
            let base = g(&["rev-parse", "HEAD"]);
            std::fs::write(d.join("calc.py"), "def add(a, b):\n    return a + b  # tip\n").unwrap();
            g(&["add", "-A"]);
            g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "tip"]);
            let parent = g(&["rev-parse", "HEAD"]);
            std::fs::write(d.join("calc.py"), "def add(a, b):\n    return a + b  # landed\n").unwrap();
            g(&["add", "-A"]);
            g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "landed"]);
            let landed = g(&["rev-parse", "HEAD"]);
            g(&["read-tree", "-u", "--reset", &parent]);
            assert_ne!(parent, base);
            assert!(crate::project::git(&d, &["diff", "--quiet", &base, "--"]).is_err(), "the checkout is not at the original base");
            match examine(&d, "main").unwrap() {
                Examination::Skip { reason } => assert_eq!(reason, "checkout refreshed to HEAD; nothing to land"),
                _ => panic!("the stale shape must not be committed as a reversal"),
            }
            assert_eq!(g(&["rev-parse", "HEAD"]), landed);
            assert_eq!(g(&["status", "--porcelain"]), "");
            assert_eq!(std::fs::read_to_string(d.join("calc.py")).unwrap(), "def add(a, b):\n    return a + b  # landed\n");
        }

        #[test]
        fn a_stale_shape_after_a_two_commit_landing_uses_the_previous_tip_not_the_parent() {
            let d = repo();
            let g = |dir: &Path, a: &[&str]| crate::project::git(dir, a).unwrap();
            let base = g(&d, &["rev-parse", "HEAD"]);
            let wt = crate::test_dir("land-only-two-commits-wt");
            g(&d, &["worktree", "add", "--detach", "-q", &wt.to_string_lossy(), &base]);
            std::fs::write(wt.join("calc.py"), "def add(a, b):\n    return a + b  # first\n").unwrap();
            g(&wt, &["add", "-A"]);
            g(&wt, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "first"]);
            let first = g(&wt, &["rev-parse", "HEAD"]);
            std::fs::write(wt.join("calc.py"), "def add(a, b):\n    return a + b  # landed\n").unwrap();
            g(&wt, &["add", "-A"]);
            g(&wt, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "landed"]);
            let landed = g(&wt, &["rev-parse", "HEAD"]);
            g(&d, &["update-ref", "refs/heads/main", &landed, &base]);
            assert_eq!(first_parent(&d, &landed).as_deref(), Some(first.as_str()));
            assert_ne!(first, base);
            assert!(crate::project::git(&d, &["diff", "--cached", "--quiet", &first, "--"]).is_err(), "the first parent is not the stale tree");
            assert!(crate::project::git(&d, &["diff", "--cached", "--quiet", &base, "--"]).is_ok(), "the previous tip is the stale tree");
            match examine(&d, "main").unwrap() {
                Examination::Skip { reason } => assert_eq!(reason, "checkout refreshed to HEAD; nothing to land"),
                _ => panic!("the stale shape must not be committed as a reversal"),
            }
            assert_eq!(g(&d, &["rev-parse", "HEAD"]), landed);
            assert_eq!(g(&d, &["status", "--porcelain"]), "");
            assert_eq!(std::fs::read_to_string(d.join("calc.py")).unwrap(), "def add(a, b):\n    return a + b  # landed\n");
            let _ = std::fs::remove_dir_all(&wt);
            let _ = std::fs::remove_dir_all(d);
        }

        #[test]
        fn an_ordinary_edit_on_a_branch_with_history_is_still_committed() {
            let d = repo();
            let g = |a: &[&str]| crate::project::git(&d, a).unwrap();
            std::fs::write(d.join("calc.py"), "def add(a, b):\n    return a + b  # tip\n").unwrap();
            g(&["add", "-A"]);
            g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "tip"]);
            std::fs::write(d.join("calc.py"), "def add(a, b):\n    return a + b  # mine\n").unwrap();
            let Examination::Dirty { .. } = examine(&d, "main").unwrap() else { panic!("a genuine edit is a change to land") };
            assert!(g(&["status", "--porcelain"]).starts_with("M calc.py"), "the edit is still uncommitted");
        }

        #[test]
        fn uncommitted_changes_are_committed_as_sandbar_agent_with_the_five_columns() {
            let d = repo();
            std::fs::write(d.join("calc.py"), "def add(a, b):\n    \"\"\"Sum.\"\"\"\n    return a + b\n").unwrap();
            std::fs::write(d.join("new.txt"), "untracked").unwrap();
            std::fs::write(d.join(".gitignore"), "ignored.txt\n").unwrap();
            std::fs::write(d.join("ignored.txt"), "never\n").unwrap();
            let Examination::Dirty { head } = examine(&d, "main").unwrap() else { panic!("dirty") };
            let sha = commit_all(&d, &crate::history::land_only_body("Fix docstring", "Make it clear.")).unwrap();
            assert_ne!(sha, head);
            assert_eq!(crate::project::git(&d, &["status", "--porcelain"]).unwrap(), "", "clean after");
            let log = crate::project::git(&d, &["log", "-1", "--format=%an <%ae>%n%B"]).unwrap();
            assert!(log.starts_with("sandbar-agent <sandbar-agent@localhost>\nWhat: Fix docstring\nWhy: Make it clear.\nEvidence: landed from a session without checks\nRulings: none\nLeftovers: none"), "{log}");
            assert!(!crate::project::git(&d, &["show", "--name-only", "--format=", "HEAD"]).unwrap().contains("ignored.txt"), "ignored files are not committed");
            assert_eq!(crate::project::git(&d, &["rev-parse", "HEAD~1"]).unwrap(), head, "base_commit is HEAD before");
            let (state, _) = close_decision(&["app".into()], &[("lib".into(), "checkout is on branch \"dev\"".into())]);
            assert_eq!(state, "completed", "one landed repository is enough");
        }

        fn scratch(tag: &str) -> PathBuf {
            let s = crate::test_dir(tag);
            let _ = std::fs::remove_dir_all(&s);
            std::fs::create_dir_all(&s).unwrap();
            s
        }

        fn init_checkout(tag: &str) -> PathBuf {
            let d = crate::test_dir(tag);
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            let g = |a: &[&str]| crate::project::git(&d, a).unwrap();
            g(&["init", "-q", "-b", "main"]);
            std::fs::write(d.join("calc.py"), "def add(a, b):\n    return a + b\n").unwrap();
            std::fs::write(d.join("old.txt"), "to be deleted\n").unwrap();
            std::fs::write(d.join("bin.dat"), b"\x00\x01\x02\x03").unwrap();
            std::fs::write(d.join(".gitignore"), "ignored.txt\n").unwrap();
            g(&["add", "-A"]);
            g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "init"]);
            d
        }

        fn dirty_with_every_kind_of_change(d: &Path) {
            std::fs::write(d.join("calc.py"), "def add(a, b):\n    \"\"\"Sum.\"\"\"\n    return a + b  # the bot's hand edit\n").unwrap();
            std::fs::create_dir_all(d.join("docs")).unwrap();
            std::fs::write(d.join("docs/guide.md"), "new\n").unwrap();
            std::fs::write(d.join("bin.dat"), b"\x00\x01\x02\xff\xfe").unwrap();
            std::fs::remove_file(d.join("old.txt")).unwrap();
            std::fs::write(d.join("ignored.txt"), "never\n").unwrap();
        }

        fn blob_of(d: &Path, spec: &str) -> String {
            crate::project::git(d, &["rev-parse", spec]).unwrap()
        }

        #[test]
        fn a_bot_s_landing_commits_the_dirty_checkout_onto_a_new_bot_branch_and_main_stays_where_it_was() {
            let d = init_checkout("land-only-onto-new");
            let g = |a: &[&str]| crate::project::git(&d, a).unwrap();
            let main = g(&["rev-parse", "HEAD"]);
            dirty_with_every_kind_of_change(&d);
            let status = g(&["status", "--porcelain"]);
            assert!(status.contains(" M calc.py") && status.contains(" D old.txt") && status.contains("?? docs/") && !status.contains("ignored.txt"), "precondition: {status}");
            let OntoBranch::Landed { commit, onto, note } = commit_onto_branch(&d, "bot/nightwatch", "main", &crate::history::land_only_body("Fix the docstring", "Make it clear."), &scratch("land-only-onto-new-scratch")).unwrap() else { panic!("the edit lands on the bot's branch") };
            assert_eq!(note, None);
            assert_eq!(onto, main, "the branch did not exist: it starts at the declared branch's tip");
            assert_eq!(g(&["rev-parse", "refs/heads/bot/nightwatch"]), commit);
            assert_eq!(g(&["rev-parse", "refs/heads/bot/nightwatch~1"]), main, "the landed commit's parent is the declared tip");
            assert_eq!(g(&["rev-parse", "refs/heads/main"]), main, "main does not move");
            assert_eq!(g(&["rev-parse", "HEAD"]), main, "the checkout's HEAD does not move");
            assert_eq!(g(&["symbolic-ref", "--short", "HEAD"]), "main", "the checkout stays on its branch");
            let files = g(&["show", "--name-status", "--format=", &commit]);
            assert!(files.contains("M\tcalc.py") && files.contains("D\told.txt") && files.contains("A\tdocs/guide.md") && files.contains("M\tbin.dat"), "every change is in the commit: {files}");
            assert!(!files.contains("ignored.txt"), "ignored files are not committed: {files}");
            assert_eq!(g(&["show", &format!("{commit}:docs/guide.md")]), "new");
            let bin = scratch("land-only-onto-new-bin");
            std::fs::write(bin.join("expected"), b"\x00\x01\x02\xff\xfe").unwrap();
            assert_eq!(blob_of(&d, &format!("{commit}:bin.dat")), g(&["hash-object", &bin.join("expected").to_string_lossy()]), "a binary change survives the patch");
            let log = g(&["log", "-1", "--format=%an <%ae>%n%B", &commit]);
            assert!(log.starts_with("sandbar-agent <sandbar-agent@localhost>\nWhat: Fix the docstring\nWhy: Make it clear.\nEvidence: landed from a session without checks\nRulings: none\nLeftovers: none"), "{log}");
            assert_eq!(g(&["status", "--porcelain"]), "", "the checkout is clean on its branch afterwards");
            assert_eq!(std::fs::read_to_string(d.join("calc.py")).unwrap(), "def add(a, b):\n    return a + b\n", "the edit now lives on bot/nightwatch only");
            assert!(!d.join("docs").exists(), "the added file and its empty directory leave the working tree");
            assert_eq!(std::fs::read_to_string(d.join("old.txt")).unwrap(), "to be deleted\n", "the deletion is undone in the checkout");
            assert_eq!(std::fs::read(d.join("bin.dat")).unwrap(), b"\x00\x01\x02\x03", "the binary edit is undone in the checkout");
            assert_eq!(std::fs::read_to_string(d.join("ignored.txt")).unwrap(), "never\n", "an ignored file is not the landing's to touch");
            assert!(!crate::test_dir("land-only-onto-new-scratch").join("land").exists(), "the scratch files are gone");
        }

        #[test]
        fn a_bot_s_landing_applies_onto_the_tip_its_branch_already_has_so_its_commits_survive() {
            let d = init_checkout("land-only-onto-tip");
            let g = |a: &[&str]| crate::project::git(&d, a).unwrap();
            let main = g(&["rev-parse", "HEAD"]);
            g(&["checkout", "-q", "-b", "bot/nightwatch"]);
            std::fs::write(d.join("bot.md"), "the bot's earlier work\n").unwrap();
            g(&["add", "bot.md"]);
            g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "earlier"]);
            let earlier = g(&["rev-parse", "HEAD"]);
            g(&["checkout", "-q", "main"]);
            dirty_with_every_kind_of_change(&d);
            let OntoBranch::Landed { commit, onto, note } = commit_onto_branch(&d, "bot/nightwatch", "main", "What: a doc line", &scratch("land-only-onto-tip-scratch")).unwrap() else { panic!("the edit lands") };
            assert_eq!((onto.as_str(), note), (earlier.as_str(), None), "the commit is built on the branch's own tip");
            assert_eq!(g(&["rev-parse", "refs/heads/bot/nightwatch"]), commit);
            assert_eq!(g(&["rev-parse", "bot/nightwatch~1"]), earlier, "the commit the branch already had is its parent, not dropped");
            assert_eq!(g(&["show", &format!("{commit}:bot.md")]), "the bot's earlier work", "the branch's own file survives");
            let log = g(&["log", "--format=%s", "bot/nightwatch"]);
            assert_eq!(log, "What: a doc line\nearlier\ninit", "the new commit sits on the earlier one: {log}");
            assert_eq!(g(&["rev-parse", "refs/heads/main"]), main, "main does not move");
            assert_eq!(g(&["status", "--porcelain"]), "", "the checkout is clean on main");
        }

        #[test]
        fn a_checkout_whose_changes_conflict_with_the_bot_branch_skips_and_nothing_is_committed() {
            let d = init_checkout("land-only-onto-conflict");
            let g = |a: &[&str]| crate::project::git(&d, a).unwrap();
            let main = g(&["rev-parse", "HEAD"]);
            g(&["checkout", "-q", "-b", "bot/nightwatch"]);
            std::fs::write(d.join("calc.py"), "def add(a, b):\n    return b + a  # the branch's own change\n").unwrap();
            g(&["add", "calc.py"]);
            g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "the branch's own change"]);
            let bot_tip = g(&["rev-parse", "HEAD"]);
            g(&["checkout", "-q", "main"]);
            dirty_with_every_kind_of_change(&d);
            let edit = std::fs::read_to_string(d.join("calc.py")).unwrap();
            let scratch = scratch("land-only-onto-conflict-scratch");
            match commit_onto_branch(&d, "bot/nightwatch", "main", "What: a doc line", &scratch).unwrap() {
                OntoBranch::Skip { reason } => {
                    assert!(reason.starts_with("the checkout's changes do not apply cleanly onto bot/nightwatch (its tip ") && reason.ends_with("nothing was committed"), "{reason}");
                    assert!(reason.contains("calc.py"), "git's own reason names the file: {reason}");
                }
                OntoBranch::Landed { .. } => panic!("a conflicting diff must not be committed"),
            }
            assert_eq!(g(&["rev-parse", "refs/heads/bot/nightwatch"]), bot_tip, "the bot branch does not move");
            assert_eq!(g(&["rev-parse", "refs/heads/main"]), main, "main does not move");
            assert_eq!(std::fs::read_to_string(d.join("calc.py")).unwrap(), edit, "the edit stays in the checkout, uncommitted");
            assert!(d.join("docs/guide.md").is_file() && !d.join("old.txt").exists(), "nothing was removed from or restored into the working tree");
            assert!(g(&["status", "--porcelain"]).contains(" M calc.py"));
            assert!(!scratch.join("land").exists(), "the scratch files are gone");
        }

        #[test]
        fn a_clean_checkout_handed_to_a_bot_s_landing_is_skipped_as_nothing_to_land() {
            let d = repo();
            let scratch = scratch("land-only-onto-clean-scratch");
            match commit_onto_branch(&d, "bot/nightwatch", "main", "What: nothing", &scratch).unwrap() {
                OntoBranch::Skip { reason } => assert_eq!(reason, "nothing to land: the checkout is clean"),
                OntoBranch::Landed { .. } => panic!("a clean checkout has nothing to land"),
            }
            assert!(crate::project::git(&d, &["rev-parse", "--verify", "--quiet", "refs/heads/bot/nightwatch"]).is_err(), "no branch is made for nothing");
            assert!(!scratch.join("land").exists());
        }

        #[test]
        fn a_staged_edit_and_an_unstaged_one_land_as_the_working_tree_has_them() {
            let d = init_checkout("land-only-onto-staged");
            let g = |a: &[&str]| crate::project::git(&d, a).unwrap();
            let main = g(&["rev-parse", "HEAD"]);
            std::fs::write(d.join("calc.py"), "staged version\n").unwrap();
            g(&["add", "calc.py"]);
            std::fs::write(d.join("calc.py"), "the working tree version\n").unwrap();
            let OntoBranch::Landed { commit, .. } = commit_onto_branch(&d, "bot/nightwatch", "main", "What: a doc line", &scratch("land-only-onto-staged-scratch")).unwrap() else { panic!("the edit lands") };
            assert_eq!(g(&["show", &format!("{commit}:calc.py")]), "the working tree version", "what a person's landing commits is the working tree, staged or not");
            assert_eq!(g(&["rev-parse", "refs/heads/main"]), main);
            assert_eq!(g(&["status", "--porcelain"]), "", "the checkout is clean");
            assert_eq!(std::fs::read_to_string(d.join("calc.py")).unwrap(), "def add(a, b):\n    return a + b\n");
        }

        #[test]
        fn a_checkout_on_the_landing_branch_itself_is_never_landed_from_another_branch() {
            let d = crate::test_dir("land-only-onto-own-branch");
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            let g = |a: &[&str]| crate::project::git(&d, a).unwrap();
            g(&["init", "-q", "-b", "bot/nightwatch"]);
            std::fs::write(d.join("f.txt"), "one\n").unwrap();
            g(&["add", "-A"]);
            g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "init"]);
            let head = g(&["rev-parse", "HEAD"]);
            std::fs::create_dir_all(d.join("docs")).unwrap();
            std::fs::write(d.join("docs/new.md"), "a hand edit\n").unwrap();
            let scratch = scratch("land-only-onto-own-branch-scratch");
            match commit_onto_branch(&d, "bot/nightwatch", "bot/nightwatch", "What: a doc line", &scratch).unwrap() {
                OntoBranch::Skip { reason } => assert!(reason.starts_with("the checkout is on bot/nightwatch itself: ") && reason.ends_with("; nothing was committed"), "{reason}"),
                OntoBranch::Landed { .. } => panic!("a checkout on the landing branch is not landed from another branch: its HEAD would move with the branch"),
            }
            assert_eq!(g(&["rev-parse", "HEAD"]), head, "nothing was committed");
            assert_eq!(g(&["rev-parse", "refs/heads/bot/nightwatch"]), head);
            assert_eq!(g(&["status", "--porcelain"]), "?? docs/", "the hand edit is exactly as it was");
            assert_eq!(std::fs::read_to_string(d.join("docs/new.md")).unwrap(), "a hand edit\n");
            assert!(!scratch.join("land").exists(), "not even a scratch index was made");
        }

        #[test]
        fn the_cleanup_after_a_landing_removes_the_added_files_only_when_the_branch_that_moved_is_not_the_checkout_s() {
            let d = init_checkout("land-only-cleanup-rule");
            let g = |a: &[&str]| crate::project::git(&d, a).unwrap();
            std::fs::create_dir_all(d.join("docs")).unwrap();
            std::fs::write(d.join("docs/guide.md"), "new\n").unwrap();
            clean_after_landing(&d, "bot/nightwatch", &["docs/guide.md".to_owned()]);
            assert!(!d.join("docs").exists(), "the checkout is on main and bot/nightwatch moved: the added file and its empty directory leave the working tree");

            g(&["checkout", "-q", "-b", "bot/nightwatch"]);
            std::fs::create_dir_all(d.join("docs")).unwrap();
            std::fs::write(d.join("docs/guide.md"), "new\n").unwrap();
            g(&["add", "docs/guide.md"]);
            g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "the landed edit"]);
            clean_after_landing(&d, "bot/nightwatch", &["docs/guide.md".to_owned()]);
            assert!(d.join("docs/guide.md").is_file(), "the checkout is on the branch that moved: its HEAD tracks the added file, which is no leftover to remove");
            assert_eq!(g(&["status", "--porcelain"]), "", "the checkout is clean, not left with a deletion");
            assert_eq!(g(&["ls-files"]), ".gitignore\nbin.dat\ncalc.py\ndocs/guide.md\nold.txt");
        }
