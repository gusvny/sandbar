use super::*;
use crate::build_cache::BuildCache;
use crate::builtin::{HostSuite, NOT_RUN, PROCESS_TABLE, PROCESS_TABLE_SUITE, Report, UI_EVENTS, UI_EVENTS_COMMAND, UI_EVENTS_SUITE, run_suite_again, suite_report};
use std::io;
use std::path::PathBuf;
use std::os::unix::fs::PermissionsExt as _;
use std::sync::mpsc;

fn status_of(script: &str) -> std::process::ExitStatus {
    std::process::Command::new("sh").arg("-c").arg(script).output().unwrap().status
}

#[test]
fn a_shell_killed_by_a_signal_is_stopped_and_one_saying_so_for_its_command_is_too() {
    assert_eq!(shell_signal(137), Some(9));
    assert_eq!((shell_signal(127), shell_signal(128), shell_signal(0), shell_signal(160)), (None, None, None, None));
    assert_eq!(signal_name(9), "SIGKILL");
    assert_eq!(killed_by(15), "killed by signal 15 (SIGTERM)");
    let killed = status_of("kill -9 $$");
    assert_eq!(stopped_how(&killed), Some(("killed by signal 9 (SIGKILL)".to_owned(), 9)), "{killed:?}");
    let said = status_of("sh -c 'kill -9 $$'; exit $?");
    assert_eq!(
        stopped_how(&said),
        Some(("ended with the exit status 137, the one a shell gives a command killed by signal 9 (SIGKILL)".to_owned(), 9)),
        "{said:?}"
    );
    assert_eq!((stopped_how(&status_of("exit 0")), stopped_how(&status_of("exit 1")), stopped_how(&status_of("exit 200"))), (None, None, None));
}

#[test]
fn a_red_receipt_quotes_the_suite_s_own_log_unless_its_output_already_carries_it() {
    let d = crate::test_dir("host-command-log-tail");
    std::fs::create_dir_all(&d).unwrap();
    let log = d.join("suite.log");
    std::fs::write(&log, "Compiling a\nCompiling b\ntest x ... FAILED\n").unwrap();
    assert_eq!(with_log_tail("verify: opening line\n".to_owned(), &log), format!("verify: opening line\n{LOG_TAIL_HEAD}\nCompiling a\nCompiling b\ntest x ... FAILED"));
    let printed = format!("verify: opening line\n{}", std::fs::read_to_string(&log).unwrap());
    assert_eq!(with_log_tail(printed.clone(), &log), printed, "a script that printed its log itself adds nothing");
    assert_eq!(with_log_tail("x".to_owned(), &d.join("missing")), "x");
    std::fs::write(&log, "\n \n").unwrap();
    assert_eq!(with_log_tail("x\n".to_owned(), &log), "x\n", "an empty log adds nothing");
    let _ = std::fs::remove_dir_all(&d);
}

fn worktree(d: &Path, cargo: &str) -> PathBuf {
    let wt = d.join("wt");
    std::fs::create_dir_all(&wt).unwrap();
    std::fs::write(wt.join("verify.sh"), include_str!("../../../../verify.sh")).unwrap();
    let stub = d.join("stub");
    std::fs::create_dir_all(&stub).unwrap();
    std::fs::write(stub.join("cargo"), cargo).unwrap();
    std::fs::write(stub.join("ps"), "#!/bin/sh\nexit 0\n").unwrap();
    for name in ["cargo", "ps"] {
        std::fs::set_permissions(stub.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::canonicalize(&wt).unwrap()
}

fn through_verify(wt: &Path, suite: &str) -> String {
    format!("SANDBAR_NO_BUILD_CACHE=1 SANDBAR_SCCACHE_DIR= SCCACHE_DIR= SANDBAR_HOME= PATH=\"{}:/usr/bin:/bin:/usr/sbin:/sbin\" sh verify.sh --{suite}", wt.parent().unwrap().join("stub").display())
}

fn suite(tool: &'static str, name: &'static str, command: String) -> HostSuite {
    HostSuite { tool, suite: name, command: Box::leak(command.into_boxed_str()), what: "a stub suite", needs_the_mac: "needs nothing", build_dir: None }
}

fn cargo_script(d: &Path, first: &str) -> String {
    format!(
        "#!/bin/sh\necho run >> '{d}/runs'\nif [ \"$(wc -l < '{d}/runs' | tr -d ' ')\" = 1 ]; then\n{first}\nfi\nfor t in \"$@\"; do\n    case \"$t\" in *::*) echo \"test $t ... ok\" ;; esac\ndone\necho 'test result: ok. 8 passed; 0 failed; 0 ignored; finished in 0.00s'\n",
        d = d.display()
    )
}

fn pid_in(path: &Path) -> Option<u32> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn runs(path: &Path) -> usize {
    std::fs::read_to_string(path).map(|text| text.lines().count()).unwrap_or(0)
}

fn kept_logs(report: &Report) -> Vec<PathBuf> {
    let note = report.note.as_deref().unwrap_or_default();
    note.split("Its own log is kept at ").skip(1).map(|rest| PathBuf::from(rest.split(';').next().unwrap_or_default().trim())).collect()
}

fn hanging_suite(d: &Path) -> String {
    let watchdog_tenths = 10 * 60 * 10;
    format!(
        "printf 'running 8 tests\\ntest cli::procs::tests::a_test_that_hangs ... \\n' > \"$SANDBAR_SUITE_LOG\"\ni=0\nwhile [ $i -lt {watchdog_tenths} ] && [ ! -f '{d}/release' ]; do sleep 0.1; i=$((i+1)); done\n",
        d = d.display()
    )
}

struct Release(PathBuf);

impl Drop for Release {
    fn drop(&mut self) {
        let _ = std::fs::write(&self.0, "");
    }
}

fn await_suite_log(suite_log: &Path, line: &str) {
    let deadline = Instant::now() + Duration::from_secs(120);
    while !std::fs::read_to_string(suite_log).map(|text| text.contains(line)).unwrap_or(false) {
        assert!(Instant::now() < deadline, "the suite's own log at {} never carried {line}", suite_log.display());
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn await_exit(pid: u32, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let mut status = 0;
        let waited = unsafe { libc::waitpid(pid as libc::pid_t, &mut status, libc::WNOHANG) };
        let gone = waited == pid as libc::pid_t || (waited < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD));
        if gone {
            return;
        }
        assert!(Instant::now() < deadline, "{what}: pid {pid} is still running");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn write_program(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

const TOOLCHAIN_CHILD: &str = "builtin::host_command::tests::a_control_plane_child_with_no_cargo_on_its_path";

#[test]
fn a_control_plane_whose_path_reaches_no_cargo_still_runs_a_suite_that_calls_it() {
    let d = crate::test_dir("host-command-toolchain");
    let person = d.join("person");
    std::fs::create_dir_all(d.join("ui")).unwrap();
    write_program(&person.join(".cargo/bin/cargo"), "#!/bin/sh\ncase \"${1:-}\" in --version) echo \"cargo 1.97.1 ($0)\"; exit 0 ;; esac\necho 'test result: ok. 8 passed; 0 failed; 0 ignored; finished in 0.00s'\n");
    write_program(&person.join(".cargo/bin/rustc"), "#!/bin/sh\necho \"rustc 1.97.1 ($0)\"\n");
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "--nocapture", TOOLCHAIN_CHILD])
        .current_dir(&d)
        .env("SANDBAR_TOOLCHAIN_CHILD", &d)
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("HOME", &person)
        .env_remove("CARGO_HOME")
        .env_remove("RUSTUP_HOME")
        .output()
        .unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&child.stdout), String::from_utf8_lossy(&child.stderr));
    assert!(child.status.success(), "a control plane whose own PATH reaches no cargo ran the ui-events suite anyway:\n{said}");
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test]
async fn a_control_plane_child_with_no_cargo_on_its_path() {
    let Some(d) = std::env::var_os("SANDBAR_TOOLCHAIN_CHILD") else { return };
    let d = PathBuf::from(d);
    let own = std::process::Command::new("sh").arg("-c").arg("command -v cargo || echo none").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&own.stdout).trim(), "none", "the premise: this control plane's own PATH reaches no cargo");
    let report = run_suite_again(&suite(UI_EVENTS, UI_EVENTS_SUITE, UI_EVENTS_COMMAND.to_owned()), &d, None, Duration::from_secs(30), &CancellationToken::new());
    assert_eq!(report.verdict, "green", "{report:?}");
    assert!(report.note.as_deref().unwrap_or_default().starts_with("ui-events: 8 passed;"), "{report:?}");
    let (_, toolchain) = crate::host_gate::toolchain().await;
    for program in ["cargo", "rustc"] {
        assert!(toolchain.contains(&format!("{program} 1.97.1 ({})", d.join("person/.cargo/bin").join(program).display())), "the receipt's toolchain line names the {program} the PATH reached: {toolchain}");
    }
}

#[test]
fn a_suite_killed_from_outside_while_it_runs_is_reported_stopped_names_no_test_and_is_run_again() {
    let d = crate::test_dir("suite-killed-outside");
    let first = format!(
        "echo 'Compiling sandbar-ctl v0.2.0 (/the/measured/tree/control)'\necho $$ > '{d}/first.pid'\ni=0\nwhile [ $i -lt 400 ] && [ ! -f '{d}/release' ]; do sleep 0.1; i=$((i+1)); done\nexit 1",
        d = d.display()
    );
    let wt = worktree(&d, &cargo_script(&d, &first));
    let suite = suite(PROCESS_TABLE, PROCESS_TABLE_SUITE, through_verify(&wt, "process-table"));
    let (tx, rx) = mpsc::channel();
    let stop = CancellationToken::new();
    let (dir, stop_again) = (wt.clone(), stop.clone());
    std::thread::spawn(move || {
        let _ = tx.send(run_suite_again(&suite, &dir, None, Duration::from_secs(120), &stop_again));
    });
    let deadline = Instant::now() + Duration::from_secs(60);
    let first_pid = loop {
        if let Some(pid) = pid_in(&d.join("first.pid")) {
            break pid;
        }
        assert!(Instant::now() < deadline, "the suite's command started and named itself");
        std::thread::sleep(Duration::from_millis(20));
    };
    let group = unsafe { libc::getpgid(first_pid as libc::pid_t) };
    assert!(group > 1, "the suite's command runs in the process group its shell leads: {group}");
    if unsafe { libc::kill(-group, libc::SIGKILL) } != 0 {
        eprintln!("note: this environment refuses to signal another process ({}); the kill from outside is not exercised here", io::Error::last_os_error());
        std::fs::write(d.join("release"), "").unwrap();
        let _ = rx.recv_timeout(Duration::from_secs(60));
        let _ = std::fs::remove_dir_all(&d);
        return;
    }
    let report = rx.recv_timeout(Duration::from_secs(60)).expect("the suite ended");
    let note = report.note.as_deref().unwrap_or_default();
    assert_eq!(report.verdict, "green", "the suite was run again, and that run is its receipt: {report:?}");
    assert!(note.starts_with("process-table: 8 passed;"), "{note}");
    assert!(note.contains("was stopped from outside while it ran: killed by signal 9 (SIGKILL) at "), "the stopped run is on the receipt with its signal and time: {note}");
    assert!(note.contains("no test result was read"), "{note}");
    assert!(note.contains("Compiling sandbar-ctl v0.2.0"), "the stopped run's own log tail is on the receipt: {note}");
    assert!(!note.contains("failing") && !note.contains("FAILED") && !note.contains(" ... ok"), "the stopped run names no test: {note}");
    assert_eq!(runs(&d.join("runs")), 2, "the suite ran twice");
    let kept = kept_logs(&report);
    assert_eq!(kept.len(), 1, "one run was stopped and its log is kept where the receipt says: {kept:?}");
    assert!(std::fs::read_to_string(&kept[0]).unwrap().contains("Compiling sandbar-ctl v0.2.0"), "the suite's own log is kept where the receipt says");
    let _ = std::fs::remove_file(&kept[0]);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_suite_whose_shell_is_killed_on_every_run_is_reported_stopped_with_what_is_known_and_never_red() {
    let d = crate::test_dir("suite-stopped-twice");
    let wt = worktree(&d, "#!/bin/sh\nexit 0\n");
    let command = format!("echo run >> '{d}/runs'\nprintf 'Compiling the suite\\n' > \"$SANDBAR_SUITE_LOG\"\nkill -9 $$", d = d.display());
    let suite = suite(PROCESS_TABLE, PROCESS_TABLE_SUITE, command);
    let began = Instant::now();
    let report = run_suite_again(&suite, &wt, None, Duration::from_secs(60), &CancellationToken::new());
    assert!(began.elapsed() < Duration::from_secs(20), "the two runs ended at once: {:?}", began.elapsed());
    assert_eq!(report.verdict, NOT_RUN, "a suite that was killed is stopped, never a red receipt of the code: {report:?}");
    assert!(report.error.is_none() && report.findings.is_empty(), "{report:?}");
    let note = report.note.as_deref().unwrap();
    assert!(note.starts_with("builtin.process-table: stopped, not a result of the code: every run of it was stopped from outside while it ran (and so was its next run)"), "{note}");
    assert_eq!(note.matches("killed by signal 9 (SIGKILL) at ").count(), 2, "each run is named with its signal and time: {note}");
    assert_eq!(note.matches("its last lines:\nCompiling the suite").count(), 2, "each run's own log tail is on the receipt: {note}");
    assert!(note.contains("no test result was read. Run the item again."), "{note}");
    assert!(!note.contains(" ... ok") && !note.contains("failing"), "{note}");
    assert_eq!(runs(&d.join("runs")), 2, "the suite ran again after the first kill");
    let stopped = report.stopped.as_ref().expect("the receipt carries what is known of the last stop");
    assert_eq!((stopped.signal, stopped.log_tail.as_str()), (9, "Compiling the suite"));
    let kept = kept_logs(&report);
    assert_eq!(kept.len(), 2, "{kept:?}");
    for log in kept {
        assert!(std::fs::read_to_string(&log).unwrap().contains("Compiling the suite"), "the suite's own log is kept where the receipt says: {}", log.display());
        let _ = std::fs::remove_file(&log);
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn two_host_suites_started_in_the_same_measured_tree_seconds_apart_both_end_green_and_each_runs_once() {
    let d = crate::test_dir("suites-beside-each-other");
    let wt = worktree(&d, "#!/bin/sh\nexit 0\n");
    let first = suite(UI_EVENTS, "ui-events", format!("sleep 4; printf 'test result: ok. 3 passed; 0 failed; 0 ignored\\n'; echo run >> '{d}/runs-first'", d = d.display()));
    let second = suite(PROCESS_TABLE, PROCESS_TABLE_SUITE, format!("sleep 6; printf 'test result: ok. 2 passed; 0 failed; 0 ignored\\n'; echo run >> '{d}/runs-second'", d = d.display()));
    let (tx, rx) = mpsc::channel();
    let stop = CancellationToken::new();
    let (dir, stop_again) = (wt.clone(), stop.clone());
    std::thread::spawn(move || {
        let _ = tx.send(run_suite_again(&first, &dir, None, Duration::from_secs(60), &stop_again));
    });
    std::thread::sleep(Duration::from_millis(1_500));
    let later = run_suite_again(&second, &wt, None, Duration::from_secs(60), &stop);
    let earlier = rx.recv_timeout(Duration::from_secs(60)).expect("the first suite ended");
    assert_eq!((earlier.verdict.as_str(), later.verdict.as_str()), ("green", "green"), "the first suite's end leaves the second alone: {earlier:?} {later:?}");
    for (report, count) in [(&earlier, "ui-events: 3 passed"), (&later, "process-table: 2 passed")] {
        let note = report.note.as_deref().unwrap_or_default();
        assert!(note.starts_with(count), "{note}");
        assert!(!note.contains("the sweep") && !note.contains("stopped"), "no suite claimed the other's command, and neither ran again: {note}");
        assert!(report.stopped.is_none(), "{report:?}");
    }
    assert_eq!((runs(&d.join("runs-first")), runs(&d.join("runs-second"))), (1, 1), "each suite ran once");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_failing_test_inside_the_process_table_suite_is_named_on_the_receipt() {
    let d = crate::test_dir("suite-failing-test");
    let failing = "#!/bin/sh\nfor t in \"$@\"; do\n    case \"$t\" in\n        *the_status_line_names_a_leftover_under_a_task_directory) echo \"test $t ... FAILED\" ;;\n        *::*) echo \"test $t ... ok\" ;;\n    esac\ndone\necho 'failures:'\necho '    cli::procs::tests::the_status_line_names_a_leftover_under_a_task_directory'\necho 'test result: FAILED. 7 passed; 1 failed; 0 ignored; finished in 0.01s'\nexit 101\n";
    let wt = worktree(&d, failing);
    let suite = suite(PROCESS_TABLE, PROCESS_TABLE_SUITE, through_verify(&wt, "process-table"));
    let report = run_suite_again(&suite, &wt, None, Duration::from_secs(120), &CancellationToken::new());
    assert_eq!(report.verdict, "red", "{report:?}");
    let error = report.error.as_deref().unwrap();
    assert!(error.contains("exited non-zero; failing: cli::procs::tests::the_status_line_names_a_leftover_under_a_task_directory"), "{error}");
    assert!(error.contains("last output:"), "{error}");
    assert!(report.stopped.is_none(), "a failing test is a result of the code: {report:?}");
    let _ = std::fs::remove_dir_all(&d);
}

const LOST_DAEMON_LINES: &str = "echo '   Compiling serde_core v1.0.228'\necho 'sccache: error: failed to execute compile' >&2\necho 'sccache: caused by: Failed to send data to or receive data from server' >&2\necho 'sccache: warning: The server looks like it shut down unexpectedly, compiling locally instead' >&2\necho 'error: could not compile `serde_core` (lib)'\nexit 101";

#[test]
fn a_host_suite_whose_build_loses_the_cache_daemon_is_run_once_more_and_its_receipt_names_the_daemon() {
    let d = crate::test_dir("suite-lost-daemon");
    let count = d.join("runs");
    let first_run = format!("echo run >> '{count}'\nif [ \"$(wc -l < '{count}' | tr -d ' ')\" = 1 ]; then\n{LOST_DAEMON_LINES}\nfi", count = count.display());
    let wt = worktree(&d, "#!/bin/sh\nexit 0\n");
    let command = format!("{first_run}\necho 'test result: ok. 8 passed; 0 failed; 0 ignored; finished in 0.00s'\nexit 0");
    let cache = BuildCache { dir: d.join("cache").to_string_lossy().into_owned(), wrapper: Some("/opt/sccache".into()), basedir: None, note: None };
    let suite = suite(UI_EVENTS, UI_EVENTS_SUITE, command);
    let report = run_suite_again(&suite, &wt, Some(&cache), Duration::from_secs(60), &CancellationToken::new());
    assert_eq!(runs(&count), 2, "the suite was run once more after its build lost the daemon: {report:?}");
    assert_eq!(report.verdict, "green", "the second run reached its tests: {report:?}");
    let note = report.note.as_deref().unwrap_or_default();
    assert!(note.starts_with("ui-events: 8 passed;"), "{note}");
    assert!(note.contains("The build lost the shared build cache's daemon while it ran (sccache's daemon on ") && note.contains("cache/server.sock") && note.contains("whose own log is ") && note.contains("cache/server.log"), "the receipt says what happened to the first run, names the daemon and where its log is: {note}");
    assert!(note.contains("The server looks like it shut down unexpectedly") && note.contains("could not compile `serde_core` (lib)"), "and carries the daemon's own lines of the first run: {note}");
    assert!(note.contains("sccache /opt/sccache") && note.contains("the command was run once more"), "the receipt names the cache it was handed and says the suite ran again: {note}");
    assert!(report.stopped.is_none(), "{report:?}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_host_suite_holds_a_lease_on_the_shared_daemon_while_it_runs_and_its_receipt_says_how_many_measurings_share_it() {
    let d = crate::test_dir("suite-shares-the-daemon");
    let wt = worktree(&d, "#!/bin/sh\nexit 0\n");
    let command = "echo 'test result: ok. 3 passed; 0 failed; 0 ignored; finished in 0.00s'\nexit 0";
    let cache = BuildCache { dir: d.join("cache").to_string_lossy().into_owned(), wrapper: Some("/opt/sccache".into()), basedir: None, note: None };
    let plain = suite(UI_EVENTS, UI_EVENTS_SUITE, command.to_owned());
    let seen = d.join("attached-seen");
    let probe = format!("ls '{dir}' 2>/dev/null | grep -c attached > '{seen}'", dir = Path::new(&cache.dir).join("attached").display(), seen = seen.display());
    let alone = run_suite_again(&plain, &wt, Some(&cache), Duration::from_secs(60), &CancellationToken::new());
    assert_eq!(alone.verdict, "green", "{alone:?}");
    assert!(!alone.note.as_deref().unwrap_or_default().contains("measurings share it"), "a suite alone on the daemon shared it with no one: {alone:?}");
    let leases = || std::fs::read_dir(Path::new(&cache.dir).join("attached")).map(|rd| rd.flatten().count()).unwrap_or(0);
    assert_eq!(leases(), 0, "the lease ends with the suite that held it");
    let other = sandbar_agent::build_cache::attach_lease(&cache).unwrap();
    let command = format!("{probe}\n{command}");
    let report = run_suite_again(&suite(UI_EVENTS, UI_EVENTS_SUITE, command), &wt, Some(&cache), Duration::from_secs(60), &CancellationToken::new());
    drop(other);
    assert_eq!(report.verdict, "green", "{report:?}");
    assert_eq!(std::fs::read_to_string(&seen).unwrap_or_default().trim(), "2", "while the suite ran, its lease and the other measuring's were both on the daemon");
    let note = report.note.as_deref().unwrap_or_default();
    assert!(note.contains("2 measurings share it"), "the receipt says when several measurings shared the daemon: {note}");
    assert_eq!(sandbar_agent::build_cache::sharing(&cache), "", "with the other lease gone nothing is shared");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_host_suite_whose_build_loses_the_cache_daemon_on_every_run_is_red_with_a_receipt_that_names_the_daemon_and_never_unparsed() {
    let d = crate::test_dir("suite-lost-daemon-twice");
    let count = d.join("runs");
    let command = format!("echo run >> '{count}'\n{LOST_DAEMON_LINES}", count = count.display());
    let wt = worktree(&d, "#!/bin/sh\nexit 0\n");
    let suite = suite(UI_EVENTS, UI_EVENTS_SUITE, command);
    let report = run_suite_again(&suite, &wt, None, Duration::from_secs(60), &CancellationToken::new());
    assert_eq!(runs(&count), 2, "run once more, and once more only: {report:?}");
    assert_eq!(report.verdict, "red", "{report:?}");
    let error = report.error.as_deref().unwrap();
    assert!(error.contains("The build lost the shared build cache's daemon while it ran (no shared build cache was handed to this run)"), "the receipt names the daemon: {error}");
    assert!(error.contains("The server looks like it shut down unexpectedly") && error.contains("could not compile `serde_core` (lib)"), "and carries the log tail: {error}");
    assert!(!error.contains("<unparsed>"), "{error}");
    assert!(error.contains("the command was run once more") && !error.contains("its budget was spent, so it could not be run again"), "the suite was run again and the budget was not spent: {error}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_suite_past_its_budget_carries_the_tail_of_its_own_log_on_its_red_receipt() {
    let d = crate::test_dir("suite-timed-out");
    let release = Release(d.join("release"));
    let command = hanging_suite(&d);
    let wt = worktree(&d, "#!/bin/sh\nexit 0\n");
    let suite = suite(PROCESS_TABLE, PROCESS_TABLE_SUITE, command.clone());
    let stop = CancellationToken::new();
    let running = start_host_command(&wt, &command, &stop, None).unwrap();
    let shell = running.child.id();
    await_suite_log(&running.suite_log, "a_test_that_hangs");
    let budget = running.started.elapsed() + Duration::from_secs(2);
    let report = suite_report(&suite, wait_host_command(running, budget, &stop), &[], None);
    assert_eq!(report.verdict, "red", "{report:?}");
    let error = report.error.as_deref().unwrap();
    assert!(error.contains(&format!("timed out after {} s", budget.as_secs())), "{error}");
    assert!(
        error.contains(LOG_TAIL_HEAD) && error.contains("running 8 tests") && error.contains("a_test_that_hangs"),
        "the receipt carries the tail of the suite's own log, which the script never printed: {error}"
    );
    assert!(report.stopped.is_none(), "{report:?}");
    drop(release);
    await_exit(shell, "the suite's shell ended once its hanging command was released");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_receipt_past_its_budget_keeps_the_suite_s_own_log_after_a_long_command_line_and_a_long_preamble() {
    let d = crate::test_dir("receipt-timed-out-long");
    std::fs::create_dir_all(&d).unwrap();
    let log = d.join("suite.log");
    std::fs::write(&log, "Compiling a\nrunning 8 tests\ntest cli::procs::tests::a_test_that_hangs ... \n").unwrap();
    let command = format!("sh verify.sh --process-table {}", vec!["--skip=a::test_that_matches_nothing"; 100].join(" "));
    let preamble = (0..100).map(|i| format!("verify: opening line {i}")).collect::<Vec<_>>().join("\n");
    let suite = suite(PROCESS_TABLE, PROCESS_TABLE_SUITE, command.clone());
    let report = suite_report(&suite, Err(timed_out(&command, Duration::from_secs(4), &preamble, &Value::Null, log_tail(&log))), &[], None);
    assert_eq!(report.verdict, "red", "{report:?}");
    let error = report.error.as_deref().unwrap();
    assert!(error.contains(&format!("`{command}` timed out after 4 s\n")), "the receipt names the whole command line: {error}");
    assert!(error.contains("verify: opening line 99\n") && !error.contains("verify: opening line 59\n"), "the preamble is cut to its last lines: {error}");
    let (last_preamble_line, own_log) = (error.find("verify: opening line 99\n").unwrap(), error.find(LOG_TAIL_HEAD).unwrap());
    assert!(last_preamble_line < own_log, "the suite's own log follows the preamble: {error}");
    assert!(error.contains("running 8 tests") && error.ends_with("test cli::procs::tests::a_test_that_hangs ..."), "the receipt ends with the tail of the suite's own log: {error}");
    assert!(report.stopped.is_none(), "{report:?}");
    let _ = std::fs::remove_dir_all(&d);
}
