use super::*;
use crate::builtin::host_command::kill_process_group;
use crate::builtin::{HOST_SUITES, NOT_RUN, RepoDiff, run_host_suite};
use sandbar_agent::sweep::{TURN_VAR, TurnSweep};
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::process::{Child, Command, Stdio};
use std::thread;

const TICKS_LONG: &str = "200";
const TICKS_SHORT: &str = "30";
const FINGERPRINT: &str = "target/release/.fingerprint/unit-e66fde40c15aef0a/invoked.timestamp";

const BUILD: &str = r#"#!/bin/sh
mkdir -p target/release/.fingerprint/unit-e66fde40c15aef0a
printf 'x' > target/release/.fingerprint/unit-e66fde40c15aef0a/invoked.timestamp
object=target/release/obj.$$.rcgu.o
printf 'o' > "$object"
i=0
while [ $i -lt "$BUILD_TICKS" ]; do sleep 0.1; i=$((i+1)); done
for f in target/release/.fingerprint/unit-e66fde40c15aef0a/invoked.timestamp "$object"; do
    if [ ! -f "$f" ]; then
        printf 'error: failed to write %s/%s - No such file or directory (os error 2)\n' "$PWD" "$f" >&2
        exit 101
    fi
done
printf 'running 1 test\ntest ui::events::a_test ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; finished in 0.01s\n'
"#;

fn suite(tool: &'static str, suite: &'static str, command: String, build_dir: Option<&'static str>) -> &'static HostSuite {
    Box::leak(Box::new(HostSuite { tool, suite, command: Box::leak(command.into_boxed_str()), what: "a stub build", needs_the_mac: "needs nothing", build_dir }))
}

fn until(what: &str, ready: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !ready() {
        assert!(Instant::now() < deadline, "{what} never came to pass");
        thread::sleep(Duration::from_millis(20));
    }
}

fn leftover(cwd: &Path, body: &str) -> Child {
    std::fs::create_dir_all(cwd).unwrap();
    Command::new("sh")
        .args(["-c", &format!("cd \"$1\" && exec {body}"), "sh", cwd.to_str().unwrap()])
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

fn listed(cwd: &Path) -> bool {
    !sandbar_agent::sweep::leftovers_under(cwd).is_empty()
}

#[test]
fn the_tree_an_earlier_attempt_wrote_under_is_the_suite_s_build_dir_s_parent_or_the_worktree() {
    let wt = Path::new("/runs/t/measured/t.measured");
    let ui = HOST_SUITES.iter().find(|suite| suite.build_dir.is_some()).unwrap();
    assert_eq!(tree_an_earlier_attempt_wrote_under(ui, wt), wt.join("ui"));
    for suite in HOST_SUITES.iter().filter(|suite| suite.build_dir.is_none()) {
        assert_eq!(tree_an_earlier_attempt_wrote_under(suite, wt), wt.to_path_buf(), "{} runs verify.sh in the worktree", suite.tool);
    }
}

#[test]
fn a_hold_is_taken_at_once_waited_for_within_its_budget_and_dropped_by_a_stopped_activity() {
    let d = crate::test_dir("attempt-hold");
    let suite = suite("test.hold", "hold", "true".to_owned(), None);
    assert!(hold_the_build_dir(suite, &d, Duration::from_secs(1), &CancellationToken::new()).unwrap().is_some(), "nothing holds it: taken at once and let go again with the guard");
    let (holder_d, holder_suite) = (d.clone(), suite);
    thread::spawn(move || {
        let _held = hold_the_build_dir(holder_suite, &holder_d, Duration::from_secs(1), &CancellationToken::new()).unwrap().unwrap();
        thread::sleep(Duration::from_millis(700));
    });
    thread::sleep(Duration::from_millis(200));
    let began = Instant::now();
    let waited = hold_the_build_dir(suite, &d, Duration::from_secs(10), &CancellationToken::new()).unwrap();
    assert!(waited.is_some(), "the earlier attempt let go, and the hold was taken after it");
    assert!(began.elapsed() >= Duration::from_millis(400), "it waited for the earlier attempt: {:?}", began.elapsed());
    drop(waited);

    let (holder_d, holder_suite) = (d.clone(), suite);
    let holder = thread::spawn(move || {
        let _held = hold_the_build_dir(holder_suite, &holder_d, Duration::from_secs(1), &CancellationToken::new()).unwrap().unwrap();
        thread::sleep(Duration::from_secs(2));
    });
    thread::sleep(Duration::from_millis(200));
    let began = Instant::now();
    assert!(hold_the_build_dir(suite, &d, Duration::from_millis(300), &CancellationToken::new()).unwrap().is_none(), "the budget spent: nothing is taken, so nothing is run beside the earlier attempt");
    assert!(began.elapsed() < Duration::from_secs(2), "the wait ended with the budget, not with the earlier attempt: {:?}", began.elapsed());
    let stop = CancellationToken::new();
    let stopped = stop.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        stopped.cancel();
    });
    let began = Instant::now();
    assert!(hold_the_build_dir(suite, &d, Duration::from_secs(10), &stop).unwrap().is_none(), "a stopped activity stops waiting");
    assert!(began.elapsed() < Duration::from_secs(2), "the wait ended with the stop: {:?}", began.elapsed());
    holder.join().unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

fn a_kill_lands_here() -> bool {
    let mut child = Command::new("sh").args(["-c", "exec sleep 30"]).process_group(0).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    kill_process_group(child.id());
    let gone = Instant::now() + Duration::from_secs(2);
    while child.try_wait().unwrap().is_none() && Instant::now() < gone {
        thread::sleep(Duration::from_millis(20));
    }
    child.try_wait().unwrap().is_some()
}

#[test]
fn what_an_earlier_attempt_left_under_the_suite_s_tree_is_given_its_grace_then_stopped_and_said_on_the_receipt() {
    let d = crate::test_dir("attempt-reap-stopped");
    let lands = a_kill_lands_here();
    let mut left = leftover(&d, "sleep 8");
    until("the leftover shows under the tree", || listed(&d));
    let reaped = reap_what_an_earlier_attempt_left(&d, Duration::from_millis(400), &CancellationToken::new());
    assert!(reaped.waited_s >= 0.4, "the grace was given: {reaped:?}");
    assert!(reaped.ended.is_empty(), "{reaped:?}");
    if lands {
        assert_eq!(reaped.stopped, vec!["sleep 8"], "gone once signalled, as the sweep counts a leftover stopped: {reaped:?}");
        assert!(reaped.left.is_empty(), "{reaped:?}");
        assert_eq!(left.wait().unwrap().signal(), Some(libc::SIGKILL), "the kill reached it");
    } else {
        assert_eq!(reaped.left, vec!["sleep 8"], "a kill the kernel refuses is never counted as stopped: {reaped:?}");
        assert!(reaped.stopped.is_empty(), "{reaped:?}");
    }
    let report = Report { verdict: "green".into(), findings: Vec::new(), error: None, note: Some("stub: 1 passed;".into()), stopped: None };
    let noted = noting_what_it_reaped(report, &reaped);
    let note = noted.note.as_deref().unwrap();
    assert!(note.starts_with("stub: 1 passed;\nBefore this run, ") && note.contains("1 process(es) under the suite's tree that no live turn started") && note.ends_with(" s).\n"), "{note}");
    let red = Report { verdict: "red".into(), findings: Vec::new(), error: Some("stub: red".into()), note: None, stopped: None };
    assert!(noting_what_it_reaped(red, &reaped).error.as_deref().unwrap().contains("Before this run, "), "a red receipt carries it too");
    let brief = noting_what_it_reaped(Report { verdict: "green".into(), findings: Vec::new(), error: None, note: Some("stub".into()), stopped: None }, &Reaped { waited_s: 0.1, ended: vec!["git status".into()], ..Default::default() });
    assert_eq!(brief.note.as_deref(), Some("stub"), "a process that was gone at once is not worth a word: {brief:?}");
    let waited = noting_what_it_reaped(Report { verdict: "green".into(), findings: Vec::new(), error: None, note: Some("stub".into()), stopped: None }, &Reaped { waited_s: 4.0, ended: vec!["cargo test".into()], ..Default::default() });
    assert!(waited.note.as_deref().unwrap().contains("Before this run, waited for 1 process(es) under the suite's tree that no live turn started to end on their own: cargo test (4 s)."), "{waited:?}");
    if !lands {
        let _ = left.wait();
    }
    let nothing = reap_what_an_earlier_attempt_left(&d, Duration::from_secs(1), &CancellationToken::new());
    assert!(nothing.ended.is_empty() && nothing.stopped.is_empty() && nothing.left.is_empty(), "nothing under the tree: nothing waited for, nothing stopped: {nothing:?}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn leftovers_that_end_within_the_grace_are_waited_for_and_never_stopped() {
    let d = crate::test_dir("attempt-reap-ended");
    let mut left = leftover(&d, "sleep 6");
    until("the leftover shows under the tree", || listed(&d));
    let reaped = reap_what_an_earlier_attempt_left(&d, Duration::from_secs(30), &CancellationToken::new());
    assert_eq!(reaped.ended, vec!["sleep 6"], "it ended on its own within the grace: {reaped:?}");
    assert!(reaped.stopped.is_empty() && reaped.left.is_empty(), "{reaped:?}");
    assert!(reaped.waited_s < 20.0, "as soon as it ended: {reaped:?}");
    assert!(left.wait().unwrap().success(), "it was not killed");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn processes_a_live_turn_started_under_the_same_tree_are_not_an_earlier_attempt_s() {
    let d = crate::test_dir("attempt-reap-sibling");
    std::fs::create_dir_all(&d).unwrap();
    let sweep = TurnSweep::new("attempt-tests-sibling");
    sweep.dir(&d);
    let guard = sweep.guard();
    let mut sibling = Command::new("sh")
        .args(["-c", "cd \"$1\" && exec sleep 60", "sh", d.to_str().unwrap()])
        .env(TURN_VAR, sweep.turn())
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    sweep.started(sibling.id());
    until("the sibling runs under the tree", || sandbar_agent::sweep::processes().iter().any(|p| p.pid == sibling.id() && p.cwd.as_deref().is_some_and(|cwd| sandbar_agent::sweep::under(cwd, &d))));
    assert!(sandbar_agent::sweep::leftovers_under(&d).is_empty(), "a live turn's process is not an earlier attempt's");
    let reaped = reap_what_an_earlier_attempt_left(&d, Duration::from_secs(1), &CancellationToken::new());
    assert!(reaped.ended.is_empty() && reaped.stopped.is_empty() && reaped.left.is_empty(), "the sibling was neither waited for nor stopped: {reaped:?}");
    assert!(sibling.try_wait().unwrap().is_none(), "the sibling still runs");
    drop(guard);
    kill_process_group(sibling.id());
    let gone = Instant::now() + Duration::from_secs(3);
    while sibling.try_wait().unwrap().is_none() && Instant::now() < gone {
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(sibling);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_build_dir_an_interrupted_attempt_left_is_removed_before_the_retry_builds_and_a_clean_one_is_left_alone() {
    let d = crate::test_dir("attempt-clean");
    let wt = d.join("wt");
    std::fs::create_dir_all(wt.join("ui/target/release")).unwrap();
    std::fs::write(wt.join("ui/target/release/half-built"), "an interrupted build\n").unwrap();
    let ui = suite("test.clean", "clean", "true".to_owned(), Some("ui/target"));
    let mut found = Reaped { waited_s: 0.5, stopped: vec!["cargo test".into()], ..Default::default() };
    clean_the_build_dir_an_earlier_attempt_left(ui, &wt, &mut found);
    assert!(found.cleaned && !wt.join("ui/target").exists(), "the retry builds from a clean dir");
    assert!(found.sentence().starts_with("Before this run, removed the build dir it left; and stopped 1 process(es)"), "{}", found.sentence());
    std::fs::create_dir_all(wt.join("ui/target/release")).unwrap();
    let mut nothing = Reaped::default();
    clean_the_build_dir_an_earlier_attempt_left(ui, &wt, &mut nothing);
    assert!(!nothing.cleaned && wt.join("ui/target/release").is_dir(), "nothing was left: nothing is removed");
    let verify_sh = suite("test.clean-none", "clean-none", "true".to_owned(), None);
    let mut orphan = Reaped { waited_s: 0.5, stopped: vec!["cargo test".into()], ..Default::default() };
    clean_the_build_dir_an_earlier_attempt_left(verify_sh, &wt, &mut orphan);
    assert!(!orphan.cleaned && wt.join("ui/target/release").is_dir(), "a suite verify.sh runs leaves its build output to the housekeeping");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn an_attempt_that_cannot_take_the_hold_is_not_run_not_red_and_says_why() {
    let suite = suite("test.held", "held", "true".to_owned(), Some("ui/target"));
    let report = not_run_without_the_build_dir(suite, "an earlier attempt of this suite still held its build dir after 180.0 s".to_owned(), &(Instant::now() - Duration::from_millis(1250)));
    assert_eq!(report.verdict, NOT_RUN);
    let stopped = report.stopped.as_ref().expect("the receipt says stopped, so the workflow knows no verdict was given");
    assert_eq!(stopped.signal, 0, "no signal: nothing ran");
    assert_eq!(stopped.ran_s, 1.3, "it says how long it waited");
    assert!(stopped.to_string().starts_with("`true` was not run: an earlier attempt of this suite still held its build dir after 180.0 s (waited 1.3 s); no test result was read"), "{stopped}");
    let note = report.note.as_deref().unwrap();
    assert!(note.starts_with("test.held: not run: an earlier attempt of this suite still held its build dir after 180.0 s") && note.ends_with("Run the item again."), "{note}");
    assert!(report.error.is_none() && report.findings.is_empty());
}

#[cfg(target_os = "macos")]
#[test]
fn a_retry_whose_earlier_attempt_died_builds_in_the_same_build_dir_and_ends_green_not_with_a_missing_invoked_timestamp() {
    let d = crate::test_dir("host-suite-retry");
    let wt = d.join("wt");
    std::fs::create_dir_all(wt.join("ui")).unwrap();
    std::fs::write(wt.join("ui/build.sh"), BUILD).unwrap();
    let wt = std::fs::canonicalize(&wt).unwrap();
    let first_suite = suite("test.first", "retry", format!("cd ui && BUILD_TICKS={TICKS_LONG} sh build.sh"), Some("ui/target"));
    let retry_suite = suite("test.retry", "retry", format!("cd ui && BUILD_TICKS={TICKS_SHORT} sh build.sh"), Some("ui/target"));
    let first_stop = CancellationToken::new();
    let (first_wt, stop) = (wt.clone(), first_stop.clone());
    let first = thread::spawn(move || run_host_suite(first_suite, Some(&RepoDiff::new("retry", first_wt, "base", "head")), None, Duration::from_secs(120), &stop));
    until("the first attempt's build wrote under the build dir", || wt.join("ui").join(FINGERPRINT).is_file());
    let retry_wt = wt.clone();
    let retry = thread::spawn(move || run_host_suite(retry_suite, Some(&RepoDiff::new("retry", retry_wt, "base", "head")), None, Duration::from_secs(120), &CancellationToken::new()));
    until("the retry holds the worktree while it waits for the build dir", || crate::housekeeping::holders(&crate::housekeeping::housekeeping_dir(&wt)).len() == 2);
    use std::os::unix::fs::MetadataExt as _;
    let target = wt.join("ui/target");
    let inode = |path: &Path| std::fs::metadata(path).unwrap().ino();
    let before = inode(&target);
    first_stop.cancel();
    let first = first.join().unwrap();
    assert_eq!(inode(&target), before, "the attempt that ended under its retry removed nothing: the retry builds in the dir the dead attempt let go of");
    let retry = retry.join().unwrap();
    assert_eq!(first.verdict, "red", "the first attempt died under its stop: {first:?}");
    assert!(first.error.as_deref().unwrap_or_default().contains("was stopped, the activity that ran it was cancelled or timed out"), "{first:?}");
    assert_eq!(retry.verdict, "green", "the retry built in the same build dir once the dead attempt had let go of it: {retry:?}");
    assert!(!retry.error.as_deref().unwrap_or_default().contains("invoked.timestamp"), "not with cargo's failed to write .../invoked.timestamp: {retry:?}");
    assert!(!wt.join("ui/target").exists(), "the last attempt removed the build dir, as every run of the suite does");
    let _ = std::fs::remove_dir_all(&d);
}

