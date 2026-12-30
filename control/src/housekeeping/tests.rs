use super::*;

fn worktree(tag: &str) -> (PathBuf, PathBuf) {
    let d = crate::test_dir(tag);
    let wt = d.join("wt");
    std::fs::create_dir_all(wt.join("ui/target/release")).unwrap();
    std::fs::write(wt.join("ui/target/release/built"), "the front-end's release build\n").unwrap();
    (d, wt)
}

fn held(dir: &Path, name: &str) -> PathBuf {
    let other = dir.join("runs").join(name);
    std::fs::create_dir_all(&other).unwrap();
    other
}

#[test]
fn a_run_alone_removes_the_build_output_at_its_end_and_leaves_no_marker_lock_or_trash() {
    let (d, wt) = worktree("housekeeping-alone");
    let dir = wt.join("target/.verify-housekeeping");
    let run = Housekeeping::start(&wt);
    let mine = run.mine.clone().expect("the run holds the worktree");
    assert!(mine.starts_with(dir.join("runs")) && mine.is_dir(), "{}", mine.display());
    assert_eq!(holders(&dir), vec![mine.clone()], "its marker is the one holder");
    run.finish(&[wt.join("ui/target")]);
    assert!(!wt.join("ui/target").exists(), "the last holder removes the front-end's build");
    assert!(holders(&dir).is_empty(), "no marker is left behind: {:?}", holders(&dir));
    assert!(!dir.join("clean").exists(), "the lock is let go");
    let left: Vec<String> = std::fs::read_dir(wt.join("target")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert!(!left.iter().any(|n| n.starts_with(".verify-trash")), "the trash is removed once the lock is let go: {left:?}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_run_that_is_not_the_last_holder_removes_nothing() {
    let (d, wt) = worktree("housekeeping-other-holder");
    let dir = wt.join("target/.verify-housekeeping");
    let other = held(&dir, "run.gate");
    let run = Housekeeping::start(&wt);
    run.finish(&[wt.join("ui/target")]);
    assert!(wt.join("ui/target/release/built").exists(), "another run still builds in this worktree: nothing is removed under it");
    assert_eq!(holders(&dir), vec![other], "the other run's marker is not this run's to remove");
    assert!(!dir.join("clean").exists(), "the lock is let go");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn an_attempt_that_ends_under_the_attempt_started_after_it_leaves_the_tree_to_that_one() {
    let (d, wt) = worktree("housekeeping-attempt-again");
    let dir = wt.join("target/.verify-housekeeping");
    let first = Housekeeping::start(&wt);
    let second = Housekeeping::start(&wt);
    first.finish(&[wt.join("ui/target")]);
    assert!(wt.join("ui/target/release/built").exists(), "the attempt that lost its heartbeat removes nothing the next one builds in (261221-gqfN)");
    assert_eq!(holders(&dir), vec![second.mine.clone().unwrap()], "only the later attempt holds on");
    second.finish(&[wt.join("ui/target")]);
    assert!(!wt.join("ui/target").exists(), "the later attempt, alone at its end, removes the build");
    assert!(holders(&dir).is_empty());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_worktree_that_takes_no_marker_is_held_by_nothing_and_nothing_is_removed_at_the_end() {
    let (d, wt) = worktree("housekeeping-no-marker");
    std::fs::create_dir_all(wt.join("target")).unwrap();
    std::fs::write(wt.join("target/.verify-housekeeping"), "a file where the markers go\n").unwrap();
    let run = Housekeeping::start(&wt);
    assert!(run.mine.is_none(), "no marker could be made");
    run.finish(&[wt.join("ui/target")]);
    assert!(wt.join("ui/target/release/built").exists(), "a run that holds nothing removes nothing");
    let _ = std::fs::remove_dir_all(&d);
}
