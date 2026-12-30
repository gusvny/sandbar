use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use futures::channel::mpsc;
use futures::StreamExt;

use sandbar_ui::ui::stack::{self, End, Run, Said};

fn cli(name: &str, body: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("sandbar-ui-stack-{name}-{}", std::process::id()));
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn run_up(name: &str, body: &str, run: Arc<Run>) -> Vec<Said> {
    let (tx, rx) = mpsc::unbounded();
    stack::run_up(&cli(name, body), run, tx);
    futures::executor::block_on(rx.collect())
}

#[test]
fn the_last_lines_are_the_last_five_nonempty_ones_oldest_first() {
    assert_eq!(stack::last_lines("one\n\nthree\nfour\nfive\n\nseven\neight\n"), ["three", "four", "five", "seven", "eight"]);
    assert_eq!(stack::last_lines("a\nb\nc\nd\ne\nf\ng"), ["c", "d", "e", "f", "g"], "the five the launcher's alert carried");
    assert_eq!(stack::last_lines("kept\nthird line\nfourth line\nfifth line\nsixth line\nreason with \"quote\" and \\ backslash\n"), ["third line", "fourth line", "fifth line", "sixth line", "reason with \"quote\" and \\ backslash"], "nothing in a line is read");
    assert!(stack::last_lines("").is_empty() && stack::last_lines("\n\n").is_empty());
}

#[test]
fn an_up_is_heard_line_by_line_on_both_its_streams_and_then_how_it_ended() {
    let heard = run_up("says", "printf 'gateway    started\\n'; printf '[up] low disk\\n' >&2; printf 'serve      started\\n'; exit 3", Arc::default());
    assert_eq!(heard.last(), Some(&Said::Over(End::Code(3))), "the end is said last: {heard:?}");
    let lines: Vec<&str> = heard.iter().filter_map(|s| match s {
        Said::Line(l) => Some(l.as_str()),
        _ => None,
    }).collect();
    assert_eq!(lines.iter().copied().filter(|l| !l.starts_with("[up]")).collect::<Vec<_>>(), ["gateway    started", "serve      started"], "the stdout lines come in their order");
    assert!(lines.contains(&"[up] low disk"), "a warning on stderr is heard too: {lines:?}");
    assert_eq!(run_up("up", "exit 0", Arc::default()).last(), Some(&Said::Over(End::Code(0))));
}

#[test]
fn an_up_that_cannot_start_is_heard_as_that() {
    let (tx, rx) = mpsc::unbounded();
    stack::run_up(&std::env::temp_dir().join("sandbar-ui-stack-not-there"), Arc::default(), tx);
    let heard: Vec<Said> = futures::executor::block_on(rx.collect());
    assert_eq!(heard.len(), 1, "nothing ran, so nothing was said: {heard:?}");
    assert!(matches!(heard[0], Said::Over(End::NotStarted(_))), "{heard:?}");
}

fn a_signal_reaches_another_process() -> bool {
    let mut sleeper = Command::new("sleep").arg("3").spawn().unwrap();
    let allowed = sleeper.kill().is_ok();
    if !allowed {
        eprintln!("note: this host's sandbox refuses a signal to another process; the kill was not measured");
    }
    allowed
}

#[test]
fn a_stopped_run_kills_its_up_and_that_is_heard_as_killed() {
    if !a_signal_reaches_another_process() {
        return;
    }
    let run = Arc::new(Run::default());
    let (tx, mut rx) = mpsc::unbounded();
    let (run_for_up, tx_for_up) = (run.clone(), tx);
    let going = std::thread::spawn(move || stack::run_up(&cli("slow", "printf 'gateway    started\\n'; exec sleep 30"), run_for_up, tx_for_up));
    let first = futures::executor::block_on(rx.next());
    assert_eq!(first, Some(Said::Line("gateway    started".to_owned())), "the run is going and is heard");
    let began = std::time::Instant::now();
    run.stop();
    let rest: Vec<Said> = futures::executor::block_on(rx.collect());
    going.join().unwrap();
    assert_eq!(rest.last(), Some(&Said::Over(End::Killed)), "the kill is the run's end: {rest:?}");
    assert!(run.stopped() && began.elapsed() < std::time::Duration::from_secs(5), "a stopped run ends at once, not when its up would have");
}

#[test]
fn a_run_stopped_before_its_up_started_never_runs_it() {
    if !a_signal_reaches_another_process() {
        return;
    }
    let ran = std::env::temp_dir().join(format!("sandbar-ui-stack-never-{}", std::process::id()));
    let _ = std::fs::remove_file(&ran);
    let run = Arc::new(Run::default());
    run.stop();
    let began = std::time::Instant::now();
    let heard = run_up("never", &format!("printf 'ran\\n' > '{}'; exec sleep 30", ran.display()), run);
    assert_eq!(heard.last(), Some(&Said::Over(End::Killed)), "the up is killed the moment it is registered: {heard:?}");
    assert!(began.elapsed() < std::time::Duration::from_secs(5), "and does not run on: {:?}", began.elapsed());
}
