use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use super::tests::{gate_output, gate_worktree};

const DRIVER_SAID: &str = "= note: clang: error: unable to execute command: Segmentation fault: 11";
const LINKER_SAID: &str = "clang: error: linker command failed due to signal (use -v to see invocation)";
const ONCE_MORE: &str = "verify: the linker ended by a signal on the first run of this cargo command, which is the host's doing and not the code's; the same command runs once more";
const RED_STANDS: &str = "verify: the linker ended by a signal on the second run too; the red stands";
const ROSETTA: &str = "verify: this run's shell runs under Rosetta";

fn crashing_cargo(d: &Path, passing: usize, crash_on: &[usize]) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let _ = std::fs::remove_file(d.join("calls"));
    let tests = (1..=passing).map(|n| format!("'test t{n} ... ok'")).collect::<Vec<_>>().join(" ");
    let crash_on = crash_on.iter().map(usize::to_string).collect::<Vec<_>>().join(" ");
    let cargo = d.join("stub/cargo");
    std::fs::write(&cargo, format!("#!/bin/sh\ncalls='{}'\nn=0\n[ ! -f \"$calls\" ] || n=$(wc -l < \"$calls\" | tr -d ' ')\nn=$((n + 1))\nprintf '%s\\n' \"$n\" >> \"$calls\"\ncase ' {crash_on} ' in *\" $n \"*) printf '%s\\n' 'FIRST-RUN' '{DRIVER_SAID}' '{LINKER_SAID}' >&2\nexit 101 ;; esac\nprintf '%s\\n' {tests}\nexit 0\n", d.join("calls").display())).unwrap();
    std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
    cargo
}

fn failing_test_cargo(d: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let cargo = d.join("stub/cargo");
    std::fs::write(&cargo, format!("#!/bin/sh\nprintf '%s\\n' called >> '{}'\nprintf '%s\\n' 'test t1 ... FAILED' 'test result: FAILED. 0 passed; 1 failed; 0 ignored; finished in 0.00s'\nexit 101\n", d.join("calls").display())).unwrap();
    std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
    cargo
}

fn executable(path: &Path, text: String) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn start_gate_in(wt: &Path, args: &[&str], suite_log: Option<&Path>) -> Child {
    let stub = wt.parent().unwrap().join("stub");
    let mut command = Command::new("sh");
    command
        .arg("verify.sh")
        .args(args)
        .current_dir(wt)
        .env("PWD", wt)
        .env("STUB_SLEEP", "0")
        .env("PATH", format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", stub.display()))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for name in ["CARGO_TARGET_DIR", "SANDBAR_UI_TARGET_DIR", "SANDBAR_SCCACHE_DIR", "SCCACHE_DIR", "SANDBAR_HOME", "RUSTC_WRAPPER", "SCCACHE_SERVER_UDS"] {
        command.env_remove(name);
    }
    if let Some(log) = suite_log {
        command.env("SANDBAR_SUITE_LOG", log);
    }
    command.spawn().unwrap()
}

fn calls(d: &Path) -> usize {
    std::fs::read_to_string(d.join("calls")).unwrap_or_default().lines().count()
}

#[test]
fn a_linker_that_ended_by_a_signal_runs_its_cargo_command_once_more_and_the_second_run_decides() {
    let gate = include_str!("../../../verify.sh");
    assert!(gate.contains("linker_said='clang: error: linker command failed due to signal'") && gate.contains("collector_said='collect2: error: ld terminated with signal'"), "the gate knows both drivers' line for a linker that died from a signal: {gate}");
    assert!(gate.contains(ONCE_MORE) && gate.contains(RED_STANDS), "the gate says when it runs a command once more and when that stood: {gate}");
    assert_eq!(gate.matches("cargo_run cargo test").count(), 4, "every cargo the gate runs goes through the once-more: the two suites, the workspace and the front-end");
    assert!(!gate.contains("\ncargo test "), "no cargo call bypasses it: {gate}");
    let (d, wt) = gate_worktree("gate-linker-once-more");
    crashing_cargo(&d, 1, &[1]);
    let (ok, out) = gate_output(start_gate_in(&wt, &[], None));
    let ui_runs = usize::from(cfg!(target_os = "macos"));
    assert!(ok, "the gate is green when the linker crashed once and the second run passed:\n{out}");
    assert_eq!(calls(&d), 2 + ui_runs, "the workspace's cargo ran twice, and the front-end's once where the Mac runs it:\n{out}");
    assert!(out.contains(&format!("{ONCE_MORE}\n    cargo test --workspace --locked")), "the receipt names the command whose linker died:\n{out}");
    assert!(out.contains(&format!("    {DRIVER_SAID}\n    {LINKER_SAID}")), "and quotes the lines the driver printed about it:\n{out}");
    assert!(!out.contains(RED_STANDS), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_failing_test_is_never_run_again() {
    let (d, wt) = gate_worktree("gate-linker-red-test");
    failing_test_cargo(&d);
    let (ok, out) = gate_output(start_gate_in(&wt, &[], None));
    assert!(!ok, "a failing test is red:\n{out}");
    assert_eq!(calls(&d), 1, "and its cargo ran once:\n{out}");
    assert!(!out.contains(ONCE_MORE), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_linker_that_ends_by_a_signal_on_the_second_run_too_stays_red() {
    let (d, wt) = gate_worktree("gate-linker-twice");
    crashing_cargo(&d, 1, &[1, 2, 3, 4]);
    let (ok, out) = gate_output(start_gate_in(&wt, &[], None));
    assert!(!ok, "two crashed linkers are red:\n{out}");
    assert_eq!(calls(&d), 2, "the cargo ran once more, never a third time:\n{out}");
    assert!(out.contains(ONCE_MORE) && out.contains(RED_STANDS), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_process_table_suite_runs_its_cargo_once_more_and_its_log_keeps_both_runs() {
    let (d, wt) = gate_worktree("gate-linker-process-table");
    crashing_cargo(&d, 9, &[1]);
    executable(&d.join("stub/ps"), "#!/bin/sh\nexit 0\n".to_owned());
    let suite_log = d.join("suite.log");
    let (ok, out) = gate_output(start_gate_in(&wt, &["--process-table"], Some(&suite_log)));
    assert!(ok, "the suite is green after its linker crashed once:\n{out}");
    assert!(out.contains("process-table: 9 of 9 listed tests ran with ps"), "{out}");
    assert_eq!(calls(&d), 2, "{out}");
    let log = std::fs::read_to_string(&suite_log).unwrap();
    let (crashed, said, decided) = (log.find("FIRST-RUN").unwrap_or(usize::MAX), log.find(ONCE_MORE).unwrap_or(usize::MAX), log.rfind("test t9 ... ok").unwrap_or(0));
    assert!(crashed < said && said < decided, "the suite's log shows the run whose linker died, the gate's line, then the run that decided:\n{log}");
    let _ = std::fs::remove_dir_all(&d);
}

#[cfg(target_os = "macos")]
#[test]
fn the_host_gate_suite_runs_its_cargo_once_more() {
    if !crate::host_gate::available() {
        eprintln!("note: sandbox-exec is not available here; the host-gate mode was not exercised");
        return;
    }
    let (d, wt) = gate_worktree("gate-linker-host-gate");
    crashing_cargo(&d, 2, &[1]);
    let (ok, out) = gate_output(start_gate_in(&wt, &["--host-gate"], None));
    assert!(ok, "the suite is green after its linker crashed once:\n{out}");
    assert!(out.contains("host-gate: 2 of 2 listed tests ran under sandbox-exec"), "{out}");
    assert_eq!(calls(&d), 2, "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[cfg(target_os = "macos")]
#[test]
fn a_front_end_linker_that_ended_by_a_signal_runs_its_cargo_once_more() {
    let (d, wt) = gate_worktree("gate-linker-ui");
    crashing_cargo(&d, 1, &[2]);
    let (ok, out) = gate_output(start_gate_in(&wt, &[], None));
    assert!(ok, "the gate is green when the front-end's linker crashed once:\n{out}");
    assert_eq!(calls(&d), 3, "the workspace's cargo, the front-end's, and its second run:\n{out}");
    assert!(out.contains(&format!("{ONCE_MORE}\n    cargo test --locked --features ui-tests")), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_shell_running_under_rosetta_is_named_before_any_cargo_runs() {
    let gate = include_str!("../../../verify.sh");
    let named = gate.find(ROSETTA).expect("the gate names a shell that runs under Rosetta");
    assert!(named < gate.find("cargo_run cargo test").unwrap(), "before any cargo runs");
    let (d, wt) = gate_worktree("gate-rosetta");
    executable(&d.join("stub/uname"), "#!/bin/sh\nprintf '%s\\n' Darwin\n".to_owned());
    for (answer, named) in [("printf '1\\n'", true), ("printf '0\\n'", false)] {
        executable(&d.join("stub/sysctl"), format!("#!/bin/sh\n{answer}\n"));
        let (ok, out) = gate_output(start_gate_in(&wt, &[], None));
        assert!(ok, "the gate is green either way:\n{out}");
        assert_eq!(out.contains(ROSETTA), named, "a translated shell is named, a native one is not:\n{out}");
    }
    let _ = std::fs::remove_dir_all(&d);
}
