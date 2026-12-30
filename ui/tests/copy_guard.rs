//! The view string guard lives in ui/core (so it runs in the Linux runner container).
//! This file keeps the check that belongs to the window binary itself.

use std::process::Command;

#[test]
fn the_scenario_binary_explains_itself() {
    let bin = env!("CARGO_BIN_EXE_sandbar-ui");
    let out = Command::new(bin).arg("--nope").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--scenario"));
}
