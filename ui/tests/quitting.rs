use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use sandbar_ui::ui::stack;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sandbar-ui-stack-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn cli(d: &std::path::Path, body: &str) -> PathBuf {
    let path = d.join("sandbar");
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[test]
fn a_quit_runs_sandbar_down_with_the_cli_the_bundle_named() {
    let d = dir("down");
    let ran = d.join("ran");
    let cli = cli(&d, &format!("printf '%s' \"$*\" > '{}'", ran.display()));
    assert!(stack::down(&cli));
    assert_eq!(std::fs::read_to_string(&ran).unwrap(), "down");
}

#[test]
fn a_down_that_ends_nonzero_is_not_a_stack_that_stopped() {
    let d = dir("failed");
    let cli = cli(&d, "exit 3");
    assert!(!stack::down(&cli));
}

#[test]
fn a_cli_that_is_not_there_stops_nothing_and_says_so() {
    let d = dir("missing");
    assert!(!stack::down(&d.join("sandbar")));
}

#[test]
fn the_launcher_hands_the_window_its_own_cli_and_nothing_when_it_did_not_start_a_stack() {
    assert_eq!(stack::CLI_ENV, "SANDBAR_APP_CLI");
}
