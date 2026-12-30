        use super::*;

        fn g(dir: &Path, a: &[&str]) -> String {
            crate::project::git(dir, a).unwrap()
        }

        fn commit(dir: &Path, msg: &str) {
            g(dir, &["add", "-A"]);
            g(dir, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", msg]);
        }

        fn fixture(tag: &str, task: &[(&str, &str)], main: &[(&str, &str)]) -> (PathBuf, PathBuf, String, String) {
            let d = crate::test_dir(tag);
            let main_dir = d.join("app");
            std::fs::create_dir_all(&main_dir).unwrap();
            g(&main_dir, &["init", "-q", "-b", "main"]);
            std::fs::write(main_dir.join("f"), "base\n").unwrap();
            commit(&main_dir, "base");
            let base = g(&main_dir, &["rev-parse", "HEAD"]);
            let wt = d.join("runs/t").join("app");
            std::fs::create_dir_all(wt.parent().unwrap()).unwrap();
            g(&main_dir, &["worktree", "add", "--detach", "-q", &wt.to_string_lossy(), &base]);
            for (p, text) in task {
                std::fs::write(wt.join(p), text).unwrap();
            }
            commit(&wt, "task");
            let approved = g(&wt, &["rev-parse", "HEAD"]);
            for (p, text) in main {
                std::fs::write(main_dir.join(p), text).unwrap();
            }
            if !main.is_empty() {
                commit(&main_dir, "main moved");
            }
            let tip = g(&main_dir, &["rev-parse", "HEAD"]);
            (main_dir, wt, approved, tip)
        }

        #[test]
        fn a_clean_rebase_puts_the_approved_commit_on_the_new_main_tip() {
            let (main, wt, approved, tip) = fixture("rebase-clean", &[("task.txt", "task\n")], &[("main.txt", "main\n")]);
            let r = sync(&wt, "main", &approved, None).unwrap();
            assert_eq!(r.outcome, "rebased", "{r:?}");
            assert_eq!(r.onto, tip);
            assert_eq!(r.old_commit, approved);
            let new = r.new_commit.clone().unwrap();
            assert_ne!(new, approved, "the rebase rewrites the commit");
            assert!(is_descendant(&wt, &tip, &new).unwrap(), "the rebased commit is a descendant of the moved tip");
            assert_eq!(g(&wt, &["rev-parse", "HEAD"]), new);
            assert_eq!(std::fs::read_to_string(wt.join("f")).unwrap(), "base\n");
            assert_eq!(std::fs::read_to_string(wt.join("task.txt")).unwrap(), "task\n");
            assert_eq!(std::fs::read_to_string(main.join("main.txt")).unwrap(), "main\n");
            assert_eq!(g(&wt, &["rev-parse", "HEAD^{tree}"]), r.tree.unwrap());
            let _ = std::fs::remove_dir_all(main.parent().unwrap());
        }

        #[test]
        fn a_conflict_aborts_the_rebase_and_restores_the_approved_commit_and_its_files() {
            let (main, wt, approved, _tip) = fixture("rebase-conflict", &[("f", "task\n")], &[("f", "main\n")]);
            let r = sync(&wt, "main", &approved, None).unwrap();
            assert_eq!(r.outcome, "conflict", "{r:?}");
            assert_eq!(r.conflicts, vec!["f".to_owned()]);
            assert!(r.reason.as_deref().unwrap_or("").contains("f"), "{r:?}");
            assert_eq!(g(&wt, &["rev-parse", "HEAD"]), approved, "the approved commit is restored");
            assert_eq!(std::fs::read_to_string(wt.join("f")).unwrap(), "task\n", "the approved tree is restored");
            assert!(crate::project::operation_in_progress(&wt).is_none(), "no rebase is left in progress");
            let _ = std::fs::remove_dir_all(main.parent().unwrap());
        }

        #[test]
        fn a_rebase_under_way_in_a_linked_worktree_is_seen_and_what_it_left_is_named() {
            let (main, wt, _approved, tip) = fixture("rebase-in-progress", &[("f", "task\n"), ("side", "side\n")], &[("f", "main\n")]);
            assert!(!in_progress(&wt).unwrap(), "quiet before");
            let out = Command::new("git").args(["-C", &wt.to_string_lossy(), "rebase", &tip]).output().unwrap();
            assert!(!out.status.success(), "the rebase stops on the conflict");
            assert!(in_progress(&wt).unwrap(), "mid-rebase");
            assert!(crate::project::operation_in_progress(&wt).is_none(), "the look a main checkout takes sees nothing here");
            assert_eq!(rebased_ref(&wt), None, "a detached rebase moves no branch");
            assert_eq!(Left::of(&wt).unwrap(), Left { unmerged: vec!["f".to_owned()], unstaged: Vec::new() });
            assert_eq!(Left::of(&wt).unwrap().said(), "unmerged paths left: f");
            std::fs::write(wt.join("f"), "resolved\n").unwrap();
            g(&wt, &["add", "f"]);
            std::fs::write(wt.join("side"), "not staged\n").unwrap();
            let left = Left::of(&wt).unwrap();
            assert!(left.unmerged.is_empty() && left.unstaged == ["side".to_owned()], "a change not staged is left too: git's continue refuses it with the same words: {left:?}");
            assert_eq!(left.said(), "changes not staged: side");
            assert!(!left.is_empty());
            assert!(Left::default().is_empty() && Left::default().said().is_empty());
            let _ = std::fs::remove_dir_all(main.parent().unwrap());
        }

        fn round_commit(wt: &Path, file: &str, text: &str, message: &str) -> String {
            std::fs::write(wt.join(file), text).unwrap();
            commit(wt, message);
            g(wt, &["rev-parse", "HEAD"])
        }

        #[test]
        fn a_resolution_round_that_committed_the_merged_tree_as_one_commit_is_committed_on_the_tip_it_resolved_against() {
            let (main, wt, approved, tip) = fixture("rebase-resolve-squash", &[("f", "task\n"), ("mine", "mine\n")], &[("f", "main\n"), ("theirs", "theirs\n")]);
            let seen = sync(&wt, "main", &approved, Some("t1")).unwrap();
            assert_eq!(seen.outcome, "conflict", "the landing's rebase conflicted: {seen:?}");
            std::fs::write(wt.join("theirs"), "theirs\n").unwrap();
            let round = round_commit(&wt, "f", "main and task, resolved\n", "ticket t1: resolved the landing conflict");
            assert_eq!(g(&wt, &["rev-list", "--count", &format!("{tip}..{round}")]), "2", "the round's commit sits on the approved one, not on the tip");
            assert!(!is_descendant(&wt, &tip, &round).unwrap(), "so the tip is not its ancestor");
            assert_eq!(sync(&wt, "main", &round, Some("t1")).unwrap().outcome, "conflict", "an ordinary rebase of that commit conflicts again");

            let r = resolve(&wt, "main", &round, &tip, Some("t1")).unwrap();
            assert_eq!(r.outcome, "rebased", "{r:?}");
            assert_eq!((r.old_commit.as_str(), r.onto.as_str()), (round.as_str(), tip.as_str()), "the row names the round's commit and the tip it was resolved against");
            let adopted = r.new_commit.clone().unwrap();
            let head = g(&wt, &["rev-parse", "HEAD"]);
            assert_eq!(adopted, head, "the worktree now sits on the committed tree");
            assert_eq!(g(&wt, &["rev-parse", &format!("{adopted}^")]), tip, "committed on the tip it was resolved against");
            assert_eq!(g(&wt, &["rev-parse", &format!("{adopted}^{{tree}}")]), g(&wt, &["rev-parse", &format!("{round}^{{tree}}")]), "the round's tree is what was committed");
            assert_eq!(r.tree.as_deref(), Some(g(&wt, &["rev-parse", &format!("{adopted}^{{tree}}")]).as_str()), "the tree the checks are keyed on");
            assert!(r.conflicts.is_empty(), "{r:?}");
            assert!(is_descendant(&wt, &tip, &adopted).unwrap(), "a landing would be a fast-forward");
            let added: Vec<String> = crate::project::git(&wt, &["diff", "--unified=0", &format!("{tip}..{adopted}")]).unwrap().lines().filter(|l| l.starts_with('+') && !l.starts_with("+++")).map(str::to_owned).collect();
            assert_eq!(added, vec!["+main and task, resolved".to_owned(), "+mine".to_owned()], "over the tip, the commit adds only the task's own lines: {added:?}");
            assert_eq!(g(&wt, &["log", "-1", "--format=%an <%ae>%n%cn <%ce>%n%s", &adopted]).lines().collect::<Vec<_>>(), vec!["t <t@x>", "sandbar-control <control@sandbar.invalid>", "ticket t1: resolved the landing conflict"], "the round's author and words, committed by the control plane");
            assert_eq!(g(&wt, &["status", "--porcelain"]), "", "nothing left behind");
            assert_eq!(g(&main, &["rev-parse", "refs/heads/main"]), tip, "the landing itself moves the branch, not this step");
            assert!(r.reason.as_deref().unwrap_or("").contains("was committed by the control plane on"), "{:?}", r.reason);

            let again = resolve(&wt, "main", &adopted, &tip, Some("t1")).unwrap();
            assert_eq!((again.outcome.as_str(), again.new_commit.as_deref()), ("up-to-date", None), "looked at again it is already on the tip's line: {again:?}");
            let _ = std::fs::remove_dir_all(main.parent().unwrap());
        }

        #[test]
        fn a_resolution_round_that_already_sits_on_the_tip_s_line_is_left_to_the_ordinary_rebase() {
            let (main, wt, approved, tip) = fixture("rebase-resolve-proper", &[("f", "task\n")], &[("f", "main\n"), ("theirs", "theirs\n")]);
            assert_eq!(sync(&wt, "main", &approved, Some("t1")).unwrap().outcome, "conflict");
            let out = Command::new("git").args(["-C", &wt.to_string_lossy(), "rebase", &tip]).output().unwrap();
            assert!(!out.status.success());
            std::fs::write(wt.join("f"), "main and task\n").unwrap();
            g(&wt, &["add", "f"]);
            let finished = finish(&wt).unwrap();
            let proper = finished.new_commit.clone().unwrap();
            assert!(is_descendant(&wt, &tip, &proper).unwrap());
            let later = round_commit(&wt, "after", "after\n", "ticket t1: one more change after resolving");
            let r = resolve(&wt, "main", &later, &tip, Some("t1")).unwrap();
            assert_eq!((r.outcome.as_str(), r.onto.as_str(), r.old_commit.as_str()), ("up-to-date", tip.as_str(), later.as_str()), "already on the line it resolved against: nothing is re-committed: {r:?}");
            assert_eq!(g(&wt, &["rev-parse", "HEAD"]), later, "the worktree is untouched");
            std::fs::write(main.join("more"), "main moved on\n").unwrap();
            commit(&main, "main moved on");
            let newer = g(&main, &["rev-parse", "HEAD"]);
            let r = resolve(&wt, "main", &later, &tip, Some("t1")).unwrap();
            assert_eq!((r.outcome.as_str(), r.onto.as_str(), r.old_commit.as_str()), ("rebased", newer.as_str(), later.as_str()), "the branch moved on: an ordinary rebase onto the newer tip: {r:?}");
            assert!(is_descendant(&wt, &newer, r.new_commit.as_deref().unwrap()).unwrap());
            let _ = std::fs::remove_dir_all(main.parent().unwrap());
        }

        #[test]
        fn a_resolution_round_that_left_a_dirty_worktree_or_an_unfinished_rebase_leaves_no_tree_to_land() {
            let (main, wt, approved, tip) = fixture("rebase-resolve-unresolved", &[("f", "task\n")], &[("f", "main\n"), ("theirs", "theirs\n")]);
            assert_eq!(sync(&wt, "main", &approved, Some("t1")).unwrap().outcome, "conflict");
            std::fs::write(wt.join("f"), "resolved but never committed\n").unwrap();
            let r = resolve(&wt, "main", &approved, &tip, Some("t1")).unwrap();
            assert_eq!(r.outcome, "unresolved", "{r:?}");
            assert_eq!((r.old_commit.as_str(), r.onto.as_str()), (approved.as_str(), tip.as_str()));
            assert!(r.new_commit.is_none() && r.tree.is_none() && r.conflicts.is_empty(), "{r:?}");
            let reason = r.reason.clone().unwrap();
            assert_eq!(reason.lines().next().unwrap(), format!("the resolution round left no tree the control plane can land in {}: the worktree has uncommitted changes; what was never committed cannot be landed. The round's commit {approved} is kept as it is; what lands is a commit, so leave the worktree clean with the resolution committed (cause: rebase)", wt.display()), "{reason}");
            assert_eq!(reason.lines().nth(1), Some("M f"), "what is dirty is on the next line: {reason}");
            assert_eq!(crate::types::cause_word_of_reason(&reason), Some("rebase".to_owned()));
            assert_eq!(std::fs::read_to_string(wt.join("f")).unwrap(), "resolved but never committed\n", "the round's work is kept as it is");

            let out = Command::new("git").args(["-C", &wt.to_string_lossy(), "checkout", "--", "f"]).output().unwrap();
            assert!(out.status.success());
            let out = Command::new("git").args(["-C", &wt.to_string_lossy(), "rebase", &tip]).output().unwrap();
            assert!(!out.status.success(), "the rebase stops on the conflict");
            let mid = g(&wt, &["rev-parse", "HEAD"]);
            let r = resolve(&wt, "main", &mid, &tip, Some("t1")).unwrap();
            assert_eq!(r.outcome, "unresolved", "{r:?}");
            assert!(r.reason.as_deref().unwrap_or("").starts_with(&format!("the resolution round left no tree the control plane can land in {}: a rebase is under way in the worktree (unmerged paths left: f); finish it", wt.display())), "{:?}", r.reason);
            assert!(in_progress(&wt).unwrap() && g(&wt, &["rev-parse", "HEAD"]) == mid, "the rebase under way is left exactly as the round left it");
            g(&wt, &["rebase", "--abort"]);

            let out = Command::new("git").args(["-C", &wt.to_string_lossy(), "rebase", &tip]).output().unwrap();
            assert!(!out.status.success());
            std::fs::write(wt.join("f"), "resolved and committed\n").unwrap();
            g(&wt, &["add", "f"]);
            let out = Command::new("git").args(["-C", &wt.to_string_lossy(), "-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "ticket t1: resolved"]).output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            let committed = g(&wt, &["rev-parse", "HEAD"]);
            assert!(in_progress(&wt).unwrap() && is_descendant(&wt, &tip, &committed).unwrap(), "resolved and committed, but never continued");
            let r = resolve(&wt, "main", &committed, &tip, Some("t1")).unwrap();
            assert_eq!((r.outcome.as_str(), r.new_commit.as_deref()), ("up-to-date", None), "the control plane finishes a rebase whose resolution is all committed: {r:?}");
            assert!(!in_progress(&wt).unwrap(), "the rebase is over");
            assert_eq!(g(&wt, &["rev-parse", "HEAD"]), committed, "the commit the round made is what lands");
            assert!(r.reason.as_deref().unwrap_or("").is_empty(), "nothing moved, so nothing is said: {:?}", r.reason);
            let _ = std::fs::remove_dir_all(main.parent().unwrap());
        }

        #[test]
        fn finish_runs_a_staged_resolution_to_the_end_and_refuses_what_is_left_by_name() {
            let (main, wt, approved, tip) = fixture("rebase-finish", &[("f", "task\n"), ("side", "side\n")], &[("f", "main\n"), ("only-main", "main\n")]);
            let e = finish(&wt).unwrap_err().to_string();
            assert!(e.contains(&format!("worktree {} is not mid-rebase", wt.display())), "{e}");
            let out = Command::new("git").args(["-C", &wt.to_string_lossy(), "rebase", &tip]).output().unwrap();
            assert!(!out.status.success());
            let before = g(&wt, &["rev-parse", "HEAD"]);
            assert_eq!(before, tip, "the first commit conflicted: HEAD is the tip, nothing of the task applied yet");
            let e = finish(&wt).unwrap_err().to_string();
            assert!(e.contains("still has unmerged paths left: f; resolve them and stage them yourself with `git add` first"), "{e}");
            assert!(in_progress(&wt).unwrap() && g(&wt, &["rev-parse", "HEAD"]) == before, "the rebase stays as it was");
            std::fs::write(wt.join("f"), "resolved: both sides\n").unwrap();
            let e = finish(&wt).unwrap_err().to_string();
            assert!(e.contains("unmerged paths left: f"), "{e}");
            g(&wt, &["add", "f"]);
            std::fs::write(wt.join("side"), "not staged\n").unwrap();
            let e = finish(&wt).unwrap_err().to_string();
            assert!(e.contains("changes not staged: side"), "{e}");
            assert!(in_progress(&wt).unwrap() && g(&wt, &["rev-parse", "HEAD"]) == before, "the rebase stays as it was");
            g(&wt, &["checkout", "--", "side"]);
            let r = finish(&wt).unwrap();
            assert_eq!((r.outcome.as_str(), r.onto.as_str(), r.old_commit.as_str()), ("rebased", tip.as_str(), approved.as_str()), "{r:?}");
            let head = g(&wt, &["rev-parse", "HEAD"]);
            assert_eq!(r.new_commit.as_deref(), Some(head.as_str()));
            assert!(r.conflicts.is_empty() && r.tree.is_some(), "{r:?}");
            assert!(!in_progress(&wt).unwrap(), "the rebase is over");
            assert!(is_descendant(&wt, &tip, &head).unwrap(), "HEAD descends from the tip it rebased onto");
            assert_ne!(head, approved, "the commit was rewritten onto the tip");
            assert_eq!(g(&wt, &["rev-parse", "HEAD~1"]), tip, "one commit, on the tip");
            assert_eq!(g(&wt, &["status", "--porcelain"]), "", "nothing left staged or modified");
            assert_eq!(std::fs::read_to_string(wt.join("f")).unwrap(), "resolved: both sides\n");
            assert_eq!(std::fs::read_to_string(wt.join("only-main")).unwrap(), "main\n", "main's own change came with the tip");
            assert_eq!(g(&wt, &["log", "-1", "--format=%an <%ae>%n%cn"]).lines().collect::<Vec<_>>(), vec!["t <t@x>", "sandbar-control"], "the author is kept; the control plane commits");
            assert_eq!(g(&wt, &["rev-parse", "--abbrev-ref", "HEAD"]), "HEAD", "still detached: no branch was touched");
            assert_eq!(g(&main, &["rev-parse", "refs/heads/main"]), tip, "main did not move");
            assert_eq!(g(&main, &["branch", "--list"]).trim(), "* main", "no branch was made");
            assert!(g(&wt, &["cat-file", "-t", &approved]).trim() == "commit", "the approved commit still exists");
            let e = finish(&wt).unwrap_err().to_string();
            assert!(e.contains("is not mid-rebase"), "{e}");
            let _ = std::fs::remove_dir_all(main.parent().unwrap());
        }

        #[test]
        fn finish_goes_on_and_reports_a_later_conflict_then_finishes() {
            let (main, wt, first, tip) = fixture("rebase-finish-twice", &[("f", "task one\n")], &[("f", "main\n"), ("k", "main k\n")]);
            std::fs::write(wt.join("k"), "task k\n").unwrap();
            commit(&wt, "task two");
            let approved = g(&wt, &["rev-parse", "HEAD"]);
            let out = Command::new("git").args(["-C", &wt.to_string_lossy(), "rebase", &tip]).output().unwrap();
            assert!(!out.status.success());
            std::fs::write(wt.join("f"), "resolved one\n").unwrap();
            g(&wt, &["add", "f"]);
            let r = finish(&wt).unwrap();
            assert_eq!((r.outcome.as_str(), r.conflicts.clone()), ("conflict", vec!["k".to_owned()]), "{r:?}");
            assert_eq!((r.onto.as_str(), r.old_commit.as_str(), r.new_commit.as_ref()), (tip.as_str(), approved.as_str(), None), "{r:?}");
            assert!(in_progress(&wt).unwrap(), "the rebase is still under way");
            let applied = g(&wt, &["rev-parse", "HEAD"]);
            assert_eq!(g(&wt, &["rev-parse", "HEAD~1"]), tip, "the first commit was applied on the tip");
            assert_ne!(applied, first, "rewritten");
            assert!(r.reason.as_deref().unwrap_or("").contains(&format!("stopped again at a conflict in: k; HEAD is the last commit applied ({applied}); resolve them, stage them yourself with `git add`, and the rebase is continued from what is staged")), "{r:?}");
            std::fs::write(wt.join("k"), "resolved k\n").unwrap();
            g(&wt, &["add", "k"]);
            let r = finish(&wt).unwrap();
            assert_eq!(r.outcome, "rebased", "{r:?}");
            assert!(!in_progress(&wt).unwrap());
            let head = g(&wt, &["rev-parse", "HEAD"]);
            assert!(is_descendant(&wt, &tip, &head).unwrap(), "HEAD descends from the tip");
            assert_eq!(g(&wt, &["rev-list", "--count", &format!("{tip}..{head}")]).trim(), "2", "both of the task's commits, on the tip");
            assert_eq!(g(&wt, &["log", "--format=%s", &format!("{tip}..{head}")]).lines().collect::<Vec<_>>(), vec!["task two", "task"], "oldest first, as any rebase applies them");
            let _ = std::fs::remove_dir_all(main.parent().unwrap());
        }

        #[test]
        fn an_unmoved_branch_needs_no_rebase() {
            let (main, wt, approved, _tip) = fixture("rebase-current", &[("task.txt", "task\n")], &[]);
            let r = sync(&wt, "main", &approved, None).unwrap();
            assert_eq!(r.outcome, "up-to-date", "{r:?}");
            assert_eq!(r.new_commit, None);
            assert_eq!(g(&wt, &["rev-parse", "HEAD"]), approved);
            let _ = std::fs::remove_dir_all(main.parent().unwrap());
        }

        #[test]
        fn a_missing_bot_branch_is_created_from_main_after_the_rebase_and_lands_there() {
            let (main, wt, approved, tip) = fixture("rebase-bot-branch", &[("task.txt", "task\n")], &[]);
            let r = sync(&wt, "main", &approved, None).unwrap();
            assert_eq!(r.outcome, "up-to-date", "{r:?}");
            assert!(!branch_exists(&wt, "bot/nightwatch").unwrap(), "the bot branch does not exist before the landing path");
            create_branch(&wt, "bot/nightwatch", &tip).unwrap();
            assert!(branch_exists(&wt, "bot/nightwatch").unwrap());
            assert_eq!(branch_tip(&wt, "bot/nightwatch").unwrap(), tip, "created from main's tip");
            let summary = BTreeMap::from([("What".to_owned(), "task".to_owned()), ("Why".to_owned(), "because".to_owned())]);
            let landed = super::super::unverified::land_commit(&wt, "bot/nightwatch", &approved, "261204-b0tT", &summary).unwrap();
            assert!(!landed.already);
            assert_eq!(g(&wt, &["rev-parse", "refs/heads/bot/nightwatch"]), landed.commit, "the task is on the bot branch");
            assert_eq!(g(&main, &["rev-parse", "refs/heads/main"]), tip, "main did not move");
            assert!(is_descendant(&wt, &tip, &landed.commit).unwrap(), "the bot branch is a fast-forward of main");
            let _ = std::fs::remove_dir_all(main.parent().unwrap());
        }

        #[test]
        fn a_worktree_whose_head_followed_an_already_landed_commit_needs_no_rebase() {
            let (main, wt, approved, tip) = fixture("rebase-already-landed", &[("task.txt", "task\n")], &[]);
            let tree = g(&wt, &["rev-parse", "HEAD^{tree}"]);
            let parent = g(&wt, &["rev-parse", "HEAD^"]);
            let amended = g(
                &main,
                &["-c", "user.name=sandbar-control", "-c", "user.email=control@sandbar.invalid", "commit-tree", &tree, "-p", &parent, "-m", "ticket t: task\n\nWhat: task"],
            );
            g(&main, &["update-ref", "refs/heads/main", &amended, &tip]);
            g(&wt, &["update-ref", "--no-deref", "HEAD", &amended, &approved]);
            let r = sync(&wt, "main", &approved, Some("t")).unwrap();
            assert_eq!(r.outcome, "up-to-date", "{r:?}");
            assert_eq!(r.onto, amended);
            assert_eq!(g(&wt, &["rev-parse", "HEAD"]), amended, "the worktree stays at the landed commit");
            let _ = std::fs::remove_dir_all(main.parent().unwrap());
        }

        fn branch_fixture(tag: &str, task: &[(&str, &str)], more: &[(&str, &str, &str)], main: &[(&str, &str)]) -> (PathBuf, PathBuf, String, String) {
            let (main_dir, wt, _, tip) = fixture(tag, task, main);
            for (p, text, message) in more {
                std::fs::write(wt.join(p), text).unwrap();
                commit(&wt, message);
            }
            let bot = g(&wt, &["rev-parse", "HEAD"]);
            g(&main_dir, &["branch", "bot/nightwatch", &bot]);
            (main_dir, wt, bot, tip)
        }

        const BOT: &str = "bot/nightwatch";

        fn subjects(wt: &Path, from: &str) -> Vec<String> {
            g(wt, &["log", "--format=%s", &format!("{from}..HEAD")]).lines().map(str::to_owned).collect()
        }

        #[test]
        fn merge_sync_rebases_a_branch_behind_main_and_moves_it() {
            let (main, wt, bot, tip) = branch_fixture("merge-sync-clean", &[("task.txt", "task\n")], &[("second.txt", "second\n", "the second commit")], &[("main.txt", "main\n")]);
            assert_eq!(g(&wt, &["rev-list", "--left-right", "--count", &format!("main...{BOT}")]).split_whitespace().collect::<Vec<_>>(), vec!["1", "2"], "main is one landing ahead of the branch's base; the branch carries two commits");
            let (r, moved) = merge_sync(&wt, "main", BOT, None, None, "t").unwrap();
            assert_eq!((r.outcome.as_str(), moved, r.onto.as_str(), r.old_commit.as_str()), ("rebased", true, tip.as_str(), bot.as_str()), "{r:?}");
            let new = r.new_commit.clone().unwrap();
            assert_eq!(new, g(&wt, &["rev-parse", "HEAD"]), "the worktree sits on the rebased tip");
            assert_eq!(g(&main, &["rev-parse", &format!("refs/heads/{BOT}")]), new, "the branch follows its rebased tip");
            assert_eq!(g(&main, &["rev-parse", "refs/heads/main"]), tip, "main did not move: a person merges it");
            assert!(is_descendant(&wt, &tip, &new).unwrap(), "a merge would fast-forward");
            assert_eq!(subjects(&wt, &tip), vec!["the second commit", "task"], "each commit of the branch, oldest first, on main's tip");
            assert_eq!(
                g(&wt, &["log", "--format=%an <%ae>%n%cn <%ce>%n%s", &format!("{tip}..{new}")]).lines().collect::<Vec<_>>(),
                vec!["t <t@x>", "sandbar-control <control@sandbar.invalid>", "the second commit", "t <t@x>", "sandbar-control <control@sandbar.invalid>", "task"],
                "a rebase keeps each commit's author and words; the control plane commits"
            );
            assert_eq!(g(&wt, &["status", "--porcelain"]), "", "nothing left behind");
            assert_eq!(g(&wt, &["rev-parse", "--abbrev-ref", "HEAD"]).trim(), "HEAD", "the ticket's worktree stays detached");
            assert_eq!(r.tree.as_deref(), Some(g(&wt, &["rev-parse", "HEAD^{tree}"]).as_str()), "the tree the checks are keyed on");
            for (p, text) in [("f", "base\n"), ("task.txt", "task\n"), ("second.txt", "second\n"), ("main.txt", "main\n")] {
                assert_eq!(std::fs::read_to_string(wt.join(p)).unwrap(), text, "{p}: main's change and the branch's, both there");
            }
            let (again, moved) = merge_sync(&wt, "main", BOT, None, None, "t").unwrap();
            assert_eq!((again.outcome.as_str(), moved, again.onto.as_str(), again.new_commit.as_deref()), ("up-to-date", false, tip.as_str(), None), "looked at again it is on main's tip already: {again:?}");
            let _ = std::fs::remove_dir_all(main.parent().unwrap());
        }

        #[test]
        fn a_landed_fix_task_moves_the_candidate_the_ticket_verifies_next_to_the_branch_tip() {
            let (main, wt, bot, tip) = branch_fixture("merge-sync-fix-landed", &[("task.txt", "task\n")], &[("second.txt", "second\n", "the second commit")], &[("main.txt", "main\n")]);
            let carried = |r: SyncResult| RebaseOut {
                outcome: r.outcome, repo: "app".into(), branch: BOT.into(), old_commit: r.old_commit, new_commit: r.new_commit, onto: r.onto, tree: r.tree, conflicts: r.conflicts, reason: r.reason,
                round_commit: None, worktree_commit: None, activity_id: 1, checks_stand: false,
            };
            let mut changed = BTreeMap::from([("app".to_owned(), bot.clone())]);
            let mut onto: BTreeMap<String, String> = BTreeMap::new();
            let (r, _) = merge_sync(&wt, "main", BOT, None, None, "t").unwrap();
            crate::workflow::merge_candidate_note(&carried(r), &mut changed, &mut onto);
            let c1 = changed["app"].clone();
            assert_ne!(c1, bot, "the ticket's first pass rebased the branch");
            assert_eq!(c1, g(&wt, &["rev-parse", "HEAD"]), "and verified the rebased tip");

            g(&main, &["checkout", "-q", BOT]);
            std::fs::write(main.join("fix.txt"), "the fix\n").unwrap();
            commit(&main, "ticket 261207-fix1: the fix");
            let c2 = g(&main, &["rev-parse", "HEAD"]);
            g(&main, &["checkout", "-q", "main"]);
            assert!(is_descendant(&main, &c1, &c2).unwrap() && is_descendant(&main, &tip, &c2).unwrap(), "the fix task landed on the branch, which stands on main's tip already");

            let (r, moved) = merge_sync(&wt, "main", BOT, None, None, "t").unwrap();
            assert_eq!((r.outcome.as_str(), moved, r.old_commit.as_str(), r.new_commit.as_deref()), ("up-to-date", false, c2.as_str(), None), "nothing to rebase: the branch is on main's line, at the fix task's tip: {r:?}");
            crate::workflow::merge_candidate_note(&carried(r), &mut changed, &mut onto);
            assert_eq!(changed["app"], c2, "the candidate is the tip the branch stands on, not c1 the last pass verified");
            assert_eq!(g(&wt, &["rev-parse", "HEAD"]), c2, "and that is the worktree's HEAD: the commit the verify activity is asked to test is HEAD");
            assert_eq!(g(&wt, &["status", "--porcelain"]), "", "clean, as a verification needs it");
            assert_eq!(g(&main, &["rev-parse", &format!("refs/heads/{BOT}")]), c2, "nothing moved: the branch is the fix task's landing");
            assert!(is_descendant(&wt, &tip, &g(&wt, &["rev-parse", "HEAD"])).unwrap(), "a person's approve would fast-forward");
            let _ = std::fs::remove_dir_all(main.parent().unwrap());
        }

        #[test]
        fn merge_sync_leaves_a_conflicting_rebase_under_way_and_the_branch_where_it_stands() {
            let (main, wt, bot, tip) = branch_fixture("merge-sync-conflict", &[("f", "task\n")], &[("side", "side\n", "the second commit")], &[("f", "main\n")]);
            let (r, moved) = merge_sync(&wt, "main", BOT, None, None, "t").unwrap();
            assert_eq!((r.outcome.as_str(), moved, r.conflicts.clone(), r.onto.as_str(), r.old_commit.as_str()), ("conflict", false, vec!["f".to_owned()], tip.as_str(), bot.as_str()), "{r:?}");
            let reason = r.reason.as_deref().unwrap_or("");
            assert!(reason.starts_with(&format!("the rebase of {BOT} onto main (onto {tip}) stopped at a conflict in: f; resolve the conflicting files in the worktree, stage them yourself with `git add`, and finish the rebase with bot_action resolve_rebase (cause: rebase)")), "{reason}");
            assert!(in_progress(&wt).unwrap(), "the rebase is left where it stopped: resolving it is the bot's round");
            assert_eq!(rebased_ref(&wt), None, "a detached rebase moves no branch by itself");
            assert_eq!(g(&main, &["rev-parse", &format!("refs/heads/{BOT}")]), bot, "the branch did not move");
            assert_eq!(Left::of(&wt).unwrap(), Left { unmerged: vec!["f".to_owned()], unstaged: Vec::new() });
            let stopped = g(&wt, &["rev-parse", "HEAD"]);
            assert_eq!(stopped, tip, "HEAD is the last commit applied, main's tip");
            assert_eq!(g(&wt, &["log", "-1", "--format=%s", "HEAD"]), "main moved", "...which is main's own commit");

            std::fs::write(wt.join("f"), "main and task\n").unwrap();
            g(&wt, &["add", "f"]);
            let (r, moved) = merge_sync(&wt, "main", BOT, Some(&bot), Some(&stopped), "t").unwrap();
            assert_eq!((r.outcome.as_str(), moved), ("rebased", true), "{r:?}");
            assert!(!in_progress(&wt).unwrap(), "the rebase ran to its end");
            assert_eq!(g(&main, &["rev-parse", &format!("refs/heads/{BOT}")]), g(&wt, &["rev-parse", "HEAD"]), "the branch follows the finished candidate");
            assert_eq!(subjects(&wt, &tip), vec!["the second commit", "task"], "the rest of the branch followed the resolved commit");
            assert_eq!(std::fs::read_to_string(wt.join("f")).unwrap(), "main and task\n");
            assert_eq!(std::fs::read_to_string(wt.join("side")).unwrap(), "side\n");
            assert_eq!(g(&wt, &["log", "-1", "--format=%an%n%cn%n%s", "HEAD~1"]).lines().collect::<Vec<_>>(), vec!["t", "sandbar-control", "task"], "a resolution left staged is committed by the rebase itself: the author and the words are the commit's own");
            assert_eq!(g(&wt, &["status", "--porcelain"]), "");
            let _ = std::fs::remove_dir_all(main.parent().unwrap());
        }

        #[test]
        fn a_commit_a_round_made_for_the_stopped_step_is_given_back_to_the_rebase_with_its_own_author_and_words() {
            let (main, wt, bot, tip) = branch_fixture("merge-sync-round-commit", &[("f", "task\n\nWhat: task\nWhy: test\n")], &[("side", "side\n", "the second commit")], &[("f", "main\n")]);
            assert_eq!(merge_sync(&wt, "main", BOT, None, None, "t").unwrap().0.outcome, "conflict");
            let stopped = g(&wt, &["rev-parse", "HEAD"]);
            let original = g(&wt, &["log", "-1", "--format=%an <%ae>%n%aD%n%B", &format!("{bot}~1")]);
            std::fs::write(wt.join("f"), "main and task\n\nWhat: task\nWhy: test\n").unwrap();
            g(&wt, &["add", "-A"]);
            g(&wt, &["-c", "user.name=sandbar-agent", "-c", "user.email=agent@sandbar.invalid", "commit", "-q", "--no-verify", "-m", "ticket 261207-mErG: resolved the rebase conflict"]);
            let round = g(&wt, &["rev-parse", "HEAD"]);
            assert_ne!(round, stopped, "the round's end committed the resolution over the stopped step");
            assert_eq!(g(&wt, &["log", "-1", "--format=%an%n%s"]), "sandbar-agent\nticket 261207-mErG: resolved the rebase conflict");
            assert!(!restore_stopped_commit(&wt, None).unwrap(), "without the stop's HEAD the commit is left alone");
            assert!(restore_stopped_commit(&wt, Some(&stopped)).unwrap(), "with it the commit is given back");
            assert_eq!(g(&wt, &["log", "-1", "--format=%an <%ae>%n%aD%n%B", "HEAD"]), original, "the stopped commit's author, date and words again");
            assert_eq!(g(&wt, &["log", "-1", "--format=%cn <%ce>"]), "sandbar-control <control@sandbar.invalid>", "committed by the control plane");
            assert_eq!(std::fs::read_to_string(wt.join("f")).unwrap(), "main and task\n\nWhat: task\nWhy: test\n", "the round's resolution is the tree");
            assert!(!restore_stopped_commit(&wt, Some(&stopped)).unwrap(), "and only once: looked at again there is nothing to give back");
            assert!(in_progress(&wt).unwrap(), "the rebase itself is still under way");

            let (r, moved) = merge_sync(&wt, "main", BOT, Some(&bot), Some(&stopped), "t").unwrap();
            assert_eq!((r.outcome.as_str(), moved), ("rebased", true), "{r:?}");
            assert!(!in_progress(&wt).unwrap());
            assert_eq!(subjects(&wt, &tip), vec!["the second commit", "task"]);
            assert_eq!(g(&wt, &["log", "-1", "--format=%an <%ae>%n%aD%n%B", "HEAD~1"]), original, "the branch carries the commit as it was written, on main's tip");
            assert!(r.reason.as_deref().unwrap_or("").contains("the rebase that was left in this worktree ran to its end"), "{:?}", r.reason);
            let _ = std::fs::remove_dir_all(main.parent().unwrap());
        }

        #[test]
        fn a_branch_that_moved_on_while_its_rebase_was_under_way_keeps_its_new_commits_on_the_rebased_candidate() {
            let (main, wt, bot, tip) = branch_fixture("merge-sync-moved-on", &[("f", "task\n")], &[("side", "side\n", "the second commit")], &[("f", "main\n")]);
            assert_eq!(merge_sync(&wt, "main", BOT, None, None, "t").unwrap().0.outcome, "conflict");
            let stopped = g(&wt, &["rev-parse", "HEAD"]);
            g(&main, &["checkout", "-q", BOT]);
            std::fs::write(main.join("later"), "landed later\n").unwrap();
            commit(&main, "the third commit");
            let later = g(&main, &["rev-parse", "HEAD"]);
            g(&main, &["checkout", "-q", "main"]);
            std::fs::write(wt.join("f"), "main and task\n").unwrap();
            g(&wt, &["add", "f"]);
            let (r, moved) = merge_sync(&wt, "main", BOT, Some(&bot), Some(&stopped), "t").unwrap();
            assert_eq!((r.outcome.as_str(), moved), ("rebased", true), "{r:?}");
            assert!(r.reason.as_deref().unwrap_or("").contains(&format!("the branch moved on while its rebase was under way: the commits after {bot} were rebased onto")), "{:?}", r.reason);
            assert_eq!(g(&main, &["rev-parse", &format!("refs/heads/{BOT}")]), g(&wt, &["rev-parse", "HEAD"]), "the branch follows the candidate that carries its later commits too");
            assert_ne!(g(&main, &["rev-parse", &format!("refs/heads/{BOT}")]), later, "and not the tip it had moved to");
            assert_eq!(subjects(&wt, &tip), vec!["the third commit", "the second commit", "task"]);
            for (p, text) in [("f", "main and task\n"), ("side", "side\n"), ("later", "landed later\n")] {
                assert_eq!(std::fs::read_to_string(wt.join(p)).unwrap(), text, "{p}");
            }
            assert!(is_descendant(&wt, &tip, &g(&wt, &["rev-parse", "HEAD"])).unwrap(), "a merge would fast-forward");

            let settled = g(&main, &["rev-parse", &format!("refs/heads/{BOT}")]);
            std::fs::write(main.join("f"), "main again\n").unwrap();
            commit(&main, "main moved again");
            g(&main, &["checkout", "-q", BOT]);
            std::fs::write(main.join("fourth"), "the fourth commit\n").unwrap();
            commit(&main, "a fourth commit");
            let fourth = g(&main, &["rev-parse", "HEAD"]);
            g(&main, &["checkout", "-q", "main"]);
            let (r, moved) = merge_sync(&wt, "main", BOT, None, None, "t").unwrap();
            assert_eq!((r.outcome.as_str(), moved, r.conflicts.clone()), ("conflict", false, vec!["f".to_owned()]), "main moved again onto a file the branch touches: the rebase stops for the bot: {r:?}");
            let stopped_again = g(&wt, &["rev-parse", "HEAD"]);
            std::fs::write(wt.join("f"), "main again and task and hand\n").unwrap();
            g(&wt, &["add", "f"]);
            g(&main, &["update-ref", &format!("refs/heads/{BOT}"), &settled]);
            let (r, moved) = merge_sync(&wt, "main", BOT, Some(&fourth), Some(&stopped_again), "t").unwrap();
            assert_eq!((r.outcome.as_str(), moved), ("unresolved", false), "a branch rewritten under the rebase is a person's to place: {r:?}");
            assert!(r.reason.as_deref().unwrap_or("").starts_with(&format!("{BOT} moved from {fourth} to {settled} while its rebase was under way in this worktree, and the rebased candidate")), "{:?}", r.reason);
            assert_eq!(g(&main, &["rev-parse", &format!("refs/heads/{BOT}")]), settled, "nothing moved");
            let _ = std::fs::remove_dir_all(main.parent().unwrap());
        }

        #[test]
        fn merge_sync_step_notes_where_the_rebase_stands_on_the_ticket() {
            let (main, wt, bot, tip) = branch_fixture("merge-sync-step", &[("f", "task\n")], &[], &[("f", "main\n")]);
            let d = crate::test_dir("merge-sync-step-store");
            let store = crate::store::Store::open(&d).unwrap();
            let row = |worktrees: Value| crate::store::TaskRow {
                id: "261207-mErG".into(), project: "demo".into(), created_by: "nightwatch".into(), owner: Some("nightwatch".into()), created_at: crate::store::now(),
                tags: json!(["merge"]), title: "merge bot/nightwatch".into(), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}),
                workflow: crate::types::MERGE_WORKFLOW_NAME.into(), workflow_id: Some("task-261207-mErG".into()), worktrees,
                rounds: 0, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
            };
            store.insert_task(&row(json!([{"repo": "app", "branch": "main", "base_commit": tip, "commit": null, "merge_source": BOT}]))).unwrap();
            let ctx = crate::activities::Ctx { store: store.clone(), events: crate::events::EventLog::new(), gateway: crate::gateway::Gateway::new("http://127.0.0.1:1"), gateway_proxy: String::new(), data_dir: d.clone() };
            let input = |round: i64| RebaseIn {
                task: "261207-mErG".into(),
                repo: RepoTarget { id: "app".into(), branch: "main".into(), mode: "fast-forward".into(), base_commit: tip.clone(), worktree: wt.to_string_lossy().into_owned() },
                commit: bot.clone(), base_branch: Some("main".into()), round,
            };
            let t = store.task("261207-mErG").unwrap().unwrap();
            let r = crate::activities::Acts::merge_sync_step(&ctx, input(1), BOT, &t).unwrap();
            assert_eq!((r.outcome.as_str(), r.branch.as_str(), r.conflicts.clone(), r.onto.as_str()), ("conflict", BOT, vec!["f".to_owned()], tip.as_str()), "{r:?}");
            let stopped = g(&wt, &["rev-parse", "HEAD"]);
            let t = store.task("261207-mErG").unwrap().unwrap();
            let w = &t.worktrees[0];
            assert_eq!((w["rebase_from"].clone(), w["rebase_stopped_at"].clone()), (json!(bot), json!(stopped)), "the ticket says where the rebase began and where it stopped: {w}");
            assert_eq!(w["merge_source"], json!(BOT), "the source is the ticket's to keep");
            assert_eq!((crate::activities::rebase_from(&t, "app"), crate::activities::rebase_stopped_at(&t, "app")), (Some(bot.clone()), Some(stopped.clone())));
            assert_eq!((crate::activities::rebase_from(&t, "knowledge").is_none(), crate::activities::rebase_stopped_at(&t, "knowledge").is_none()), (true, true), "a repository the ticket has no worktree for notes nothing");
            let rows = store.activities_of("261207-mErG").unwrap();
            assert_eq!((rows.len(), rows[0].kind.as_str(), rows[0].status.as_deref()), (1, "rebase", Some("conflict")));
            assert_eq!((rows[0].result.as_ref().unwrap()["merge"].clone(), rows[0].result.as_ref().unwrap()["branch"].clone(), rows[0].result.as_ref().unwrap()["branch_moved"].clone()), (json!(true), json!(BOT), json!(false)), "the row says it is the ticket's own rebase");
            assert!(rows[0].reason.as_deref().unwrap_or("").contains("stopped at a conflict in: f"));

            std::fs::write(wt.join("f"), "main and task\n").unwrap();
            g(&wt, &["add", "f"]);
            let r = crate::activities::Acts::merge_sync_step(&ctx, input(2), BOT, &t).unwrap();
            assert_eq!((r.outcome.as_str(), r.new_commit.as_deref()), ("rebased", Some(g(&wt, &["rev-parse", "HEAD"]).as_str())), "{r:?}");
            let t = store.task("261207-mErG").unwrap().unwrap();
            let w = &t.worktrees[0];
            assert!(w.get("rebase_from").is_none() && w.get("rebase_stopped_at").is_none(), "a finished rebase leaves no stop behind: {w}");
            assert_eq!((w["merge_source_commit"].clone(), w["base_commit"].clone()), (json!(g(&wt, &["rev-parse", "HEAD"])), json!(tip)), "what the candidate is, and what it stands on");
            assert_eq!(g(&main, &["rev-parse", &format!("refs/heads/{BOT}")]), g(&wt, &["rev-parse", "HEAD"]));
            let rows = store.activities_of("261207-mErG").unwrap();
            assert_eq!((rows.len(), rows[1].status.as_deref(), rows[1].result.as_ref().unwrap()["branch_moved"].clone()), (2, Some("rebased"), json!(true)));
            let said = ctx.events.after(0).iter().filter(|e| e.task == "261207-mErG" && e.kind == "activity" && e.change["merge"] == true).count();
            assert_eq!(said, 4, "the start and the result of each rebase say it is the ticket's own");
            let _ = std::fs::remove_dir_all(main.parent().unwrap());
            let _ = std::fs::remove_dir_all(d);
        }
