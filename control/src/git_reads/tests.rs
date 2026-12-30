use super::*;

fn repo(tag: &str) -> PathBuf {
    let d = crate::test_dir(tag);
    std::fs::create_dir_all(&d).unwrap();
    let g = |a: &[&str]| crate::project::git(&d, a).unwrap();
    g(&["init", "-q", "-b", "main"]);
    std::fs::write(d.join("f"), "one\n").unwrap();
    g(&["add", "-A"]);
    g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
    d
}

fn commit(d: &Path, message: &str) {
    crate::project::git(d, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "--allow-empty", "-qm", message]).unwrap();
}

fn head(d: &Path) -> String {
    crate::project::git(d, &["rev-parse", "HEAD"]).unwrap()
}

const STATUS: [&str; 3] = ["--no-optional-locks", "status", "--porcelain"];

fn head_through_the_cache(d: &Path, runs: &std::cell::Cell<usize>) -> String {
    refs_text(d, &["rev-parse", "HEAD"], || {
        runs.set(runs.get() + 1);
        crate::project::git(d, &["rev-parse", "HEAD"])
    })
    .unwrap()
}

fn dirty_lines_through_the_cache(scope: Scope, d: &Path, busy: bool, now: Instant, runs: &std::cell::Cell<usize>) -> String {
    read(
        scope,
        Shape::Text,
        d,
        &STATUS,
        Some(!busy),
        now,
        || {
            runs.set(runs.get() + 1);
            crate::project::git(d, &STATUS)
        },
    )
    .unwrap()
}

#[test]
fn a_read_of_the_refs_runs_git_once_while_the_repository_stands_still_and_again_once_its_head_moves() {
    let d = repo("git-reads-refs");
    let runs = std::cell::Cell::new(0);
    let first = head_through_the_cache(&d, &runs);
    assert_eq!(first, head(&d));
    assert_eq!(head_through_the_cache(&d, &runs), first);
    assert_eq!(head_through_the_cache(&d, &runs), first);
    assert_eq!(runs.get(), 1);
    commit(&d, "two");
    let second = head_through_the_cache(&d, &runs);
    assert_eq!(runs.get(), 2);
    assert_eq!(second, head(&d));
    assert_ne!(second, first);
}

#[test]
fn a_new_ref_a_packed_ref_file_and_a_staged_file_each_count_as_a_moved_repository_but_an_edit_alone_does_not() {
    let d = repo("git-reads-stamp");
    let runs = std::cell::Cell::new(0);
    let first = head_through_the_cache(&d, &runs);
    std::fs::write(d.join("f"), "one, edited by hand\n").unwrap();
    assert_eq!(head_through_the_cache(&d, &runs), first);
    assert_eq!(runs.get(), 1, "a file edited in the working tree moves neither the refs nor HEAD");
    crate::project::git(&d, &["branch", "bot/Nightwatch"]).unwrap();
    assert_eq!(head_through_the_cache(&d, &runs), first);
    assert_eq!(runs.get(), 2, "a branch the bot pushed to is a ref the answers may depend on");
    crate::project::git(&d, &["pack-refs", "--all"]).unwrap();
    assert_eq!(head_through_the_cache(&d, &runs), first);
    assert_eq!(runs.get(), 3, "packing the refs rewrites where every ref is read from");
    crate::project::git(&d, &["add", "f"]).unwrap();
    assert_eq!(head_through_the_cache(&d, &runs), first);
    assert_eq!(runs.get(), 4, "a staged file rewrites the index");
}

#[test]
fn a_checked_out_branch_is_a_moved_repository_for_the_branch_itself() {
    let d = repo("git-reads-branch");
    let runs = std::cell::Cell::new(0);
    let branch = || {
        refs_text(&d, &["rev-parse", "--abbrev-ref", "HEAD"], || {
            runs.set(runs.get() + 1);
            crate::project::git(&d, &["rev-parse", "--abbrev-ref", "HEAD"])
        })
        .unwrap()
    };
    assert_eq!(branch(), "main");
    assert_eq!(branch(), "main");
    assert_eq!(runs.get(), 1);
    crate::project::git(&d, &["checkout", "-q", "-b", "bot/Orca"]).unwrap();
    assert_eq!(branch(), "bot/Orca");
    assert_eq!(runs.get(), 2);
}

#[test]
fn a_read_in_a_linked_worktree_follows_a_ref_that_moved_in_the_main_checkout() {
    let d = repo("git-reads-worktree");
    let wt = d.parent().unwrap().join(format!("{}-wt", d.file_name().unwrap().to_string_lossy()));
    crate::worktrees::create(&d, &wt, &head(&d)).unwrap();
    let runs = std::cell::Cell::new(0);
    let distance = || {
        refs_text(&wt, &["rev-list", "--left-right", "--count", "main...bot/Nightwatch"], || {
            runs.set(runs.get() + 1);
            crate::project::git(&wt, &["rev-list", "--left-right", "--count", "main...bot/Nightwatch"])
        })
        .unwrap()
    };
    crate::project::git(&d, &["branch", "bot/Nightwatch"]).unwrap();
    let first = distance();
    assert_eq!(first, "0\t0");
    assert_eq!(distance(), "0\t0");
    assert_eq!(runs.get(), 1);
    commit(&d, "two");
    assert_eq!(distance(), "1\t0");
    assert_eq!(runs.get(), 2, "a commit landed in the main checkout is seen from the worktree");
    crate::project::git(&d, &["checkout", "-q", "bot/Nightwatch"]).unwrap();
    commit(&d, "three");
    crate::project::git(&d, &["checkout", "-q", "main"]).unwrap();
    assert_eq!(distance(), "1\t1");
    assert_eq!(runs.get(), 3, "and so is a commit on the bot's branch");
}

#[test]
fn a_worktree_answer_is_kept_while_quiet_read_while_a_round_runs_and_read_once_more_when_the_round_is_over() {
    let d = repo("git-reads-worktree-scope");
    let runs = std::cell::Cell::new(0);
    let now = Instant::now();
    assert_eq!(dirty_lines_through_the_cache(Scope::Worktree, &d, false, now, &runs), "");
    assert_eq!(runs.get(), 1);
    std::fs::write(d.join("g"), "a round's work\n").unwrap();
    assert_eq!(dirty_lines_through_the_cache(Scope::Worktree, &d, false, now, &runs), "", "nothing runs in a quiet worktree, so the kept answer stands");
    assert_eq!(runs.get(), 1);
    assert_eq!(dirty_lines_through_the_cache(Scope::Worktree, &d, true, now, &runs), "?? g");
    assert_eq!(runs.get(), 2, "while a round runs every read is git's own");
    std::fs::write(d.join("h"), "the round's last edit, after the last poll\n").unwrap();
    assert_eq!(dirty_lines_through_the_cache(Scope::Worktree, &d, false, now, &runs), "?? g\n?? h");
    assert_eq!(runs.get(), 3, "an answer read while a round ran is never the quiet answer");
    assert_eq!(dirty_lines_through_the_cache(Scope::Worktree, &d, false, now, &runs), "?? g\n?? h");
    assert_eq!(runs.get(), 3);
    assert_eq!(dirty_lines_through_the_cache(Scope::Worktree, &d, false, now + Duration::from_secs(6 * 60), &runs), "?? g\n?? h");
    assert_eq!(runs.get(), 4, "after its long window a quiet worktree is read again");
}

#[test]
fn a_quiet_checkout_where_a_person_edits_a_file_is_read_again_once_its_answer_is_older_than_the_poll_window() {
    let d = repo("git-reads-checkout-scope");
    let runs = std::cell::Cell::new(0);
    let now = Instant::now();
    assert_eq!(dirty_lines_through_the_cache(Scope::Checkout, &d, false, now, &runs), "");
    assert_eq!(runs.get(), 1);
    std::fs::write(d.join("f"), "edited by hand\n").unwrap();
    assert_eq!(dirty_lines_through_the_cache(Scope::Checkout, &d, false, now + Duration::from_secs(CHECKOUT_QUIET_FOR.as_secs() - 1), &runs), "");
    assert_eq!(runs.get(), 1, "inside the window the kept answer stands");
    assert_eq!(dirty_lines_through_the_cache(Scope::Checkout, &d, false, now + CHECKOUT_QUIET_FOR + Duration::from_secs(1), &runs), "M f");
    assert_eq!(runs.get(), 2, "past the window git reads the checkout again");
}

#[test]
fn a_staged_file_brings_a_quiet_checkout_back_to_git_at_once() {
    let d = repo("git-reads-index");
    let runs = std::cell::Cell::new(0);
    let now = Instant::now();
    assert_eq!(dirty_lines_through_the_cache(Scope::Checkout, &d, false, now, &runs), "");
    std::fs::write(d.join("f"), "edited by hand\n").unwrap();
    crate::project::git(&d, &["add", "f"]).unwrap();
    assert_eq!(dirty_lines_through_the_cache(Scope::Checkout, &d, false, now, &runs), "M  f");
    assert_eq!(runs.get(), 2, "the index moved, so the answer is read again without waiting");
}

#[test]
fn the_oldest_answers_are_dropped_once_the_cache_holds_too_much() {
    let d = repo("git-reads-eviction");
    let runs = std::cell::Cell::new(0);
    let now = Instant::now();
    let base = now - Duration::from_secs(5 * 60);
    let answer = |at: Instant, arg: String| {
        read(Scope::Refs, Shape::Text, &d, &["rev-parse", &arg], None, at, || {
            runs.set(runs.get() + 1);
            Ok(arg.clone())
        })
        .unwrap()
    };
    let first = answer(base, "first".to_owned());
    for i in 1..=ENTRIES_AT_MOST + 1 {
        answer(base + Duration::from_millis(i as u64), format!("read-{i}"));
    }
    assert_eq!(runs.get(), ENTRIES_AT_MOST + 2);
    assert_eq!(answer(now, "first".to_owned()), first);
    assert_eq!(runs.get(), ENTRIES_AT_MOST + 3, "the oldest answer was dropped for the newer ones");
    answer(now, format!("read-{}", ENTRIES_AT_MOST + 1));
    assert_eq!(runs.get(), ENTRIES_AT_MOST + 3, "the newest answer is still kept");
}

#[test]
fn a_raw_answer_and_a_trimmed_answer_of_the_same_read_are_two_answers() {
    let d = repo("git-reads-shapes");
    let runs = std::cell::Cell::new(0);
    let raw = |runs: &std::cell::Cell<usize>| {
        refs_raw(&d, &["rev-parse", "HEAD"], || {
            runs.set(runs.get() + 1);
            Ok(format!("{}\n", head(&d)))
        })
        .unwrap()
    };
    assert_eq!(raw(&runs), format!("{}\n", head(&d)));
    assert_eq!(head_through_the_cache(&d, &runs), head(&d));
    assert_eq!(runs.get(), 2, "git's stdout as it came and its trimmed text are not one answer");
    assert_eq!(raw(&runs), format!("{}\n", head(&d)));
    assert_eq!(head_through_the_cache(&d, &runs), head(&d));
    assert_eq!(runs.get(), 2, "and each is kept on its own");
}

#[test]
fn a_read_git_failed_is_never_the_kept_answer() {
    let d = repo("git-reads-failure");
    let runs = std::cell::Cell::new(0);
    let first = refs_text(&d, &["rev-parse", "HEAD"], || {
        runs.set(runs.get() + 1);
        anyhow::bail!("cannot run git: Resource temporarily unavailable")
    });
    assert!(first.is_err());
    assert_eq!(git_runs_in(&d), 0);
    let second = head_through_the_cache(&d, &runs);
    assert_eq!(second, head(&d));
    assert_eq!(git_runs_in(&d), 1);
}

#[test]
fn two_checkouts_keep_two_answers_and_two_arguments_are_two_reads() {
    let a = repo("git-reads-two-a");
    let b = repo("git-reads-two-b");
    commit(&b, "only here");
    let runs = std::cell::Cell::new(0);
    let (first, second) = (head_through_the_cache(&a, &runs), head_through_the_cache(&b, &runs));
    assert_ne!(first, second);
    assert_eq!((git_runs_in(&a), git_runs_in(&b)), (1, 1));
    let branch = refs_text(&a, &["rev-parse", "--abbrev-ref", "HEAD"], || crate::project::git(&a, &["rev-parse", "--abbrev-ref", "HEAD"])).unwrap();
    assert_eq!(branch, "main");
    assert_eq!(git_runs_in(&a), 2);
    assert_eq!(head_through_the_cache(&a, &runs), first);
    assert_eq!(git_runs_in(&a), 2);
}

fn ref_text_cached(d: &Path, spec: &str) -> Option<String> {
    refs_text(d, &["rev-parse", spec], || crate::project::git(d, &["rev-parse", spec])).ok()
}

#[test]
fn a_stamp_moves_when_an_existing_loose_ref_is_rewritten_in_place_and_when_packed_refs_move() {
    let d = repo("git-reads-stamp-loose-rewrite");
    crate::project::git(&d, &["branch", "bot/nightwatch", &head(&d)]).unwrap();
    let first = super::stamp_of(&d);
    commit(&d, "second");
    let second_commit = head(&d);
    crate::project::git(&d, &["reset", "-q", "--hard", "HEAD~1"]).unwrap();
    let refs_dir = d.join(".git/refs/heads/bot");
    let dir_mtime_before = std::fs::metadata(&refs_dir).unwrap().modified().unwrap();
    std::fs::write(refs_dir.join("nightwatch"), format!("{second_commit}\n")).unwrap();
    assert_eq!(std::fs::metadata(&refs_dir).unwrap().modified().unwrap(), dir_mtime_before, "an in-place file rewrite leaves the directory mtime alone");
    let after_rewrite = super::stamp_of(&d);
    assert_ne!(after_rewrite, first, "rewriting an existing loose ref changes the stamp");
    assert_eq!(ref_text_cached(&d, "refs/heads/bot/nightwatch").as_deref(), Some(second_commit.as_str()), "the cached refs answer sees the rewrite");

    commit(&d, "third");
    let third = head(&d);
    crate::project::git(&d, &["update-ref", "refs/heads/bot/nightwatch", &third]).unwrap();
    assert_ne!(super::stamp_of(&d), after_rewrite, "git update-ref changes the stamp");
    assert_eq!(ref_text_cached(&d, "refs/heads/bot/nightwatch").as_deref(), Some(third.as_str()));

    crate::project::git(&d, &["pack-refs", "--all"]).unwrap();
    let packed = super::stamp_of(&d);
    std::fs::write(d.join(".git/packed-refs"), format!("# pack-refs with: peeled fully-peeled sorted\n{second_commit} refs/heads/bot/nightwatch\n")).unwrap();
    assert_ne!(super::stamp_of(&d), packed, "packed-refs content changes the stamp");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_stamp_moves_on_a_new_branch_or_head_move_but_ignores_deep_unrelated_ref_trees() {
    let d = repo("git-reads-stamp-shallow");
    let base = super::stamp_of(&d);
    crate::project::git(&d, &["branch", "bot/fresh", &head(&d)]).unwrap();
    let with_branch = super::stamp_of(&d);
    assert_ne!(with_branch, base, "a new branch moves the stamp");

    let mut dir = d.join(".git/refs/remotes/origin");
    for level in 0..12 {
        dir = dir.join(format!("level-{level}"));
    }
    std::fs::create_dir_all(&dir).unwrap();
    for i in 0..400 {
        std::fs::write(dir.join(format!("ref-{i}")), "0000000000000000000000000000000000000000\n").unwrap();
    }
    let with_deep_tree = super::stamp_of(&d);
    for i in 0..200 {
        std::fs::write(dir.join(format!("more-{i}")), "1111111111111111111111111111111111111111\n").unwrap();
    }
    std::fs::create_dir_all(dir.join("deeper-and-deeper")).unwrap();
    assert_eq!(super::stamp_of(&d), with_deep_tree, "files added deep inside refs/remotes neither change the stamp nor force a deep walk");

    std::fs::write(d.join(".git/HEAD"), "ref: refs/heads/bot/fresh\n").unwrap();
    assert_ne!(super::stamp_of(&d), with_branch, "moving HEAD moves the stamp");
    let _ = std::fs::remove_dir_all(&d);
}
