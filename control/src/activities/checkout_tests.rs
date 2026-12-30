    use super::*;

    fn repo_with_worktree() -> (PathBuf, PathBuf, String, String) {
        let d = crate::test_dir("checkout-test");
        std::fs::create_dir_all(&d).unwrap();
        let g = |dir: &Path, a: &[&str]| crate::project::git(dir, a).unwrap();
        let main = d.join("app");
        std::fs::create_dir_all(&main).unwrap();
        g(&main, &["init", "-q", "-b", "main"]);
        std::fs::write(main.join("f"), "one").unwrap();
        g(&main, &["add", "-A"]);
        g(&main, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
        let base = g(&main, &["rev-parse", "HEAD"]);
        let wt = d.join("runs").join("t").join("app");
        std::fs::create_dir_all(wt.parent().unwrap()).unwrap();
        g(&main, &["worktree", "add", "--detach", "-q", &wt.to_string_lossy(), &base]);
        std::fs::write(wt.join("f"), "two").unwrap();
        g(&wt, &["add", "-A"]);
        g(&wt, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "two"]);
        let landed = g(&wt, &["rev-parse", "HEAD"]);
        g(&main, &["update-ref", "refs/heads/main", &landed, &base]);
        let st = g(&main, &["status", "--porcelain"]);
        assert!(st.starts_with("M  f"), "precondition of the bug: staged reversion; got {st:?}");
        assert_eq!(std::fs::read_to_string(main.join("f")).unwrap(), "one", "the working tree still has the old file");
        let target = crate::types::RepoTarget { id: "app".into(), branch: "main".into(), mode: "fast-forward".into(), base_commit: base, worktree: wt.to_string_lossy().into_owned() };
        (main, d, landed, serde_json::to_string(&target).unwrap())
    }

    fn target_of(json: &str) -> RepoTarget {
        serde_json::from_str(json).unwrap()
    }

    fn repo_with_worktree_after_two_commits() -> (PathBuf, PathBuf, String, String, String, String) {
        let d = crate::test_dir("checkout-two-commits-test");
        std::fs::create_dir_all(&d).unwrap();
        let g = |dir: &Path, a: &[&str]| crate::project::git(dir, a).unwrap();
        let main = d.join("app");
        std::fs::create_dir_all(&main).unwrap();
        g(&main, &["init", "-q", "-b", "main"]);
        std::fs::write(main.join("f"), "one").unwrap();
        g(&main, &["add", "-A"]);
        g(&main, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
        let base = g(&main, &["rev-parse", "HEAD"]);
        let wt = d.join("runs").join("t").join("app");
        std::fs::create_dir_all(wt.parent().unwrap()).unwrap();
        g(&main, &["worktree", "add", "--detach", "-q", &wt.to_string_lossy(), &base]);
        std::fs::write(wt.join("f"), "two").unwrap();
        g(&wt, &["add", "-A"]);
        g(&wt, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "two"]);
        let first = g(&wt, &["rev-parse", "HEAD"]);
        std::fs::write(wt.join("f"), "three").unwrap();
        g(&wt, &["add", "-A"]);
        g(&wt, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "three"]);
        let landed = g(&wt, &["rev-parse", "HEAD"]);
        assert_eq!(first_parent(&wt, &landed).as_deref(), Some(first.as_str()));
        assert_ne!(first, base, "the landed commit's parent is the task's first commit");
        g(&main, &["update-ref", "refs/heads/main", &landed, &base]);
        let st = g(&main, &["status", "--porcelain"]);
        assert!(st.starts_with("M  f"), "precondition of the bug: staged reversion; got {st:?}");
        assert_eq!(std::fs::read_to_string(main.join("f")).unwrap(), "one", "the working tree still has the previous tip's file");
        let target = crate::types::RepoTarget { id: "app".into(), branch: "main".into(), mode: "fast-forward".into(), base_commit: base.clone(), worktree: wt.to_string_lossy().into_owned() };
        (main, d, landed, serde_json::to_string(&target).unwrap(), base, first)
    }

    fn repo_with_worktree_after_a_rebase() -> (PathBuf, PathBuf, String, String, String, String) {
        let d = crate::test_dir("checkout-rebase-test");
        std::fs::create_dir_all(&d).unwrap();
        let g = |dir: &Path, a: &[&str]| crate::project::git(dir, a).unwrap();
        let main = d.join("app");
        std::fs::create_dir_all(&main).unwrap();
        g(&main, &["init", "-q", "-b", "main"]);
        std::fs::write(main.join("f"), "one").unwrap();
        g(&main, &["add", "-A"]);
        g(&main, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
        let base = g(&main, &["rev-parse", "HEAD"]);
        std::fs::write(main.join("f"), "tip").unwrap();
        g(&main, &["add", "-A"]);
        g(&main, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "tip"]);
        let parent = g(&main, &["rev-parse", "HEAD"]);
        let wt = d.join("runs").join("t").join("app");
        std::fs::create_dir_all(wt.parent().unwrap()).unwrap();
        g(&main, &["worktree", "add", "--detach", "-q", &wt.to_string_lossy(), &base]);
        g(&wt, &["reset", "--hard", &parent]);
        std::fs::write(wt.join("f"), "two").unwrap();
        g(&wt, &["add", "-A"]);
        g(&wt, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "two"]);
        let landed = g(&wt, &["rev-parse", "HEAD"]);
        g(&main, &["update-ref", "refs/heads/main", &landed, &parent]);
        let st = g(&main, &["status", "--porcelain"]);
        assert!(st.starts_with("M  f"), "precondition of the bug: staged reversion; got {st:?}");
        assert_eq!(std::fs::read_to_string(main.join("f")).unwrap(), "tip", "the working tree still has the previous tip's file");
        let target = crate::types::RepoTarget { id: "app".into(), branch: "main".into(), mode: "fast-forward".into(), base_commit: base.clone(), worktree: wt.to_string_lossy().into_owned() };
        (main, d, landed, serde_json::to_string(&target).unwrap(), base, parent)
    }

    fn repo_with_worktree_and_a_root_landed_commit() -> (PathBuf, PathBuf, String, String) {
        let d = crate::test_dir("checkout-root-test");
        std::fs::create_dir_all(&d).unwrap();
        let g = |dir: &Path, a: &[&str]| crate::project::git(dir, a).unwrap();
        let main = d.join("app");
        std::fs::create_dir_all(&main).unwrap();
        g(&main, &["init", "-q", "-b", "main"]);
        std::fs::write(main.join("f"), "one").unwrap();
        g(&main, &["add", "-A"]);
        g(&main, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
        let base = g(&main, &["rev-parse", "HEAD"]);
        let wt = d.join("runs").join("t").join("app");
        std::fs::create_dir_all(wt.parent().unwrap()).unwrap();
        g(&main, &["worktree", "add", "--detach", "-q", &wt.to_string_lossy(), &base]);
        g(&wt, &["checkout", "-q", "--orphan", "root"]);
        std::fs::write(wt.join("f"), "two").unwrap();
        g(&wt, &["add", "-A"]);
        g(&wt, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "root"]);
        let landed = g(&wt, &["rev-parse", "HEAD"]);
        assert_eq!(first_parent(&wt, &landed), None, "the landed commit is a root commit");
        g(&main, &["update-ref", "refs/heads/main", &landed, &base]);
        let st = g(&main, &["status", "--porcelain"]);
        assert!(st.starts_with("M  f"), "precondition of the bug: staged reversion; got {st:?}");
        let target = crate::types::RepoTarget { id: "app".into(), branch: "main".into(), mode: "fast-forward".into(), base_commit: base, worktree: wt.to_string_lossy().into_owned() };
        (main, d, landed, serde_json::to_string(&target).unwrap())
    }

    fn stale(tree_holds_it: bool, landings_behind: Option<usize>) -> CheckoutFacts {
        CheckoutFacts { stale: Some(StaleTip { tree_holds_it, landings_behind }), staged: false, unstaged: false }
    }

    #[test]
    fn the_stale_shape_is_what_the_checkout_holds_not_what_git_status_says() {
        let mut f = stale(true, Some(3));
        f.staged = true;
        f.unstaged = true;
        assert_eq!(checkout_shape(&f), CheckoutShape::Stale { behind: Some(3) });
        assert_eq!(checkout_shape(&stale(true, None)), CheckoutShape::Stale { behind: None }, "a tip the reflog does not place is still stale");
        let mut f = stale(false, Some(2));
        f.staged = true;
        f.unstaged = true;
        assert_eq!(checkout_shape(&f), CheckoutShape::Uncommitted("staged and unstaged changes"), "the index names an older tip but the working tree holds something of its own");
        assert_eq!(checkout_shape(&CheckoutFacts::default()), CheckoutShape::AtTip);
    }

    #[test]
    fn an_untracked_file_does_not_make_a_stale_checkout_uncommitted() {
        assert_eq!(checkout_shape(&stale(true, Some(1))), CheckoutShape::Stale { behind: Some(1) });
    }

    #[test]
    fn a_genuine_edit_is_uncommitted_work_not_the_stale_shape() {
        let mut f = stale(false, None);
        f.unstaged = true;
        assert_eq!(checkout_shape(&f), CheckoutShape::Uncommitted("unstaged changes"));
    }

    #[test]
    fn a_staged_change_of_the_user_s_own_is_uncommitted_work_not_the_stale_shape() {
        assert_eq!(checkout_shape(&CheckoutFacts { staged: true, ..Default::default() }), CheckoutShape::Uncommitted("staged changes"));
        assert_eq!(checkout_shape(&CheckoutFacts { staged: true, unstaged: true, ..Default::default() }), CheckoutShape::Uncommitted("staged and unstaged changes"));
    }

    fn main_checkout_three_landings_back(tag: &str) -> (PathBuf, PathBuf, Vec<String>, String, String) {
        let d = crate::test_dir(tag);
        std::fs::create_dir_all(&d).unwrap();
        let g = |dir: &Path, a: &[&str]| crate::project::git(dir, a).unwrap();
        let main = d.join("app");
        std::fs::create_dir_all(&main).unwrap();
        g(&main, &["init", "-q", "-b", "main"]);
        std::fs::write(main.join("f"), "zero").unwrap();
        g(&main, &["add", "-A"]);
        g(&main, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "zero"]);
        let base = g(&main, &["rev-parse", "HEAD"]);
        let lander = d.join("lander");
        let mut tips = vec![base.clone()];
        for text in ["one", "two", "three"] {
            g(&main, &["worktree", "add", "--detach", "-q", &lander.to_string_lossy(), "refs/heads/main"]);
            std::fs::write(lander.join("f"), text).unwrap();
            g(&lander, &["add", "-A"]);
            g(&lander, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", text]);
            let landed = g(&lander, &["rev-parse", "HEAD"]);
            g(&main, &["update-ref", "-m", "sandbar land other", "refs/heads/main", &landed, tips.last().unwrap()]);
            g(&main, &["worktree", "remove", "--force", &lander.to_string_lossy()]);
            tips.push(g(&main, &["rev-parse", "refs/heads/main"]));
        }
        let wt = d.join("runs").join("t").join("app");
        std::fs::create_dir_all(wt.parent().unwrap()).unwrap();
        g(&main, &["worktree", "add", "--detach", "-q", &wt.to_string_lossy(), &base]);
        (main, d, tips, base, wt.to_string_lossy().into_owned())
    }

    fn target_for(worktree: &str, base: &str) -> RepoTarget {
        RepoTarget { id: "app".into(), branch: "main".into(), mode: "fast-forward".into(), base_commit: base.to_owned(), worktree: worktree.to_owned() }
    }

    #[test]
    fn a_checkout_three_landings_back_with_an_untracked_file_is_refreshed_to_the_tip() {
        let (main, d, tips, base, wt) = main_checkout_three_landings_back("checkout-three-back");
        let g = |a: &[&str]| crate::project::git(&main, a).unwrap();
        assert_eq!(g(&["rev-parse", "HEAD"]), tips[3], "HEAD follows the branch through its symbolic ref");
        assert!(g(&["status", "--porcelain"]).starts_with("M  f"), "precondition of the bug: the branch's own work as a staged reversion; got {:?}", g(&["status", "--porcelain"]));
        std::fs::write(main.join("notes"), "mine").unwrap();
        let refreshed = refresh_main_checkout_from(&target_for(&wt, &base), &tips[3], "main", None);
        assert!(refreshed.note.contains("refreshed to"), "{}", refreshed.note);
        assert!(!refreshed.note.contains("NOT refreshed"), "{}", refreshed.note);
        assert_eq!(std::fs::read_to_string(main.join("f")).unwrap(), "three", "the working tree has the branch tip's file");
        assert_eq!(g(&["status", "--porcelain"]), "?? notes", "the stale reversion is gone and the untracked file is where it was");
        assert_eq!(std::fs::read_to_string(main.join("notes")).unwrap(), "mine");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_checkout_left_alone_says_how_many_landings_it_is_behind() {
        let (main, d, tips, base, wt) = main_checkout_three_landings_back("checkout-behind");
        std::fs::write(main.join("f"), "mine").unwrap();
        let refreshed = refresh_main_checkout_from(&target_for(&wt, &base), &tips[3], "main", None);
        assert!(refreshed.note.contains("left alone: the checkout has uncommitted work"), "{}", refreshed.note);
        assert!(refreshed.note.contains("the checkout is 3 landing(s) behind"), "{}", refreshed.note);
        assert!(refreshed.note.contains("main checkout NOT refreshed: the checkout has uncommitted work"), "{}", refreshed.note);
        assert!(refreshed.note.contains("reset --hard main"), "{}", refreshed.note);
        assert_eq!(refreshed.behind, Some(3), "the index names the tip three landings back");
        assert_eq!(std::fs::read_to_string(main.join("f")).unwrap(), "mine", "the person's edit is untouched");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_checkout_left_alone_says_how_far_behind_it_is_when_the_person_s_own_work_is_staged() {
        let (main, d, tips, base, wt) = main_checkout_three_landings_back("checkout-behind-staged");
        let g = |a: &[&str]| crate::project::git(&main, a).unwrap();
        std::fs::write(main.join("g"), "mine").unwrap();
        g(&["add", "g"]);
        let status = g(&["status", "--porcelain"]);
        assert!(status.contains("M  f") && status.contains("A  g"), "precondition: the branch's own reversion and the person's own file; got {status:?}");
        let refreshed = refresh_main_checkout_from(&target_for(&wt, &base), &tips[3], "main", None);
        assert!(refreshed.note.contains("left alone: the checkout has uncommitted work (staged changes)"), "{}", refreshed.note);
        assert!(refreshed.note.contains("the checkout is 3 landing(s) behind"), "{}", refreshed.note);
        assert!(refreshed.note.contains("main checkout NOT refreshed: the checkout has uncommitted work (staged changes); the checkout is 3 landing(s) behind"), "{}", refreshed.note);
        assert_eq!(refreshed.behind, Some(3), "the index is the tip three landings back plus the person's own file");
        assert_eq!(landings_behind(&main, "main", &tips[3]), Some(3), "sandbar status reads the same distance");
        let warning = checkout_warning("p", "app", &main, "main", &tips[3], &tips[3], &status, landings_behind(&main, "main", &tips[3])).unwrap();
        assert!(warning.contains("the checkout is 3 landing(s) behind"), "{warning}");
        assert_eq!(std::fs::read_to_string(main.join("g")).unwrap(), "mine", "the person's own file is untouched");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_staged_edit_of_the_only_path_the_landings_changed_is_placed_nowhere_and_no_number_is_said() {
        let (main, d, tips, base, wt) = main_checkout_three_landings_back("checkout-behind-staged-edit");
        let g = |a: &[&str]| crate::project::git(&main, a).unwrap();
        std::fs::write(main.join("f"), "mine").unwrap();
        g(&["add", "f"]);
        let refreshed = refresh_main_checkout_from(&target_for(&wt, &base), &tips[3], "main", None);
        assert!(refreshed.note.contains("left alone: the checkout has uncommitted work (staged changes)"), "{}", refreshed.note);
        assert!(!refreshed.note.contains("landing(s) behind"), "the person's own content on every path the landings changed names no tip: {}", refreshed.note);
        assert_eq!(refreshed.behind, None);
        assert_eq!(landings_behind(&main, "main", &tips[3]), None);
        assert_eq!(std::fs::read_to_string(main.join("f")).unwrap(), "mine", "the person's edit is untouched");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn landings_that_only_added_paths_count_as_behind_when_the_person_s_own_work_is_staged() {
        let d = crate::test_dir("checkout-behind-added");
        std::fs::create_dir_all(&d).unwrap();
        let g = |dir: &Path, a: &[&str]| crate::project::git(dir, a).unwrap();
        let main = d.join("app");
        std::fs::create_dir_all(&main).unwrap();
        g(&main, &["init", "-q", "-b", "main"]);
        std::fs::write(main.join("f"), "zero").unwrap();
        g(&main, &["add", "-A"]);
        g(&main, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "zero"]);
        let base = g(&main, &["rev-parse", "HEAD"]);
        let lander = d.join("lander");
        let mut tips = vec![base.clone()];
        for name in ["a", "b"] {
            g(&main, &["worktree", "add", "--detach", "-q", &lander.to_string_lossy(), "refs/heads/main"]);
            std::fs::write(lander.join(name), name).unwrap();
            g(&lander, &["add", "-A"]);
            g(&lander, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", name]);
            let landed = g(&lander, &["rev-parse", "HEAD"]);
            g(&main, &["update-ref", "-m", "sandbar land other", "refs/heads/main", &landed, tips.last().unwrap()]);
            g(&main, &["worktree", "remove", "--force", &lander.to_string_lossy()]);
            tips.push(g(&main, &["rev-parse", "refs/heads/main"]));
        }
        let wt = d.join("runs").join("t").join("app");
        std::fs::create_dir_all(wt.parent().unwrap()).unwrap();
        g(&main, &["worktree", "add", "--detach", "-q", &wt.to_string_lossy(), &base]);
        std::fs::write(main.join("g"), "mine").unwrap();
        g(&main, &["add", "g"]);
        let status = g(&main, &["status", "--porcelain"]);
        assert!(status.contains("D  a") && status.contains("D  b") && status.contains("A  g"), "precondition: the branch's added paths as staged deletions and the person's own file; got {status:?}");
        let refreshed = refresh_main_checkout_from(&target_for(&wt.to_string_lossy(), &base), &tips[2], "main", None);
        assert!(refreshed.note.contains("left alone: the checkout has uncommitted work (staged changes)"), "{}", refreshed.note);
        assert!(refreshed.note.contains("the checkout is 2 landing(s) behind"), "{}", refreshed.note);
        assert_eq!(refreshed.behind, Some(2));
        assert_eq!(landings_behind(&main, "main", &tips[2]), Some(2));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn sandbar_status_reads_the_same_distance_and_an_untracked_file_alone_is_no_warning() {
        let (main, d, tips, _, _) = main_checkout_three_landings_back("checkout-status");
        let g = |a: &[&str]| crate::project::git(&main, a).unwrap();
        assert_eq!(landings_behind(&main, "main", &tips[3]), Some(3), "the index names the tip three landings back");
        let status = g(&["status", "--porcelain", "--untracked-files=no"]);
        assert!(status.starts_with("M  f"), "precondition: the stale index; got {status:?}");
        let warning = checkout_warning("p", "app", &main, "main", &tips[3], &tips[3], &status, landings_behind(&main, "main", &tips[3])).unwrap();
        assert!(warning.contains("the checkout is 3 landing(s) behind") && warning.contains("git -C "), "{warning}");
        let _ = std::fs::remove_dir_all(d);

        let (main, d, landed, tj) = repo_with_worktree();
        refresh_main_checkout(&target_of(&tj), &landed, "main");
        std::fs::write(main.join("notes"), "mine").unwrap();
        let tracked = crate::project::git(&main, &["status", "--porcelain", "--untracked-files=no"]).unwrap();
        assert_eq!(tracked, "", "an untracked file is not the branch's state");
        assert_eq!(landings_behind(&main, "main", &landed), None, "the checkout is at the tip");
        assert_eq!(checkout_warning("p", "app", &main, "main", &landed, &landed, &tracked, None), None);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_two_commit_landing_is_refreshed_from_the_previous_tip_not_the_parent() {
        let (main, d, landed, tj, base, parent) = repo_with_worktree_after_two_commits();
        let t = target_of(&tj);
        assert_eq!(t.base_commit, base);
        assert_ne!(parent, base);
        assert_eq!(first_parent(&main, &landed).as_deref(), Some(parent.as_str()));
        assert!(crate::project::git(&main, &["diff", "--cached", "--quiet", &parent, "--"]).is_err());
        assert!(crate::project::git(&main, &["diff", "--cached", "--quiet", &base, "--"]).is_ok());
        let refreshed = refresh_main_checkout_from(&t, &landed, "main", Some(&base));
        assert!(refreshed.note.contains("refreshed to"), "{}", refreshed.note);
        assert!(!refreshed.note.contains("NOT refreshed"), "{}", refreshed.note);
        assert_eq!(crate::project::git(&main, &["rev-parse", "HEAD"]).unwrap(), landed);
        assert_eq!(std::fs::read_to_string(main.join("f")).unwrap(), "three", "the working tree has the landed file");
        assert_eq!(crate::project::git(&main, &["status", "--porcelain"]).unwrap(), "", "nothing staged, nothing modified");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_two_commit_landing_finds_the_previous_tip_from_the_branch_reflog_too() {
        let (main, d, landed, tj, _, _) = repo_with_worktree_after_two_commits();
        let note = refresh_main_checkout(&target_of(&tj), &landed, "main");
        assert!(note.contains("refreshed to"), "{note}");
        assert_eq!(crate::project::git(&main, &["rev-parse", "HEAD"]).unwrap(), landed);
        assert_eq!(std::fs::read_to_string(main.join("f")).unwrap(), "three");
        assert_eq!(crate::project::git(&main, &["status", "--porcelain"]).unwrap(), "");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_checkout_left_unrefreshed_carries_the_actionable_warning() {
        assert!(!checkout_differs_from_tip("tip", "tip", ""));
        assert!(checkout_differs_from_tip("old", "tip", ""));
        assert!(checkout_differs_from_tip("tip", "tip", "M  f\n"));
        let warning = checkout_warning("p", "app", Path::new("/w/app"), "main", "tip", "tip", "M  f\n", Some(2)).unwrap();
        assert!(warning.contains("main checkout for p/app") && warning.contains("differs from main tip"), "{warning}");
        assert!(warning.contains("the checkout is 2 landing(s) behind"), "{warning}");
        assert!(warning.contains("git -C /w/app reset --hard main"), "{warning}");
        assert_eq!(checkout_warning("p", "app", Path::new("/w/app"), "main", "tip", "tip", "", None), None);
    }

    #[test]
    fn after_a_rebase_the_previous_tip_is_the_parent_not_the_base() {
        let (main, d, landed, tj, base, parent) = repo_with_worktree_after_a_rebase();
        let t = target_of(&tj);
        assert_eq!(t.base_commit, base);
        assert_ne!(parent, base);
        assert_eq!(first_parent(&main, &landed).as_deref(), Some(parent.as_str()));
        assert!(crate::project::git(&main, &["diff", "--quiet", &base, "--"]).is_err(), "the checkout's old tree is not the original base");
        let note = refresh_main_checkout(&t, &landed, "main");
        assert!(note.contains("refreshed to"), "{note}");
        assert_eq!(crate::project::git(&main, &["rev-parse", "HEAD"]).unwrap(), landed);
        assert_eq!(std::fs::read_to_string(main.join("f")).unwrap(), "two", "the working tree has the landed file");
        assert_eq!(crate::project::git(&main, &["status", "--porcelain"]).unwrap(), "", "nothing staged, nothing modified");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_root_landed_commit_still_uses_the_base_as_the_previous_tip() {
        let (main, d, landed, tj) = repo_with_worktree_and_a_root_landed_commit();
        let note = refresh_main_checkout(&target_of(&tj), &landed, "main");
        assert!(note.contains("refreshed to"), "{note}");
        assert_eq!(crate::project::git(&main, &["rev-parse", "HEAD"]).unwrap(), landed);
        assert_eq!(std::fs::read_to_string(main.join("f")).unwrap(), "two");
        assert_eq!(crate::project::git(&main, &["status", "--porcelain"]).unwrap(), "");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_clean_main_checkout_on_the_branch_is_fast_forwarded() {
        let (main, d, landed, tj) = repo_with_worktree();
        let t = target_of(&tj);
        let note = refresh_main_checkout(&t, &landed, "main");
        assert!(note.contains("refreshed to"), "{note}");
        assert_eq!(crate::project::git(&main, &["rev-parse", "HEAD"]).unwrap(), landed);
        assert_eq!(std::fs::read_to_string(main.join("f")).unwrap(), "two", "the working tree has the landed file");
        assert_eq!(crate::project::git(&main, &["status", "--porcelain"]).unwrap(), "", "nothing staged, nothing modified");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_dirty_main_checkout_is_left_alone_and_says_so() {
        let (main, d, landed, tj) = repo_with_worktree();
        std::fs::write(main.join("f"), "uncommitted").unwrap();
        let note = refresh_main_checkout(&target_of(&tj), &landed, "main");
        assert!(note.contains("left alone: the checkout has uncommitted work") && note.contains("staged and unstaged changes"), "{note}");
        assert!(note.contains("main checkout NOT refreshed: the checkout has uncommitted work"), "{note}");
        assert!(note.contains("reset --hard main"), "{note}");
        assert_eq!(std::fs::read_to_string(main.join("f")).unwrap(), "uncommitted", "uncommitted work is untouched");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_staged_change_of_the_user_s_own_is_left_alone() {
        let (main, d, landed, tj) = repo_with_worktree();
        std::fs::write(main.join("g"), "mine").unwrap();
        crate::project::git(&main, &["add", "g"]).unwrap();
        let note = refresh_main_checkout(&target_of(&tj), &landed, "main");
        assert!(note.contains("uncommitted work") && note.contains("staged"), "{note}");
        assert!(main.join("g").exists());
        assert_eq!(crate::project::git(&main, &["status", "--porcelain"]).unwrap(), "M  f\nA  g", "the person's staged file is still staged");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn an_untracked_file_does_not_hold_the_refresh_back() {
        let (main, d, landed, tj) = repo_with_worktree();
        std::fs::write(main.join("notes"), "mine").unwrap();
        let refreshed = refresh_main_checkout_from(&target_of(&tj), &landed, "main", None);
        assert!(refreshed.note.contains("refreshed to"), "{}", refreshed.note);
        assert_eq!(std::fs::read_to_string(main.join("notes")).unwrap(), "mine", "the untracked file is untouched");
        assert_eq!(crate::project::git(&main, &["status", "--porcelain"]).unwrap(), "?? notes", "the stale reversion is gone; the untracked file is where it was");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_refresh_does_not_overwrite_an_untracked_file_the_branch_now_tracks() {
        let d = crate::test_dir("checkout-untracked-collision");
        std::fs::create_dir_all(&d).unwrap();
        let g = |dir: &Path, a: &[&str]| crate::project::git(dir, a).unwrap();
        let main = d.join("app");
        std::fs::create_dir_all(&main).unwrap();
        g(&main, &["init", "-q", "-b", "main"]);
        std::fs::write(main.join("f"), "one").unwrap();
        g(&main, &["add", "-A"]);
        g(&main, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
        let base = g(&main, &["rev-parse", "HEAD"]);
        let lander = d.join("lander");
        g(&main, &["worktree", "add", "--detach", "-q", &lander.to_string_lossy(), &base]);
        std::fs::write(lander.join("g"), "landed version\n").unwrap();
        g(&lander, &["add", "-A"]);
        g(&lander, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "adds g"]);
        let landed = g(&lander, &["rev-parse", "HEAD"]);
        g(&main, &["update-ref", "-m", "sandbar land other", "refs/heads/main", &landed, &base]);
        std::fs::write(main.join("draft.txt"), "my own notes\n").unwrap();
        std::fs::write(main.join("g"), "the person's own g\n").unwrap();
        assert_eq!(g(&main, &["status", "--porcelain"]), "D  g\n?? draft.txt\n?? g", "precondition: the branch's own g as a staged deletion beside the person's untracked g");
        let target = target_for(&lander.to_string_lossy(), &base);
        let left = refresh_main_checkout_from(&target, &landed, "main", None);
        assert!(left.note.contains("left alone") && left.note.contains("now tracks a path: g"), "{}", left.note);
        assert!(left.note.contains("main checkout NOT refreshed"), "{}", left.note);
        assert!(left.note.contains("the checkout is 1 landing(s) behind"), "{}", left.note);
        assert!(!left.note.contains("reset --hard"), "the remedy must not be the command that writes over the person's file: {}", left.note);
        assert_eq!(left.behind, Some(1));
        assert_eq!(std::fs::read_to_string(main.join("g")).unwrap(), "the person's own g\n", "the person's file is not overwritten by the landed one");
        assert_eq!(std::fs::read_to_string(main.join("draft.txt")).unwrap(), "my own notes\n");
        std::fs::remove_file(main.join("g")).unwrap();
        let refreshed = refresh_main_checkout_from(&target, &landed, "main", None);
        assert!(refreshed.note.contains("refreshed to"), "the same checkout refreshes once nothing sits where the branch tracks a path: {}", refreshed.note);
        assert_eq!(std::fs::read_to_string(main.join("g")).unwrap(), "landed version\n");
        assert_eq!(std::fs::read_to_string(main.join("draft.txt")).unwrap(), "my own notes\n", "the non-colliding untracked file is still there");
        assert_eq!(g(&main, &["status", "--porcelain"]), "?? draft.txt");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_checkout_with_an_unmerged_index_is_left_alone_as_uncommitted_work() {
        let (main, d, landed, tj) = repo_with_worktree();
        let t = target_of(&tj);
        let wt = PathBuf::from(&t.worktree);
        let g = |a: &[&str]| crate::project::git(&main, a).unwrap();
        std::fs::write(wt.join("f"), "three").unwrap();
        crate::project::git(&wt, &["add", "-A"]).unwrap();
        crate::project::git(&wt, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "three"]).unwrap();
        let theirs = crate::project::git(&wt, &["rev-parse", "HEAD"]).unwrap();
        g(&["read-tree", "-u", "--reset", &landed]);
        g(&["read-tree", "-m", &t.base_commit, &landed, &theirs]);
        assert!(g(&["status", "--porcelain"]).contains("U"), "precondition: the index holds both sides of f; got {:?}", g(&["status", "--porcelain"]));
        let left = refresh_main_checkout_from(&t, &landed, "main", None);
        assert!(left.note.contains("left alone: the checkout has uncommitted work"), "{}", left.note);
        assert!(left.note.contains("main checkout NOT refreshed"), "{}", left.note);
        assert!(!left.note.contains("refreshed to"), "{}", left.note);
        assert_eq!(std::fs::read_to_string(main.join("f")).unwrap(), "two", "the working tree is not written over");
        assert!(!g(&["ls-files", "-u"]).is_empty(), "the index still holds the unmerged paths");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_refresh_does_not_overwrite_an_ignored_file_or_a_path_beside_one_the_branch_tracks() {
        let d = crate::test_dir("checkout-untracked-beside");
        std::fs::create_dir_all(&d).unwrap();
        let g = |dir: &Path, a: &[&str]| crate::project::git(dir, a).unwrap();
        let main = d.join("app");
        std::fs::create_dir_all(&main).unwrap();
        g(&main, &["init", "-q", "-b", "main"]);
        std::fs::write(main.join("f"), "one").unwrap();
        std::fs::write(main.join(".gitignore"), "h\nscratch\n").unwrap();
        g(&main, &["add", "-A"]);
        g(&main, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
        let base = g(&main, &["rev-parse", "HEAD"]);
        let lander = d.join("lander");
        g(&main, &["worktree", "add", "--detach", "-q", &lander.to_string_lossy(), &base]);
        std::fs::create_dir_all(lander.join("d")).unwrap();
        std::fs::write(lander.join("h"), "landed h\n").unwrap();
        std::fs::write(lander.join("d").join("x"), "landed d/x\n").unwrap();
        std::fs::write(lander.join("e"), "landed e\n").unwrap();
        g(&lander, &["add", "-f", "-A"]);
        g(&lander, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "adds h, d/x and e"]);
        let landed = g(&lander, &["rev-parse", "HEAD"]);
        g(&main, &["update-ref", "-m", "sandbar land other", "refs/heads/main", &landed, &base]);
        let target = target_for(&lander.to_string_lossy(), &base);

        std::fs::write(main.join("h"), "the person's ignored h\n").unwrap();
        assert!(crate::project::git(&main, &["check-ignore", "h"]).is_ok(), "precondition: h is ignored in the checkout, so git status does not show it");
        let left = refresh_main_checkout_from(&target, &landed, "main", None);
        assert!(left.note.contains("left alone") && left.note.contains("now tracks a path: h"), "{}", left.note);
        assert!(left.note.contains("main checkout NOT refreshed") && left.note.contains("the checkout is 1 landing(s) behind"), "{}", left.note);
        assert_eq!(std::fs::read_to_string(main.join("h")).unwrap(), "the person's ignored h\n", "an ignored file is a file of the person's too");

        std::fs::remove_file(main.join("h")).unwrap();
        std::fs::write(main.join("d"), "the person's own d\n").unwrap();
        let left = refresh_main_checkout_from(&target, &landed, "main", None);
        assert!(left.note.contains("now tracks a path: d"), "a file where the branch tracks a directory: {}", left.note);
        assert_eq!(std::fs::read_to_string(main.join("d")).unwrap(), "the person's own d\n");

        std::fs::remove_file(main.join("d")).unwrap();
        std::fs::create_dir_all(main.join("e")).unwrap();
        std::fs::write(main.join("e").join("z"), "the person's own e/z\n").unwrap();
        let left = refresh_main_checkout_from(&target, &landed, "main", None);
        assert!(left.note.contains("now tracks a path: e/z"), "a file under a path the branch tracks as a file: {}", left.note);
        assert_eq!(std::fs::read_to_string(main.join("e").join("z")).unwrap(), "the person's own e/z\n");
        assert_eq!(g(&main, &["rev-parse", "HEAD"]), landed, "nothing moved");

        std::fs::remove_dir_all(main.join("e")).unwrap();
        std::fs::write(main.join("notes"), "mine\n").unwrap();
        std::fs::write(main.join("scratch"), "mine too\n").unwrap();
        let refreshed = refresh_main_checkout_from(&target, &landed, "main", None);
        assert!(refreshed.note.contains("refreshed to"), "{}", refreshed.note);
        assert_eq!(std::fs::read_to_string(main.join("notes")).unwrap(), "mine\n");
        assert_eq!(std::fs::read_to_string(main.join("scratch")).unwrap(), "mine too\n", "an ignored file the branch does not track is left where it is");
        assert_eq!(std::fs::read_to_string(main.join("h")).unwrap(), "landed h\n");
        assert_eq!(std::fs::read_to_string(main.join("d").join("x")).unwrap(), "landed d/x\n");
        assert_eq!(std::fs::read_to_string(main.join("e")).unwrap(), "landed e\n");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_second_refresh_is_a_no_op() {
        let (_, d, landed, tj) = repo_with_worktree();
        refresh_main_checkout(&target_of(&tj), &landed, "main");
        assert!(refresh_main_checkout(&target_of(&tj), &landed, "main").contains("already at"));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_main_checkout_that_is_already_at_the_tip_with_an_untracked_file_says_already_at() {
        let (main, d, landed, tj) = repo_with_worktree();
        refresh_main_checkout(&target_of(&tj), &landed, "main");
        std::fs::write(main.join("notes"), "mine").unwrap();
        let note = refresh_main_checkout(&target_of(&tj), &landed, "main");
        assert!(note.contains("already at"), "{note}");
        assert!(!note.contains("NOT refreshed"), "{note}");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_main_checkout_on_another_branch_is_left_alone() {
        let (main, d, landed, tj) = repo_with_worktree();
        crate::project::git(&main, &["checkout", "-q", "-b", "elsewhere"]).unwrap();
        let left = refresh_main_checkout_from(&target_of(&tj), &landed, "main", None);
        assert!(left.note.contains("not on branch main") && left.note.contains("on branch elsewhere"), "{}", left.note);
        assert!(!left.note.contains("main checkout NOT refreshed") && !left.note.contains("reset --hard"), "a checkout that does not hold the branch that moved is no refusal and gets no remedy: {}", left.note);
        assert_eq!(left.outcome, CheckoutOutcome::NotOnBranch);
        assert_eq!(left.behind, None);
        let _ = std::fs::remove_dir_all(d);
    }
