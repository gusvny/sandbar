use super::*;
use crate::project::git;
use serde_json::json;

#[test]
fn each_built_in_states_every_rule_it_enforces() {
    let comments = describe(NO_COMMENTS).expect("no-comments describes itself");
    for family in COMMENT_FAMILIES {
        for extension in family.extensions {
            assert!(comments.contains(&format!(".{extension}")), "{comments}");
        }
        for marker in family.markers {
            assert!(comments.contains(&format!("`{marker}`")), "{comments}");
        }
    }
    assert!(comments.contains(&format!("`{COMMENT_SHEBANG}`")) && comments.contains(&format!("`{COMMENT_FIXTURE_MARKER}`")), "{comments}");

    let secrets = describe(NO_SECRETS).expect("no-secrets describes itself");
    for (name, pattern) in SECRET_PATTERNS {
        assert!(secrets.contains(name) && secrets.contains(pattern), "{secrets}");
    }
    for word in SECRET_NAME_WORDS {
        assert!(secrets.contains(&format!("`{word}`")), "{secrets}");
    }
    for (first, second) in SECRET_NAME_PAIRS {
        assert!(secrets.contains(&format!("`{first} {second}`")), "{secrets}");
    }
    for number in [SECRET_KEY_MIN_LEN, SECRET_KEY_MIN_CLASSES, SECRET_KEY_MIN_RUN] {
        assert!(secrets.contains(&number.to_string()), "{secrets}");
    }
    assert!(secrets.contains(&format!("`{SECRET_FIXTURE_MARKER}`")) && secrets.contains(SECRET_ALLOWLIST), "{secrets}");

    let front = describe(FRONTMATTER).expect("frontmatter describes itself");
    for key in FRONTMATTER_REQUIRED {
        assert!(front.contains(&format!("`{key}`")), "{front}");
    }
    for value in CATEGORIES.iter().chain(STATUSES).chain(HISTORY_STATUSES) {
        assert!(front.contains(&format!("`{value}`")), "{front}");
    }
    assert!(front.contains(&format!("`{FRONTMATTER_DELIMITER}`")) && front.contains(FRONTMATTER_DATE), "{front}");

    for suite in HOST_SUITES {
        let rule = describe(suite.tool).unwrap_or_else(|| panic!("{} describes itself", suite.tool));
        for part in [suite.command, suite.suite, suite.what, suite.needs_the_mac] {
            assert!(rule.contains(part), "{rule}");
        }
        for other in HOST_SUITES.iter().filter(|other| other.tool != suite.tool) {
            assert!(!rule.contains(other.command) && !rule.contains(other.suite), "{} states its own suite alone: {rule}", suite.tool);
        }
    }
    assert_eq!(describe("builtin.not-there"), None, "a tool this control plane does not know states no rule");
}

#[test]
fn a_description_changes_when_the_rule_it_is_generated_from_changes() {
    let comments = describe(NO_COMMENTS).expect("no-comments describes itself");
    let wider = comment_description(&[CommentFamily { rule: "comment.rs", extensions: &["rs", "go"], markers: &["//", "/*"] }], COMMENT_SHEBANG, COMMENT_FIXTURE_MARKER);
    assert_ne!(comments, wider);
    assert!(wider.contains(".go") && !comments.contains(".go"), "{wider}");
    let other_fixture = comment_description(COMMENT_FAMILIES, COMMENT_SHEBANG, "another-fixture");
    assert!(other_fixture.contains("another-fixture") && !comments.contains("another-fixture"), "{other_fixture}");

    let secrets = describe(NO_SECRETS).expect("no-secrets describes itself");
    let new_shape = secret_description(&[("stripe-key", r"sk_live_[0-9]{10,}")], SECRET_NAME_WORDS, SECRET_NAME_PAIRS, SECRET_FIXTURE_MARKER, SECRET_ALLOWLIST, SECRET_KEY_MIN_LEN, SECRET_KEY_MIN_CLASSES, SECRET_KEY_MIN_RUN);
    assert!(new_shape.contains("stripe-key") && !secrets.contains("stripe-key"), "{new_shape}");
    let longer = secret_description(SECRET_PATTERNS, SECRET_NAME_WORDS, SECRET_NAME_PAIRS, SECRET_FIXTURE_MARKER, SECRET_ALLOWLIST, SECRET_KEY_MIN_LEN + 1, SECRET_KEY_MIN_CLASSES, SECRET_KEY_MIN_RUN);
    assert!(longer.contains(&format!("at least {} characters", SECRET_KEY_MIN_LEN + 1)) && !secrets.contains(&format!("at least {} characters", SECRET_KEY_MIN_LEN + 1)), "{longer}");
    let new_pair = secret_description(SECRET_PATTERNS, SECRET_NAME_WORDS, &[("client", "secret")], SECRET_FIXTURE_MARKER, SECRET_ALLOWLIST, SECRET_KEY_MIN_LEN, SECRET_KEY_MIN_CLASSES, SECRET_KEY_MIN_RUN);
    assert!(new_pair.contains("`client secret`") && !secrets.contains("`client secret`"), "{new_pair}");

    let front = describe(FRONTMATTER).expect("frontmatter describes itself");
    let fewer = frontmatter_description(FRONTMATTER_REQUIRED, CATEGORIES, &["draft", "final"], HISTORY_STATUSES, FRONTMATTER_DELIMITER, FRONTMATTER_DATE);
    assert!(front.contains("`retired`") && !fewer.contains("`retired`"), "{fewer}");
    let other_key = frontmatter_description(&["title", "category", "status", "updated", "owner"], CATEGORIES, STATUSES, HISTORY_STATUSES, FRONTMATTER_DELIMITER, FRONTMATTER_DATE);
    assert!(other_key.contains("`owner`") && !front.contains("`owner`"), "{other_key}");

    let events = describe(UI_EVENTS).expect("ui-events describes itself");
    let other_command = host_suite_description(UI_EVENTS_SUITE, "cd ui && cargo test --locked", "the front-end's real-event tests", "need GPUI's test platform, which builds on the Mac only");
    assert_ne!(events, other_command);
    assert!(other_command.contains("cargo test --locked`") && !other_command.contains("--features ui-tests"), "{other_command}");
}

#[test]
fn a_host_command_gets_the_build_cache_variables_or_none_at_all() {
    let d = crate::test_dir("host-command-build-cache");
    std::fs::create_dir_all(&d).unwrap();
    let cache = BuildCache { dir: d.join("cache").to_string_lossy().into_owned(), wrapper: Some("/opt/sccache".into()), basedir: None, note: None };
    let command = "printf '%s|%s|%s|%s|%s|%s' \"$RUSTC_WRAPPER\" \"$SCCACHE_DIR\" \"$SCCACHE_CACHE_SIZE\" \"$SCCACHE_SERVER_UDS\" \"$CARGO_INCREMENTAL\" \"${SANDBAR_NO_BUILD_CACHE:-none}\"";
    let (ok, out, _sweep) = host_command(&d, command, Duration::from_secs(30), &CancellationToken::new(), Some(&cache)).unwrap();
    assert!(ok, "{out}");
    assert_eq!(out, format!("/opt/sccache|{}|30G|{}/server.sock|0|none", cache.dir, cache.dir));
    let (ok, out, _sweep) = host_command(&d, "printf '%s' \"${RUSTC_WRAPPER:-plain}\"", Duration::from_secs(30), &CancellationToken::new(), None).unwrap();
    assert!(ok, "{out}");
    assert_eq!(out, "plain");
    let plain = BuildCache { dir: d.join("cache").to_string_lossy().into_owned(), wrapper: None, basedir: None, note: Some("no sccache".into()) };
    let command = "printf '%s|%s' \"${RUSTC_WRAPPER:-plain}\" \"${SANDBAR_NO_BUILD_CACHE:-none}\"";
    let (ok, out, _sweep) = host_command(&d, command, Duration::from_secs(30), &CancellationToken::new(), Some(&plain)).unwrap();
    assert!(ok, "{out}");
    assert_eq!(out, "plain|1", "a cache that was skipped is named so: the command cannot find a wrapper of its own and the receipt stays true");
    let _ = std::fs::remove_dir_all(&d);
}

fn repo(tag: &str) -> (PathBuf, RepoDiff) {
    let d = crate::test_dir(tag);
    std::fs::create_dir_all(&d).unwrap();
    git(&d, &["init", "-q", "-b", "main"]).unwrap();
    std::fs::write(d.join("base.txt"), "clean\n").unwrap();
    git(&d, &["add", "-A"]).unwrap();
    git(&d, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "init"]).unwrap();
    let base = git(&d, &["rev-parse", "HEAD"]).unwrap();
    (d.clone(), RepoDiff::new(tag, d, base.clone(), base))
}

fn commit(d: &Path, file: &str, text: &str, message: &str) -> String {
    std::fs::write(d.join(file), text).unwrap();
    git(d, &["add", "-A"]).unwrap();
    git(d, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", message]).unwrap();
    git(d, &["rev-parse", "HEAD"]).unwrap()
}

fn findings(d: &mut RepoDiff) -> Vec<Finding> {
    d.head = git(&d.worktree, &["rev-parse", "HEAD"]).unwrap();
    no_secrets(std::slice::from_ref(d), "t1", &[], Duration::from_secs(5)).unwrap()
}

#[test]
fn ui_events_is_a_builtin_tool_naming_the_release_command() {
    assert!(is_builtin(UI_EVENTS));
    assert!(BUILTIN_TOOLS.contains(&UI_EVENTS));
    assert_eq!(UI_EVENTS_COMMAND, "cd ui && cargo test --locked --release --features ui-tests");
    assert_eq!(host_suite(UI_EVENTS).map(|suite| suite.command), Some(UI_EVENTS_COMMAND));
}

#[test]
fn the_registry_of_a_control_source_is_read_from_its_const() {
    assert_eq!(registry_names(include_str!("../builtin.rs"), "BUILTIN_TOOLS"), BUILTIN_TOOLS);
    assert_eq!(registry_names(include_str!("../project.rs"), "BUILTIN_WORKFLOWS"), crate::project::BUILTIN_WORKFLOWS);
    assert!(registry_names(include_str!("../project.rs"), "BUILTIN_VERIFICATIONS").is_empty(), "an alias of another const defines nothing");
    assert!(registry_names("pub const OTHER: &[&str] = &[\"builtin.x\"];\nconst BUILTIN_TOOLS_EXTRA: &[&str] = &[\"builtin.y\"];\n", "BUILTIN_TOOLS").is_empty(), "a longer name is not this const");
    assert_eq!(registry_names("const BUILTIN_TOOLS: &[&str] = &[\"builtin.a\", \"builtin.b\"];", "BUILTIN_TOOLS"), vec!["builtin.a".to_owned(), "builtin.b".to_owned()]);
}

#[test]
fn an_unknown_tool_is_not_run_never_green_and_never_red() {
    let report = run("builtin.not-there", &[], "t1", &[], Path::new("sandbar.project"), Duration::from_secs(5), &CancellationToken::new(), None);
    assert_eq!(report.verdict, NOT_RUN);
    assert!(report.error.is_none() && report.findings.is_empty());
    assert_eq!(report.note.as_deref(), Some("builtin.not-there: not run: unknown to this control plane"));
    assert_eq!(unknown_warning("verification", "no-comments", "0.3.17"), "verification no-comments: not known to this control plane (0.3.17); needs a newer release");
}

#[test]
fn the_not_run_note_names_the_host_the_mac_gate_and_no_other_suite() {
    for suite in HOST_SUITES {
        let note = not_run_here(suite, "linux");
        assert!(note.starts_with("not run here:"), "{note}");
        assert!(note.contains("this host is linux"), "{note}");
        assert!(note.contains("Mac gate runs them there"), "{note}");
        for part in [suite.what, suite.needs_the_mac] {
            assert!(note.contains(part), "{note}");
        }
        for other in HOST_SUITES.iter().filter(|other| other.tool != suite.tool) {
            assert!(!note.contains(other.what), "{} names only its own suite: {note}", suite.tool);
        }
    }
    assert!(not_run_here(host_suite(UI_EVENTS).unwrap(), "linux").contains("builds on the Mac only"));
}

#[cfg(not(target_os = "macos"))]
#[test]
fn each_host_item_is_green_with_not_run_here_where_its_suite_cannot_run() {
    for suite in HOST_SUITES {
        let report = run_host_suite(suite, None, None, Duration::from_secs(5), &CancellationToken::new());
        assert_eq!(report.verdict, "green", "a host that cannot run it is never red: {report:?}");
        assert!(report.findings.is_empty());
        assert!(report.note.as_deref().unwrap_or("").starts_with("not run here:"), "{report:?}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_stopped_activity_starts_no_host_suite_and_an_item_names_only_its_own() {
    let (d, r) = repo("builtin-host-suites-stopped");
    std::fs::create_dir_all(d.join("ui")).unwrap();
    let stop = CancellationToken::new();
    stop.cancel();
    for suite in HOST_SUITES {
        let started = Instant::now();
        let report = run_host_suite(suite, Some(&r), None, Duration::from_secs(1800), &stop);
        assert!(started.elapsed() < Duration::from_secs(5), "nothing was run: {:?}", started.elapsed());
        assert_eq!(report.verdict, "red", "{report:?}");
        let error = report.error.as_deref().unwrap_or_default();
        assert!(error.starts_with(&format!("{}: `{}` was not started: {HOST_COMMAND_STOPPED_WHY}", suite.tool, suite.command)), "{error}");
        for other in HOST_SUITES.iter().filter(|other| other.tool != suite.tool) {
            assert!(!error.contains(other.command), "a red item names its own command alone: {error}");
        }
    }
    assert!(!d.join("target/debug").exists() && !d.join("ui/target").exists(), "no build was begun in the worktree");
    assert!(crate::housekeeping::holders(&crate::housekeeping::housekeeping_dir(&d)).is_empty(), "the hold the ui-events item takes before it runs is let go when nothing ran");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_red_ui_event_run_names_the_failed_tests() {
    let output = "running 2 tests\ntest a_clean_case ... ok\ntest findings_are_folded ... FAILED\nfailures:\n    findings_are_folded\n";
    assert_eq!(failing_test_names(output), vec!["findings_are_folded"]);
    assert!(failing_test_names("all green").is_empty());
}

#[test]
fn each_host_item_runs_one_suite_through_verify_sh_and_no_scan_builds_on_the_host() {
    let commands: Vec<&str> = HOST_SUITES.iter().map(|suite| suite.command).collect();
    assert_eq!(commands, [UI_EVENTS_COMMAND, PROCESS_TABLE_COMMAND, MAC_SANDBOX_COMMAND]);
    let suites: Vec<(&str, &str)> = HOST_SUITES.iter().map(|suite| (suite.suite, suite.tool.strip_prefix("builtin.").unwrap_or(suite.tool))).collect();
    assert_eq!(suites, [(UI_EVENTS_SUITE, "ui-events"), (PROCESS_TABLE_SUITE, "process-table"), (MAC_SANDBOX_SUITE, "mac-sandbox")], "each suite is named for what it runs, in the item's own name");
    for tool in [UI_EVENTS, PROCESS_TABLE, MAC_SANDBOX] {
        assert!(is_builtin(tool) && BUILTIN_TOOLS.contains(&tool), "{tool}");
    }
    for scan in [NO_SECRETS, NO_COMMENTS, FRONTMATTER] {
        assert!(host_suite(scan).is_none(), "{scan} reads the change and builds nothing on the host");
    }
    assert_eq!((PROCESS_TABLE_COMMAND, MAC_SANDBOX_COMMAND), ("sh verify.sh --process-table", "sh verify.sh --host-gate"));
    let gate = include_str!("../../../verify.sh");
    assert!(gate.contains("if [ \"${1:-}\" = --process-table ]; then"), "verify.sh knows the mode the item runs");
    assert!(gate.contains("if [ \"${1:-}\" = --host-gate ]; then"), "verify.sh knows the host-gate mode the item runs");
    assert!(gate.contains("command -v ps >/dev/null 2>&1 && ps -o pid= -p $$ >/dev/null 2>&1"), "verify.sh asks ps once before it decides");
    assert!(gate.contains("/usr/bin/sandbox-exec -p '(version 1)(allow default)' /usr/bin/true >/dev/null 2>&1"), "verify.sh asks sandbox-exec once before it decides that the host-gate tests can run");
    assert!(gate.contains("host_gate::tests::a_command_that_outlives_its_budget_is_killed_with_its_process_group"), "the host-gate suite names the test that builds on the Mac only");
    assert!(gate.contains("host_gate::tests::a_green_command_writes_its_output_and_a_write_outside_the_roots_is_denied"), "the host-gate suite names both tests only the Mac compiles");
    assert!(gate.contains(&format!("sccache_state=$cache_root/{}", crate::build_cache::SERVER_STATE)), "verify.sh records the server it started where detect() looks for it");
    assert!(gate.contains("--stop-server"), "verify.sh stops a server this environment did not start before it starts its own");
    assert!(gate.contains("SANDBAR_NO_BUILD_CACHE"), "verify.sh honours a verifier that found no usable cache server");
    assert!(!gate.contains("state_tmpdir"), "verify.sh attests on the pinned TMPDIR the daemon has, not the starter's process TMPDIR, so a verifier handed the pin reuses the server detect() started");
    assert!(gate.contains("[ \"$state_pinned\" = \"$sccache_tmp\" ]"), "verify.sh and detect() agree on the pin");
    assert!(!gate.contains("CARGO_INCREMENTAL TMPDIR"), "verify.sh does not move the build's TMPDIR to the daemon's: the process-table tests take their scratch from the build's own TMPDIR, and under the data directory the sweep would not see them");
    assert!(gate.contains("daemon TMPDIR $sccache_tmp"), "the receipt names the daemon's temporary directory, not the build's");
    assert!(gate.contains("the host-side process-table item runs them on the Mac (./verify.sh --process-table)"), "the gate names the item that runs the process-table tests where ps is missing");
    assert!(gate.contains("the host-side mac-sandbox item runs them on the Mac (./verify.sh --host-gate)"), "the gate names the item that runs the sandbox-exec tests where they cannot run");
    assert!(!gate.contains("ui-events item"), "no suite of another item is named under ui-events: the event tests are all it runs");
    let lookup = gate.find("find_toolchain || true\n").expect("verify.sh completes its own PATH before any branch runs cargo");
    for later in ["cargo test --locked -p sandbar-ctl --lib $profile -- --exact $process_table_tests", "cargo test --locked -p sandbar-ctl --lib $profile -- --exact $host_gate_tests", "cargo test --workspace --locked $profile"] {
        assert!(lookup < gate.find(later).unwrap_or_else(|| panic!("verify.sh runs {later}")), "the lookup comes before {later}");
    }
    assert!(gate.contains("cargo_home=${CARGO_HOME:-${HOME:+$HOME/.cargo}}") && gate.contains("\"${cargo_home:+$cargo_home/bin}\" /opt/homebrew/bin /usr/local/bin"), "verify.sh looks in the cargo home's bin (the home directory's by default), then the two Homebrew directories, in that order");
}

const STUB_CARGO: &str = "#!/bin/sh\nobject=target/debug/obj.$$.rcgu.o\nmkdir -p target/debug\nprintf 'o' > \"$object\"\nsleep \"${STUB_SLEEP:-0}\"\nif [ ! -f \"$object\" ]; then\n    printf 'ld: cannot find %s: No such file or directory\\n' \"$object\" >&2\n    exit 1\nfi\nprintf 'test result: ok. 1 passed; 0 failed; 0 ignored; finished in 0.00s\\n'\nexit 0\n";

pub(super) fn gate_worktree(tag: &str) -> (PathBuf, PathBuf) {
    let d = crate::test_dir(tag);
    let wt = d.join("wt");
    std::fs::create_dir_all(wt.join("ui/target/debug")).unwrap();
    std::fs::write(wt.join("ui/target/debug/built"), "a build the front-end workspace left behind\n").unwrap();
    std::fs::write(wt.join("verify.sh"), include_str!("../../../verify.sh")).unwrap();
    std::fs::write(wt.join("verify-layout.sh"), include_str!("../../../verify-layout.sh")).unwrap();
    git(&wt, &["init", "-q", "-b", "main"]).unwrap();
    std::fs::write(wt.join("gate.rs"), "fn gate() {}\n").unwrap();
    let stub = d.join("stub");
    std::fs::create_dir_all(&stub).unwrap();
    let cargo = stub.join("cargo");
    std::fs::write(&cargo, STUB_CARGO).unwrap();
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
    (d, std::fs::canonicalize(&wt).unwrap())
}

#[test]
fn the_layout_check_needs_no_temporary_file_and_is_red_when_it_checked_no_file() {
    use std::os::unix::fs::PermissionsExt as _;
    let layout = include_str!("../../../verify-layout.sh");
    assert!(!layout.contains("<<"), "a here-document needs a temporary file, and a shell that cannot make one runs the loop with no input:\n{layout}");
    let (d, wt) = gate_worktree("layout-never-green");
    let run = |dir: &Path, tmpdir: Option<&str>| {
        let mut command = std::process::Command::new("sh");
        command.arg("verify-layout.sh").current_dir(dir).stdin(std::process::Stdio::null());
        if let Some(t) = tmpdir {
            command.env("TMPDIR", t);
        }
        let out = command.output().unwrap();
        (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    };
    let (ok, out) = run(&wt, None);
    assert!(ok && out.contains("layout: 1 .rs file(s) checked; the longest is 1 lines (gate.rs)"), "{out}");
    let no_tmpdir = d.join("no-such-directory").to_string_lossy().into_owned();
    let (ok, out) = run(&wt, Some(&no_tmpdir));
    assert!(!ok, "a shell that cannot create a temporary file checks nothing:\n{out}");
    assert!(out.contains("layout: could not check: this shell cannot create a temporary file"), "{out}");
    std::fs::write(wt.join("long.rs"), "fn a() {}\n".repeat(1501)).unwrap();
    let (ok, out) = run(&wt, None);
    assert!(!ok, "a file of 1501 lines the ratchet does not list is a finding:\n{out}");
    assert!(out.contains("layout: long.rs is 1501 lines and may not be longer than 1500"), "{out}");
    std::fs::remove_file(wt.join("long.rs")).unwrap();
    std::fs::write(wt.join("layout-ratchet.txt"), "gate.rs\t1\n").unwrap();
    std::fs::write(wt.join("gate.rs"), "fn gate() {}\nfn more() {}\n").unwrap();
    let (ok, out) = run(&wt, None);
    assert!(!ok, "a listed file that grew by one line is a finding:\n{out}");
    assert!(out.contains("layout: gate.rs is 2 lines and may not be longer than 1"), "{out}");
    std::fs::remove_file(wt.join("layout-ratchet.txt")).unwrap();
    std::fs::write(wt.join("gate.rs"), "fn gate() {}\n").unwrap();
    std::fs::set_permissions(wt.join("gate.rs"), std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(wt.join("gate.rs")).is_err() {
        let (ok, out) = run(&wt, None);
        assert!(!ok, "a file whose lines cannot be read is nothing measured:\n{out}");
        assert!(out.contains("layout: could not check: gate.rs cannot be read here"), "{out}");
    }
    std::fs::set_permissions(wt.join("gate.rs"), std::fs::Permissions::from_mode(0o644)).unwrap();
    git(&wt, &["add", "gate.rs"]).unwrap();
    std::fs::remove_file(wt.join("gate.rs")).unwrap();
    let (ok, out) = run(&wt, None);
    assert!(!ok, "a listed file that is not on disk is nothing checked:\n{out}");
    assert!(out.contains("layout: could not check: git listed .rs files but none of them could be read here"), "{out}");
    std::fs::remove_dir_all(wt.join(".git")).unwrap();
    let (ok, out) = run(&wt, None);
    assert!(!ok, "a tree git lists no .rs file for is nothing checked:\n{out}");
    assert!(out.contains("layout: could not check: git lists no .rs file here"), "{out}");
    assert!(out.contains("a check that measured nothing is not a pass"), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

fn start_gate(wt: &Path, sleep: &str) -> std::process::Child {
    let stub = wt.parent().unwrap().join("stub");
    let mut command = std::process::Command::new("sh");
    command
        .arg("verify.sh")
        .current_dir(wt)
        .env("PWD", wt)
        .env("STUB_SLEEP", sleep)
        .env("PATH", format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", stub.display()))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    for name in ["CARGO_TARGET_DIR", "SANDBAR_UI_TARGET_DIR", "SANDBAR_SCCACHE_DIR", "SCCACHE_DIR", "SANDBAR_HOME", "RUSTC_WRAPPER", "SCCACHE_SERVER_UDS"] {
        command.env_remove(name);
    }
    command.spawn().unwrap()
}

pub(super) fn gate_output(child: std::process::Child) -> (bool, String) {
    let out = child.wait_with_output().unwrap();
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.success(), text)
}

fn removal_line(wt: &Path, target: &str) -> String {
    format!("verify: removing {}/{target} (the build output the receipt does not need)", wt.display())
}

#[test]
fn two_gate_runs_in_one_worktree_both_finish_and_the_last_one_removes_the_build_output() {
    let (d, wt) = gate_worktree("gate-concurrent-runs");
    let first = start_gate(&wt, "1");
    let second = start_gate(&wt, "3");
    let (first_ok, first_out) = gate_output(first);
    let (second_ok, second_out) = gate_output(second);
    assert!(first_ok, "the run that finished first linked against its own objects:\n{first_out}");
    assert!(second_ok, "the run still linking when the other finished did too (261208-Ltxb):\n{second_out}");
    assert!(second_out.contains(&removal_line(&wt, "target/debug")), "the last holder removes the debug build:\n{second_out}");
    assert!(second_out.contains(&removal_line(&wt, "ui/target/debug")), "and the front-end's:\n{second_out}");
    assert!(!first_out.contains("verify: removing "), "the first run removed nothing another run was still building:\n{first_out}");
    assert!(!wt.join("target/debug").exists(), "target/debug is gone once both runs are done");
    assert!(!wt.join("ui/target/debug").exists(), "ui/target/debug is gone once both runs are done");
    let left: Vec<PathBuf> = std::fs::read_dir(wt.join("target/.verify-housekeeping/runs")).unwrap().map(|e| e.unwrap().path()).collect();
    assert!(left.is_empty(), "no run left its marker behind: {left:?}");
    let _ = std::fs::remove_dir_all(&d);
}

fn start_attached_gate(wt: &Path, cache: &Path, socket: &Path, wrapper: &Path) -> std::process::Child {
    let stub = wt.parent().unwrap().join("stub");
    let mut command = std::process::Command::new("sh");
    command
        .arg("verify.sh")
        .current_dir(wt)
        .env("PWD", wt)
        .env("STUB_SLEEP", "0")
        .env("PATH", format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", stub.display()))
        .env(ATTACHED_ENV, "1")
        .env("SANDBAR_SCCACHE_DIR", cache)
        .env("SCCACHE_SERVER_UDS", socket)
        .env("RUSTC_WRAPPER", wrapper)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    for name in ["CARGO_TARGET_DIR", "SANDBAR_UI_TARGET_DIR", "SCCACHE_DIR", "SANDBAR_HOME", "SANDBAR_SCCACHE", "SANDBAR_NO_BUILD_CACHE", "SANDBAR_SCCACHE_BASEDIR", "SCCACHE_BASEDIRS"] {
        command.env_remove(name);
    }
    command.spawn().unwrap()
}

#[test]
fn a_gate_handed_the_control_planes_daemon_attaches_to_it_and_starts_none() {
    let (d, wt) = gate_worktree("gate-attached");
    let short = PathBuf::from("target").join(format!("gate-attached-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&short);
    std::fs::create_dir_all(&short).unwrap();
    let cache = std::fs::canonicalize(&short).unwrap();
    let log = d.join("wrapper.log");
    let wrapper = d.join("sccache");
    std::fs::write(&wrapper, format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nexit 0\n", log.display())).unwrap();
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let socket = cache.join("server.sock");
    let listener = std::os::unix::net::UnixListener::bind(short.join("server.sock")).unwrap();
    let (ok, out) = gate_output(start_attached_gate(&wt, &cache, &socket, &wrapper));
    drop(listener);
    assert!(ok, "the gate is green with the cache attached:\n{out}");
    assert!(out.contains("attached to the daemon the control plane owns; this run starts none"), "{out}");
    assert!(out.contains(&format!("server {}", socket.display())), "the receipt names the daemon it used: {out}");
    assert!(!log.exists(), "the wrapper was never run, so nothing was started or stopped: {}", std::fs::read_to_string(&log).unwrap_or_default());
    assert!(socket.exists(), "the daemon's socket is left where it is");
    assert!(!cache.join("server.state").exists(), "this run records no server of its own");

    std::fs::remove_file(&socket).unwrap();
    let (ok, out) = gate_output(start_attached_gate(&wt, &cache, &socket, &wrapper));
    assert!(ok, "a daemon that is not there leaves the build plain and green:\n{out}");
    assert!(out.contains(&format!("the control plane's sccache daemon is not on {}", socket.display())), "{out}");
    assert!(out.contains("plain rustc"), "{out}");
    assert!(!log.exists(), "nothing was started to take its place: {}", std::fs::read_to_string(&log).unwrap_or_default());
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&short);
}

#[test]
fn one_gate_run_alone_still_removes_the_build_output_and_says_so() {
    let (d, wt) = gate_worktree("gate-single-run");
    let (ok, out) = gate_output(start_gate(&wt, "0"));
    assert!(ok, "one run alone is green:\n{out}");
    for target in ["target/debug", "ui/target/debug"] {
        assert!(out.contains(&removal_line(&wt, target)), "the line reads as it always has for {target}:\n{out}");
        assert!(!wt.join(target).exists(), "{target} is gone");
    }
    assert!(!wt.join("target/.verify-housekeeping/clean").exists(), "the clean lock is released");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_gate_run_that_is_not_the_last_holder_leaves_the_build_output_alone() {
    let (d, wt) = gate_worktree("gate-other-holder");
    let other = wt.join("target/.verify-housekeeping/runs/run.held");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("owner"), "another run of this worktree\n").unwrap();
    let (ok, out) = gate_output(start_gate(&wt, "0"));
    assert!(ok, "the run itself is green:\n{out}");
    assert!(!out.contains("verify: removing "), "a run that is not the last holder removes nothing:\n{out}");
    assert!(wt.join("target/debug").exists(), "the other run's build stays where it is");
    assert!(other.exists(), "another run's marker is not this run's to remove");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_gate_leaves_the_front_end_build_to_a_host_suite_holding_the_worktree_and_that_suite_removes_it_when_it_is_last() {
    let (d, wt) = gate_worktree("gate-suite-holder");
    let hold = crate::housekeeping::Housekeeping::start(&wt);
    let (ok, out) = gate_output(start_gate(&wt, "0"));
    assert!(ok && !out.contains("verify: removing ") && wt.join("ui/target/debug").exists(), "the gate's run is not the last holder while the suite holds: {out}");
    hold.finish(&[wt.join("ui/target")]);
    assert!(!wt.join("ui/target").exists() && wt.join("target/debug").exists(), "the suite, last, removes the front-end's build and only that");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_gate_that_cannot_run_the_host_gate_tests_names_them_instead_of_passing_quietly() {
    let (d, wt) = gate_worktree("gate-host-gate-not-run");
    let stub = d.join("stub");
    std::fs::write(stub.join("uname"), "#!/bin/sh\nprintf '%s\\n' Linux\n").unwrap();
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(stub.join("uname"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let (ok, out) = gate_output(start_gate(&wt, "0"));
    assert!(ok, "the gate stays green where the host-gate tests cannot run:\n{out}");
    assert!(out.contains("host-gate: not run:"), "{out}");
    assert!(out.contains("compiled on the Mac only"), "{out}");
    for name in ["host_gate::tests::a_green_command_writes_its_output_and_a_write_outside_the_roots_is_denied", "host_gate::tests::a_command_that_outlives_its_budget_is_killed_with_its_process_group"] {
        assert!(out.contains(name), "{out}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

fn start_gate_without_cargo_on_the_path(wt: &Path, args: &[&str], home: Option<&Path>, cargo_home: Option<&Path>) -> std::process::Child {
    let mut command = std::process::Command::new("sh");
    command
        .arg("verify.sh")
        .args(args)
        .current_dir(wt)
        .env("PWD", wt)
        .env("STUB_SLEEP", "0")
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    for name in ["CARGO_TARGET_DIR", "SANDBAR_UI_TARGET_DIR", "SANDBAR_SCCACHE_DIR", "SCCACHE_DIR", "SANDBAR_HOME", "RUSTC_WRAPPER", "SCCACHE_SERVER_UDS", "SANDBAR_SCCACHE", "SANDBAR_NO_BUILD_CACHE", ATTACHED_ENV, "CARGO_HOME", "HOME"] {
        command.env_remove(name);
    }
    if let Some(home) = home {
        command.env("HOME", home);
    }
    if let Some(cargo_home) = cargo_home {
        command.env("CARGO_HOME", cargo_home);
    }
    command.spawn().unwrap()
}

fn toolchain_stub(dir: &Path, ran: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::create_dir_all(dir).unwrap();
    let cargo = dir.join("cargo");
    std::fs::write(&cargo, format!("#!/bin/sh\nprintf '%s\\n' \"$0\" >> '{}'\n{}", ran.display(), STUB_CARGO.trim_start_matches("#!/bin/sh\n"))).unwrap();
    std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
    cargo
}

fn took_line(dir: &Path, cargo_home: &Path) -> String {
    format!("verify: cargo is not on the PATH; this run takes {}/cargo (the first of {}/bin, /opt/homebrew/bin and /usr/local/bin that has one)", dir.display(), cargo_home.display())
}

fn assert_ran_only(ran: &Path, cargo: &Path) {
    let lines: Vec<String> = std::fs::read_to_string(ran).unwrap().lines().map(str::to_owned).collect();
    assert!(!lines.is_empty(), "no cargo ran: nothing was written to {}", ran.display());
    assert!(lines.iter().all(|l| l == &cargo.display().to_string()), "every cargo the gate ran is the one it named: {lines:?}");
}

#[test]
fn a_gate_run_whose_path_has_no_cargo_takes_the_first_toolchain_directory_that_has_one_and_says_which() {
    let (d, wt) = gate_worktree("gate-toolchain-lookup");
    let person = d.join("person");
    let ran = d.join("ran");
    let home_cargo = toolchain_stub(&person.join(".cargo/bin"), &ran);
    let elsewhere = d.join("elsewhere");
    let elsewhere_cargo = toolchain_stub(&elsewhere.join("bin"), &ran);

    let (ok, out) = gate_output(start_gate_without_cargo_on_the_path(&wt, &[], Some(&person), None));
    assert!(ok, "the gate is green with a cargo only under the home directory:\n{out}");
    assert!(out.contains(&took_line(home_cargo.parent().unwrap(), &person.join(".cargo"))), "the receipt says which one it took: {out}");
    assert_ran_only(&ran, &home_cargo);

    std::fs::remove_file(&ran).unwrap();
    let (ok, out) = gate_output(start_gate_without_cargo_on_the_path(&wt, &[], Some(&d.join("no-home-here")), Some(&elsewhere)));
    assert!(ok, "the gate is green when only the cargo home names one, as under a control plane whose HOME is not the person's:\n{out}");
    assert!(out.contains(&took_line(elsewhere_cargo.parent().unwrap(), &elsewhere)), "the receipt says which one it took: {out}");
    assert_ran_only(&ran, &elsewhere_cargo);

    std::fs::remove_file(&ran).unwrap();
    let (ok, out) = gate_output(start_gate(&wt, "0"));
    assert!(ok, "the gate is green with a cargo on the PATH:\n{out}");
    assert!(!out.contains("cargo is not on the PATH"), "a cargo on the PATH keeps its place, and nothing is said: {out}");
    assert!(!ran.exists(), "nothing under a home directory ran");

    if !["/opt/homebrew/bin/cargo", "/usr/local/bin/cargo"].iter().any(|p| std::fs::metadata(p).map(|m| m.is_file()).unwrap_or(false)) {
        let (ok, out) = gate_output(start_gate_without_cargo_on_the_path(&wt, &[], Some(&d.join("no-home-here")), None));
        assert!(!ok, "with no cargo anywhere the gate cannot build:\n{out}");
        assert!(out.contains(&format!("verify: cargo is neither on the PATH nor in {}/.cargo/bin, /opt/homebrew/bin and /usr/local/bin; the gate cannot build here", d.join("no-home-here").display())), "the gate says where it looked before it gave up: {out}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_gate_raises_how_many_files_a_run_may_open_and_never_lowers_it() {
    let gate = include_str!("../../../verify.sh");
    let raise = gate.find("open_files=$(ulimit -n").expect("verify.sh reads its open-file limit before any cargo runs");
    for later in ["cargo test --locked -p sandbar-ctl --lib $profile -- --exact $process_table_tests", "cargo test --locked -p sandbar-ctl --lib $profile -- --exact $host_gate_tests", "sh ./verify-layout.sh\ncargo_run cargo test --workspace --locked $profile"] {
        assert!(raise < gate.find(later).unwrap_or_else(|| panic!("verify.sh runs {later}")), "the raise comes before {later}");
    }
    assert!(gate.contains("for wanted in 4096 2048 1024; do") && gate.contains("ulimit -S -n \"$wanted\""), "the soft limit alone rises to the first of three values the hard limit allows: {gate}");
    assert!(gate.contains("if [ \"$wanted\" -le \"$open_files\" ]; then"), "a limit that is already high enough is left alone: {gate}");

    let hard = std::process::Command::new("sh").args(["-c", "ulimit -Hn"]).output().unwrap();
    let hard = String::from_utf8_lossy(&hard.stdout).trim().to_owned();
    let expected = [4096usize, 2048, 1024].into_iter().find(|n| hard == "unlimited" || hard.parse::<usize>().is_ok_and(|h| *n <= h));
    let Some(expected) = expected else {
        eprintln!("note: this host's hard open-file limit is {hard}; the gate cannot raise it here, so the raise was not measured");
        return;
    };
    let (d, wt) = gate_worktree("gate-open-files");
    let seen = d.join("seen");
    let cargo = d.join("stub/cargo");
    std::fs::write(&cargo, format!("#!/bin/sh\nprintf '%s\\n' \"$(ulimit -n)\" >> '{}'\n{}", seen.display(), STUB_CARGO.trim_start_matches("#!/bin/sh\n"))).unwrap();
    let start = |start: &str| {
        let mut command = std::process::Command::new("sh");
        command
            .args(["-c", &format!("ulimit -S -n {start}; exec sh verify.sh")])
            .current_dir(&wt)
            .env("PWD", &wt)
            .env("STUB_SLEEP", "0")
            .env("PATH", format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", d.join("stub").display()))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        for name in ["CARGO_TARGET_DIR", "SANDBAR_UI_TARGET_DIR", "SANDBAR_SCCACHE_DIR", "SCCACHE_DIR", "SANDBAR_HOME", "RUSTC_WRAPPER", "SCCACHE_SERVER_UDS"] {
            command.env_remove(name);
        }
        command.spawn().unwrap()
    };
    let every_cargo_saw = |expected: usize| {
        let lines: Vec<String> = std::fs::read_to_string(&seen).unwrap().lines().map(str::to_owned).collect();
        assert!(!lines.is_empty() && lines.iter().all(|l| l == &expected.to_string()), "every cargo the gate ran may open {expected} files: {lines:?}");
    };

    let (ok, out) = gate_output(start("128"));
    assert!(ok, "the gate is green where it started with 128 files:\n{out}");
    every_cargo_saw(expected);
    assert!(out.contains(&format!("verify: this run may open {expected} files at once; it started with 128, and the workspace's test binaries run their tests side by side")), "the receipt says the gate raised the limit:\n{out}");

    std::fs::remove_file(&seen).unwrap();
    let (ok, out) = gate_output(start(&expected.to_string()));
    assert!(ok, "the gate is green where its limit was already high enough:\n{out}");
    every_cargo_saw(expected);
    assert!(!out.contains("may open"), "a limit that needed no raise is not announced:\n{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[cfg(target_os = "macos")]
#[test]
fn the_host_gate_suite_runs_on_a_cargo_the_path_did_not_have() {
    if !crate::host_gate::available() {
        eprintln!("note: sandbox-exec is not available here; the host-gate mode was not exercised");
        return;
    }
    let (d, wt) = gate_worktree("gate-host-gate-toolchain");
    let person = d.join("person");
    let ran = d.join("ran");
    let cargo = toolchain_stub(&person.join(".cargo/bin"), &ran);
    std::fs::write(&cargo, format!("#!/bin/sh\nprintf '%s\\n' \"$0\" >> '{}'\ntest host_gate::tests::a_green_command_writes_its_output_and_a_write_outside_the_roots_is_denied ... ok\ntest host_gate::tests::a_command_that_outlives_its_budget_is_killed_with_its_process_group ... ok\n", ran.display())).unwrap();
    let (ok, out) = gate_output(start_gate_without_cargo_on_the_path(&wt, &["--host-gate"], Some(&person), None));
    assert!(ok, "the host-gate suite is green on a cargo the PATH did not have:\n{out}");
    assert!(out.contains("host-gate: 2 of 2 listed tests ran under sandbox-exec"), "{out}");
    assert!(out.contains(&took_line(cargo.parent().unwrap(), &person.join(".cargo"))), "the receipt says which one it took: {out}");
    assert_eq!(std::fs::read_to_string(&ran).unwrap(), format!("{}\n", cargo.display()), "the suite's tests ran on the cargo the gate named");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_failure_in_a_suite_is_red_under_its_own_item_and_names_no_other() {
    let table = host_suite(PROCESS_TABLE).unwrap();
    let red = Ok((false, "test cli::procs::tests::the_sweep_stops_a_child_through_its_parent_chain ... ok\ntest cli::procs::tests::the_status_line_names_a_leftover_under_a_task_directory ... FAILED\n".to_owned(), json!({"count": 0})));
    let err = suite_result(table, red, None).unwrap_err();
    assert!(err.starts_with("builtin.process-table: `sh verify.sh --process-table` exited non-zero; failing: cli::procs::tests::the_status_line_names_a_leftover_under_a_task_directory"), "{err}");
    assert!(!err.contains(UI_EVENTS), "{err}");
    for other in HOST_SUITES.iter().filter(|other| other.tool != PROCESS_TABLE) {
        assert!(!err.contains(other.command), "{err}");
    }
    let green = |tool: &str, output: &str| suite_result(host_suite(tool).unwrap(), Ok((true, output.to_owned(), json!({"count": 0}))), None).unwrap();
    assert_eq!(green(UI_EVENTS, "test result: ok. 124 passed; 0 failed; 2 ignored; finished in 1.9s\n"), "ui-events: 124 passed, 2 ignored");
    assert_eq!(green(PROCESS_TABLE, "test result: ok. 8 passed; 0 failed; 0 ignored\n"), "process-table: 8 passed");
    assert_eq!(green(MAC_SANDBOX, "test result: ok. 2 passed; 0 failed; 0 ignored\n"), "mac-sandbox: 2 passed");
}

#[test]
fn each_host_item_is_dispatched_by_its_own_tool_name() {
    for suite in HOST_SUITES {
        let report = run(suite.tool, &[], "t1", &[], Path::new("sandbar.project"), Duration::from_secs(5), &CancellationToken::new(), None);
        if cfg!(target_os = "macos") {
            let error = report.error.as_deref().unwrap_or_default();
            assert_eq!(report.verdict, "red", "{report:?}");
            assert!(error.starts_with(&format!("{}: no worktree to run in", suite.tool)), "{error}");
        } else {
            assert_eq!(report.verdict, "green", "{report:?}");
            assert!(report.note.as_deref().unwrap_or_default().starts_with("not run here:"), "{report:?}");
        }
    }
}

#[test]
fn a_green_note_carries_what_a_test_said_it_could_not_measure_on_this_host() {
    let table = host_suite(PROCESS_TABLE).unwrap();
    let said = "running 2 tests\ntest a ... ok\nunmeasured on this host: up_waits_for_x: this host's lsof names no holder of a port a child holds\ntest b ... ok\ntest result: ok. 2 passed; 0 failed; 0 ignored\n";
    let note = suite_result(table, Ok((true, said.to_owned(), json!({"count": 0}))), None).unwrap();
    assert_eq!(note, "process-table: 2 passed; unmeasured on this host: up_waits_for_x: this host's lsof names no holder of a port a child holds");
    let twice = "unmeasured on this host: a: one\nunmeasured on this host: b: two\ntest result: ok. 2 passed; 0 failed; 0 ignored\n";
    let note = suite_result(table, Ok((true, twice.to_owned(), json!({"count": 0}))), None).unwrap();
    assert_eq!(note, "process-table: 2 passed; unmeasured on this host: a: one; b: two");
    let quiet = "test result: ok. 2 passed; 0 failed; 0 ignored\n";
    assert_eq!(suite_result(table, Ok((true, quiet.to_owned(), json!({"count": 0}))), None).unwrap(), "process-table: 2 passed");
    let red = Ok((false, "unmeasured on this host: a: one\ntest b ... FAILED\n".to_owned(), json!({"count": 0})));
    assert!(suite_result(table, red, None).unwrap_err().starts_with("builtin.process-table: `sh verify.sh --process-table` exited non-zero; failing: b"), "a red names its failure; what went unmeasured is on the output it quotes");
}

#[test]
fn test_counts_sum_what_cargo_prints_per_test_binary() {
    let output = "running 2 tests\ntest a ... ok\ntest result: ok. 124 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 1.95s\n\n     Running unittests src/lib.rs\nrunning 1 test\ntest result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; finished in 0.01s\n   Doc-tests x\ntest result: ok. 0 passed; 0 failed; 0 ignored\n";
    assert_eq!(test_counts(output), (127, 0, 2));
    assert_eq!(test_counts("test result: FAILED. 1 passed; 2 failed; 0 ignored; finished in 0.00s"), (1, 2, 0));
    assert_eq!(test_counts("running 0 tests\n"), (0, 0, 0));
    assert_eq!(passed_ignored(output), "127 passed, 2 ignored");
    assert_eq!(passed_ignored("test result: ok. 8 passed; 0 failed; 0 ignored"), "8 passed");
}

#[test]
fn a_suite_that_ran_no_test_is_red_and_a_green_one_says_how_many_ran() {
    let table = host_suite(PROCESS_TABLE).unwrap();
    let events = host_suite(UI_EVENTS).unwrap();
    let quiet = Ok((true, "running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored\n".to_owned(), json!({"count": 0})));
    let err = suite_result(table, quiet, None).unwrap_err();
    assert!(err.contains(&format!("builtin.process-table: `{PROCESS_TABLE_COMMAND}` exited zero but ran no test")), "{err}");
    let green = Ok((true, "test result: ok. 8 passed; 0 failed; 0 ignored\n".to_owned(), json!({"count": 0})));
    assert_eq!(suite_result(table, green, None).unwrap(), "process-table: 8 passed");
    let ran = Ok((true, "test result: ok. 124 passed; 0 failed; 2 ignored; finished in 1.9s\n".to_owned(), json!({"count": 0})));
    assert_eq!(suite_result(events, ran, None).unwrap(), "ui-events: 124 passed, 2 ignored");
    let red = Ok((false, "test a_clean_case ... ok\ntest the_sweep_stops_y ... FAILED\nfailures:\n    the_sweep_stops_y\n".to_owned(), json!({"count": 0})));
    let err = suite_result(table, red, None).unwrap_err();
    assert!(err.contains(&format!("builtin.process-table: `{PROCESS_TABLE_COMMAND}` exited non-zero; failing: the_sweep_stops_y")), "{err}");
    assert!(err.contains("last output:"), "{err}");
    let timed_out = Err(anyhow::anyhow!("`{PROCESS_TABLE_COMMAND}` timed out after 600 s"));
    let err = suite_result(table, timed_out, None).unwrap_err();
    assert!(err.contains("timed out after 600 s"), "{err}");
}

#[test]
fn a_compile_that_cannot_make_a_temporary_file_names_the_cache_daemon_and_not_the_tests() {
    let d = crate::test_dir("builtin-cache-tempdir");
    std::fs::create_dir_all(&d).unwrap();
    let cache = BuildCache { dir: d.join("cache").to_string_lossy().into_owned(), wrapper: Some("/opt/sccache".into()), basedir: None, note: Some("server /opt/cache/server.sock: reused".into()) };
    let state = Path::new(&cache.dir).join(crate::build_cache::SERVER_STATE);
    std::fs::create_dir_all(state.parent().unwrap()).unwrap();
    std::fs::write(&state, "socket=/opt/cache/server.sock\ninode=1\ntmpdir=/runs/some-round/state/agent-1/tmp\nhome=/runs/some-round/state/agent-1/home\npinned=/opt/cache/tmp\n").unwrap();
    let output = "Compiling ring v0.17.8\nclang: error: unable to make temporary file: Operation not permitted\nerror: failed to run custom build command\n";
    let err = suite_result(host_suite(UI_EVENTS).unwrap(), Ok((false, output.to_owned(), json!({"count": 0}))), Some(&cache)).unwrap_err();
    assert!(err.contains(CACHE_TEMP_FAILURE), "{err}");
    assert!(err.contains("the shared build cache's daemon, not the tree"), "{err}");
    assert!(err.contains(&cache.socket().display().to_string()), "the cause names the socket to stop: {err}");
    assert!(err.contains(&format!("pinned to {}", cache.tmp().display())), "the cause names the daemon's own temporary directory: {err}");
    assert!(err.contains("/runs/some-round/state/agent-1/tmp"), "the cause names the starter's TMPDIR from the record, not the verifier's: {err}");
    assert!(err.contains("No test failed"), "{err}");
    assert!(err.contains("replaces a daemon whose pinned temporary directory is gone, when no measuring is attached to it") && !err.contains("replaces a daemon this environment did not start"), "the advice names the rule detect keeps: {err}");
    let no_cache = cache_tempdir_cause(output, None).unwrap();
    assert!(!no_cache.contains("the shared build cache's daemon"), "with no cache there is no daemon to blame: {no_cache}");
    assert!(no_cache.contains("the build's own temporary directory"), "{no_cache}");
    let plain = "test a_clean_case ... FAILED\nfailures:\n    a_clean_case\n";
    let err = suite_result(host_suite(UI_EVENTS).unwrap(), Ok((false, plain.to_owned(), json!({"count": 0}))), Some(&cache)).unwrap_err();
    assert!(!err.contains("the shared build cache's daemon"), "a red that is not the cache is a plain red: {err}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_cache_note_says_the_cache_was_skipped_when_it_could_not_be_used() {
    let skipped = BuildCache { dir: "/data/cache".into(), wrapper: None, basedir: None, note: Some("`sccache --start-server` exited 3: no cache volume; the cache was skipped: the build uses plain rustc and no shared cache (cache /data/cache, server socket /data/cache/server.sock)".into()) };
    let note = cache_note(Some(&skipped));
    assert!(note.contains("the cache was skipped") && note.contains("plain rustc"), "{note}");
    assert!(cache_note(None).contains("no shared build cache was configured"), "{}", cache_note(None));
    let used = BuildCache { dir: "/data/cache".into(), wrapper: Some("/opt/sccache".into()), basedir: None, note: Some("server /data/cache/server.sock: reused the server this environment started under TMPDIR /tmp".into()) };
    let note = cache_note(Some(&used));
    assert!(note.contains("sccache /opt/sccache") && note.contains("server /data/cache/server.sock: reused"), "{note}");
}

#[test]
fn a_timed_out_host_command_takes_its_process_group_with_it() {
    let d = crate::test_dir("builtin-host-command-group");
    std::fs::create_dir_all(&d).unwrap();
    let pid_file = d.join("child.pid");
    let command = format!("sleep 20 & echo $! > '{}' ; wait", pid_file.display());
    let started = Instant::now();
    let err = host_command(&d, &command, Duration::from_secs(1), &CancellationToken::new(), None).unwrap_err();
    assert!(format!("{err:#}").contains("timed out after 1 s"), "{err:#}");
    assert!(started.elapsed() < Duration::from_secs(12), "the wait ends at the deadline, not with the command: {:?}", started.elapsed());
    let pid: u32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
    if signals_refused(pid) {
        eprintln!("note: this environment refuses to signal the command's children; the group kill is not exercised here");
        let _ = std::fs::remove_dir_all(d);
        return;
    }
    for _ in 0..50 {
        if !crate::cli::procs::alive(pid) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!crate::cli::procs::alive(pid), "the command's children die with it");
    let _ = std::fs::remove_dir_all(d);
}

fn the_child_of(pid_file: &Path) -> Option<u32> {
    std::fs::read_to_string(pid_file).ok().and_then(|s| s.trim().parse().ok())
}

fn dies_within_a_moment(pid: u32) -> bool {
    for _ in 0..50 {
        if !crate::cli::procs::alive(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    !crate::cli::procs::alive(pid)
}

#[test]
fn a_stopped_host_command_is_never_started_or_is_killed_where_it_stands() {
    let d = crate::test_dir("builtin-host-command-stopped");
    std::fs::create_dir_all(&d).unwrap();
    let marker = d.join("ran");
    let stopped = CancellationToken::new();
    stopped.cancel();
    let command = format!("touch '{}' ; sleep 30", marker.display());
    let err = format!("{:#}", host_command(&d, &command, Duration::from_secs(60), &stopped, None).unwrap_err());
    assert!(err.contains(&format!("`{command}` was not started: {HOST_COMMAND_STOPPED_WHY}")), "{err}");
    assert!(!marker.exists(), "a stopped activity starts nothing");

    let pid_file = d.join("child.pid");
    let command = format!("sleep 20 & echo $! > '{}' ; wait", pid_file.display());
    let stop = CancellationToken::new();
    let (tx, rx) = std::sync::mpsc::channel();
    let (dir, command_again, stop_again) = (d.clone(), command.clone(), stop.clone());
    std::thread::spawn(move || {
        let _ = tx.send(host_command(&dir, &command_again, Duration::from_secs(60), &stop_again, None));
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    let child = loop {
        if let Some(pid) = the_child_of(&pid_file) {
            break pid;
        }
        assert!(Instant::now() < deadline, "the command started and wrote its child's pid");
        std::thread::sleep(Duration::from_millis(20));
    };
    let stopped_at = Instant::now();
    stop.cancel();
    let err = format!("{:#}", rx.recv_timeout(Duration::from_secs(20)).unwrap().unwrap_err());
    assert!(err.contains(&format!("`{command}` was stopped, {HOST_COMMAND_STOPPED_WHY}; last output:")), "{err}");
    assert!(stopped_at.elapsed() < Duration::from_secs(10), "the stop ends the wait, not the command's own budget: {:?}", stopped_at.elapsed());
    if signals_refused(child) {
        eprintln!("note: this environment refuses to signal the command's children; the group kill is not exercised here");
        let _ = std::fs::remove_dir_all(d);
        return;
    }
    assert!(dies_within_a_moment(child), "the command's children die with it");
    let _ = std::fs::remove_dir_all(d);
}

fn signals_refused(pid: u32) -> bool {
    let sent = unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
    sent != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[test]
fn each_rule_matches_a_positive_and_not_its_near_miss() {
    let (d, mut r) = repo("builtin-rules");
    let text = [
        "openai = sk-abcdefghijklmnopqrst", // no-secrets-test
        "short = sk-xxxx",
        "aws = AKIAABCDEFGHIJKLMNOP", // no-secrets-test
        "aws short = AKIAABC",
        "github = ghp_abcdefghijklmnopqrstuvwxyz", // no-secrets-test
        "slack = xoxb-1234567890-abcdef", // no-secrets-test
        "google = AIzaabcdefghijklmnopqrstuvwxyz012345", // no-secrets-test
        "jwt = eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abcdefghijk", // no-secrets-test
        "-----BEGIN RSA PRIVATE KEY-----", // no-secrets-test
        "api_key = \"AbCdEf123456!xyz\"", // no-secrets-test
        "api_key = \"\"",
        "the API_KEY variable is documented here without a value",
    ].join("\n");
    commit(&d, "secrets.txt", &text, "add samples");
    let f = findings(&mut r);
    assert!(f.iter().any(|x| x.rule == "openai-key" && x.file == "secrets.txt" && x.line == 1), "{f:?}");
    assert!(!f.iter().any(|x| x.excerpt.contains("abcdefghijklmnopqrst")), "the secret is not in the finding: {f:?}");
    for rule in ["aws-access-key", "github-token", "slack-token", "google-api-key", "jwt", "private-key", "assigned-secret"] {
        assert!(f.iter().any(|x| x.rule == rule), "{rule} not found in {f:?}");
    }
    assert_eq!(f.iter().filter(|x| x.rule == "openai-key").count(), 1, "sk-xxxx is too short");
    assert_eq!(f.iter().filter(|x| x.rule == "assigned-secret").count(), 1, "empty and documentation lines are not findings");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn only_added_lines_are_reported_and_binary_files_are_skipped() {
    let (d, mut r) = repo("builtin-added");
    let leaked = "sk-abcdefghijklmnopqrst"; // no-secrets-test
    commit(&d, "base.txt", &format!("clean\n{leaked}\n"), "add secret");
    let f = findings(&mut r);
    assert_eq!(f.len(), 1, "{f:?}");
    assert_eq!((f[0].file.as_str(), f[0].line), ("base.txt", 2));
    commit(&d, "base.txt", "clean\n", "remove secret");
    let f = findings(&mut r);
    assert!(f.is_empty(), "removed lines and unchanged files are not findings: {f:?}");
    std::fs::write(d.join("blob.bin"), b"sk-abcdefghijklmnopqrst\0binary").unwrap(); // no-secrets-test
    git(&d, &["add", "-A"]).unwrap();
    git(&d, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "binary"]).unwrap();
    let f = findings(&mut r);
    assert!(f.is_empty(), "binary files are skipped: {f:?}");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn commit_messages_and_history_files_are_scanned() {
    let (d, mut r) = repo("builtin-messages");
    commit(&d, "clean.txt", "nothing\n", "token = \"AbCdEf123456!xyz\""); // no-secrets-test
    let f = findings(&mut r);
    assert!(f.iter().any(|x| x.rule == "assigned-secret" && x.file.starts_with("commit ")), "{f:?}");
    let hist = d.join("history.md");
    std::fs::write(&hist, "password: \"AbCdEf123456!xyz\"\n").unwrap(); // no-secrets-test
    r.head = git(&d, &["rev-parse", "HEAD"]).unwrap();
    let f = no_secrets(std::slice::from_ref(&r), "t1", &[hist], Duration::from_secs(5)).unwrap();
    assert!(f.iter().any(|x| x.rule == "assigned-secret" && x.file.ends_with("history.md")), "{f:?}");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_secret_that_landed_on_main_is_not_the_rebasing_task_s() {
    let (d, mut r) = repo("builtin-secret-rebased");
    let leaked = format!("openai = sk-{}", "a".repeat(20));
    let onto = commit(&d, "key.txt", &format!("{leaked}\n"), "ticket other: a key on main");
    let own = commit(&d, "work.txt", "clean\n", "ticket t1: my own work");
    r.head = own;
    r.landing_base = Some(onto);
    let f = no_secrets(std::slice::from_ref(&r), "t1", &[], Duration::from_secs(5)).unwrap();
    assert!(f.is_empty(), "another task's key is not this task's finding: {f:?}");
    let mut opened = r.clone();
    opened.landing_base = None;
    let red = findings(&mut opened);
    let rows: Vec<(&str, usize)> = red.iter().map(|x| (x.file.as_str(), x.line)).collect();
    assert_eq!(rows, vec![("key.txt", 1)], "without the recorded rebase the old base..head span reads main's key as the task's: {red:?}");
    let mine = format!("aws = AKIA{}", "B".repeat(16));
    commit(&d, "mine.txt", &format!("{mine}\n"), "ticket t1: my own key");
    let f = findings(&mut r);
    let rows: Vec<(&str, usize)> = f.iter().map(|x| (x.file.as_str(), x.line)).collect();
    assert_eq!(rows, vec![("mine.txt", 1)], "a key the task adds itself is still refused: {f:?}");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_secret_in_main_commit_message_is_not_the_rebasing_task_s() {
    let (d, mut r) = repo("builtin-secret-rebased-message");
    let body = "AbCdEf123456!xyz";
    let theirs = format!("ticket other: token = \"{body}\"");
    let onto = commit(&d, "clean.txt", "clean\n", &theirs);
    let own = commit(&d, "work.txt", "clean\n", "ticket t1: my own work");
    r.head = own;
    r.landing_base = Some(onto);
    let f = no_secrets(std::slice::from_ref(&r), "t1", &[], Duration::from_secs(5)).unwrap();
    assert!(f.is_empty(), "main's commit message is not this task's: {f:?}");
    commit(&d, "more.txt", "clean\n", &format!("ticket t1: token = \"{body}\""));
    let f = findings(&mut r);
    assert_eq!(f.len(), 1, "a key in the task's own commit message is refused: {f:?}");
    assert!(f[0].file.starts_with("commit "), "{f:?}");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn the_own_diff_starts_at_the_tip_the_last_rebase_or_conflict_recorded() {
    let row = |kind: &str, status: &str, repo: &str, onto: &str| crate::store::ActivityRow {
        id: 1,
        task_id: "t1".into(),
        kind: kind.into(),
        round: Some(1),
        started_at: String::new(),
        elapsed_s: None,
        tokens: None,
        turns: None,
        status: Some(status.into()),
        result: Some(serde_json::json!({"repo": repo, "onto": onto})),
        attempts: None,
        reason: None,
        attempt: Some(1),
    };
    let base = RepoDiff::new("app", "/nowhere/app", "b1", "h1");
    let nothing = own_diff(base.clone(), &[]);
    assert_eq!((nothing.base.as_str(), nothing.landing_base.as_deref()), ("b1", None), "a task that never rebased is read from its base");
    let rows = vec![
        row("rebase", "rebased", "app", "m1"),
        row("rebase", "conflict", "app", "m2"),
        row("rebase", "up-to-date", "app", "m3"),
        row("rebase", "rebased", "elsewhere", "m4"),
        row("agent", "done", "app", "m5"),
    ];
    let one = own_diff(base.clone(), &rows);
    assert_eq!(one.landing_base.as_deref(), Some("m2"), "the newest rebase outcome of this repository names the span, a conflict's onto included: {:?}", one.landing_base);
    assert_eq!((one.base.as_str(), one.head.as_str()), ("b1", "h1"), "the recorded base and head are untouched");
    let conflict_only = own_diff(base.clone(), &[row("rebase", "conflict", "app", "c2")]);
    assert_eq!(conflict_only.landing_base.as_deref(), Some("c2"), "a conflict resolution round starts at the tip its rebase was aimed at: {:?}", conflict_only.landing_base);
    let mut later = rows.clone();
    later.push(row("rebase", "rebased", "app", "m6"));
    assert_eq!(own_diff(base, &later).landing_base.as_deref(), Some("m6"), "the newest rebase wins");
}

#[test]
fn a_receipt_names_the_range_it_measured() {
    let (d, mut r) = repo("builtin-range");
    let onto = commit(&d, "main.txt", "main\n", "ticket other: a commit on main");
    let own = commit(&d, "work.txt", "mine\n", "ticket t1: my own work");
    r.head = own.clone();
    assert_eq!(r.measured_range(), format!("{}..{own}", r.base), "a task that never rebased is measured from its base");
    r.landing_base = Some(onto.clone());
    assert_eq!(r.measured_range(), format!("{onto}..{own}"), "a rebased task is measured from the tip it was brought onto");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_recorded_base_ahead_of_the_newest_rebase_row_is_not_widened_back() {
    let (d, _) = repo("builtin-recorded-base");
    let onto = commit(&d, "main.txt", "main\n", "ticket other: on main");
    let recorded = commit(&d, "later.txt", "later\n", "ticket other: a later main tip");
    let head = commit(&d, "work.txt", "mine\n", "ticket t1: my own work");
    let row = crate::store::ActivityRow {
        id: 1,
        task_id: "t1".into(),
        kind: "rebase".into(),
        round: Some(1),
        started_at: String::new(),
        elapsed_s: None,
        tokens: None,
        turns: None,
        status: Some("rebased".into()),
        result: Some(serde_json::json!({"repo": "app", "onto": onto})),
        attempts: None,
        reason: None,
        attempt: Some(1),
    };
    let mut diff = RepoDiff::new("app", d.clone(), recorded.clone(), head.clone());
    diff.landing_base = None;
    let own = own_diff(diff, &[row]);
    assert_eq!(own.landing_base, None, "the recorded base is newer than the rebase row, so it stays the span");
    assert_eq!(own.measured_range(), format!("{recorded}..{head}"));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_multibyte_character_before_the_name_does_not_panic() {
    let key = format!("说明——api_key = \"sk-{}\"\n", "a".repeat(24)); // built at run time: no key shape in the source
    let f = scan_text("r", "notes.md", &key, &[]);
    assert!(!f.is_empty(), "the em dash before the name is stepped over whole; the literal is found: {f:?}");
    let g = scan_text("r", "notes.md", "中文 token = \"abcdefghij0123456789abcd\"\n", &[]); // no-secrets-test
    assert!(g.is_empty(), "the literal is found: {g:?}");
    let ok = scan_text("r", "notes.md", "中文：max_tokens = \"128000\"\n", &[]);
    assert!(ok.is_empty(), "not a secret name: {ok:?}");
}

#[test]
fn process_env_is_a_reference_not_a_literal() {
    let f = scan_text("r", "f.js", "const token = process.env.SANDBAR_GATEWAY_TOKEN;\n", &[]);
    assert!(f.is_empty(), "{f:?}");
}

#[test]
fn import_meta_env_is_a_reference_not_a_literal() {
    let f = scan_text("r", "f.js", "const apiKey = import.meta.env.SANDBAR_GATEWAY_TOKEN;\n", &[]);
    assert!(f.is_empty(), "{f:?}");
}

#[test]
fn python_environ_and_getenv_are_references_not_literals() {
    let f = scan_text("r", "f.py", "password = os.environ['APP_PASSWORD']\ntoken = os.getenv('APP_TOKEN')\n", &[]);
    assert!(f.is_empty(), "{f:?}");
}

#[test]
fn rust_env_var_is_a_reference_not_a_literal() {
    let f = scan_text("r", "f.rs", "let api_key = std::env::var(\"SANDBAR_GATEWAY_TOKEN\").unwrap();\n", &[]);
    assert!(f.is_empty(), "{f:?}");
}

#[test]
fn shell_variables_are_references_not_literals() {
    let f = scan_text("r", "f.sh", "TOKEN=$SANDBAR_GATEWAY_TOKEN\npassword=${APP_PASSWORD}\n", &[]);
    assert!(f.is_empty(), "{f:?}");
}

#[test]
fn quoted_references_are_not_literals() {
    let text = [
        "api_key = \"$X\"", // no-secrets-test
        "password = \"${APP_PASSWORD}\"", // no-secrets-test
        "token = \"%APP_TOKEN%\"", // no-secrets-test
        "apiKey = \"process.env.SANDBAR_GATEWAY_TOKEN\"", // no-secrets-test
        "apiKey = \"import.meta.env.SANDBAR_GATEWAY_TOKEN\"", // no-secrets-test
        "password = 'os.environ[\"APP_PASSWORD\"]'", // no-secrets-test
        "api_key = \"std::env::var(\\\"SANDBAR_GATEWAY_TOKEN\\\")\"", // no-secrets-test
        "apiKey: \"$SANDBAR_GATEWAY_TOKEN\", models: modelsList", // no-secrets-test
    ]
    .join("\n");
    let f = scan_text("r", "f.js", &text, &[]);
    assert!(f.is_empty(), "{f:?}");
}

#[test]
fn quoted_literals_that_contain_a_reference_are_still_findings() {
    let text = [
        "api_key = \"prefix-$X-AbCdEf123456!\"", // no-secrets-test
        "password = \"abc${APP_PASSWORD}-AbCdEf123456!\"", // no-secrets-test
        "token = \"prefix-process.env.SANDBAR_GATEWAY_TOKEN-AbCdEf123456!x\"", // no-secrets-test
    ]
    .join("\n");
    let f = scan_text("r", "f.js", &text, &[]);
    assert_eq!(f.iter().filter(|x| x.rule == "assigned-secret").count(), 3, "{f:?}");
}

#[test]
fn references_followed_by_punctuation_are_not_literals() {
    let text = [
        "apiKey: \"$SANDBAR_GATEWAY_TOKEN\", models: modelsList", // no-secrets-test
        "apiKey: \"${SANDBAR_GATEWAY_TOKEN}\";", // no-secrets-test
        "token: '%APP_TOKEN%',", // no-secrets-test
        "secret: \"process.env.SANDBAR_GATEWAY_TOKEN\", ...", // no-secrets-test
        "api_key: import.meta.env.SANDBAR_GATEWAY_TOKEN,", // no-secrets-test
        "password: os.environ[\"APP_PASSWORD\"],", // no-secrets-test
        "token: std::env::var(\"SANDBAR_GATEWAY_TOKEN\").unwrap(),", // no-secrets-test
        "api_key: $SANDBAR_GATEWAY_TOKEN,", // no-secrets-test
        "password: %APP_PASSWORD%,", // no-secrets-test
        "token: \"$X\" + suffix", // no-secrets-test
    ]
    .join("\n");
    let f = scan_text("r", "f.js", &text, &[]);
    assert!(f.is_empty(), "{f:?}");
}

#[test]
fn assigned_secret_names_match_whole_words_or_segments() {
    for name in ["secret", "client_secret", "authToken", "X-API-KEY", "access_key", "privateKey", "apikey", "passwd", "bearer", "credential", "password_hash_rounds"] {
        assert!(secret_name(name), "{name} is a secret name");
    }
    for name in ["maxTokensField", "tokenize", "tokens", "secretary", "author", "bearerless", "credentialed"] {
        assert!(!secret_name(name), "{name} is not a secret name");
    }
}

#[test]
fn assigned_values_must_look_like_keys() {
    for value in ["AbCdEf123456!xyz", "0123456789abcdefABCDEF+/", "Ab3defgh!K9#jK2$"] {
        assert!(key_like(value), "{value} looks like a key");
    }
    for value in ["max_tokens", "workspace-write", "deepseek-v4-flash", "abcdefghijklmnopqrst", "ABCDEFGHIJKLMNOPQRST", "short", "two words are not keys"] {
        assert!(!key_like(value), "{value} is not a key");
    }
}

#[test]
fn assigned_secret_is_precise_about_names_and_values() {
    let negative = [
        "maxTokensField: \"max_tokens\",", // no-secrets-test
        "tokenize = \"workspace-write\";", // no-secrets-test
        "password_hash_rounds = 12,", // no-secrets-test
        "api_key: \"deepseek-v4-flash\",", // no-secrets-test
        "token = \"abcdefghijklmnopqrst\",", // no-secrets-test
        "api_key = \"short\"", // no-secrets-test
    ]
    .join("\n");
    let f = scan_text("r", "f.js", &negative, &[]);
    assert!(f.is_empty(), "{f:?}");
    let positive = [
        "secret = \"AbCdEf123456!xyz\",", // no-secrets-test
        "apiKey: \"0123456789abcdefABCDEF+/\",", // no-secrets-test
        "client_secret = \"Ab3defgh!K9#jK2$\",", // no-secrets-test
    ]
    .join("\n");
    let f = scan_text("r", "f.js", &positive, &[]);
    assert_eq!(f.iter().filter(|x| x.rule == "assigned-secret").count(), 3, "{f:?}");
}

#[test]
fn member_reads_are_references_not_literals() {
    let f = scan_text("r", "f.js", "secret = config.api_key\napi_key = settings.token\n", &[]);
    assert!(f.is_empty(), "{f:?}");
}

#[test]
fn identifiers_alone_are_references_not_literals() {
    let f = scan_text("r", "f.js", "const token = gatewayToken;\npassword = password_from_the_environment;\n", &[]);
    assert!(f.is_empty(), "{f:?}");
}

#[test]
fn a_string_literal_assignment_is_still_a_finding() {
    let secret = format!("{}/{}", "AbCdEf123456", "xyZ9");
    let text = format!("api_key = \"{secret}\"\ntoken = {secret}\n");
    let f = scan_text("r", "f.txt", &text, &[]);
    assert_eq!(f.iter().filter(|x| x.rule == "assigned-secret").count(), 2, "{f:?}");
    assert!(f.iter().all(|x| x.excerpt.contains("a value that looks like a key is assigned to")), "{f:?}");
    assert!(!f.iter().any(|x| x.excerpt.contains(&secret)), "the secret is not in the finding: {f:?}");
}

#[test]
fn the_test_marker_exempts_a_line_from_every_rule() {
    let secret = format!("{}/{}", "AbCdEf123456", "xyZ9");
    let marked = format!(
        "api_key = \"{secret}\"; // no-secrets-test\nopenai = sk-{secret} # no-secrets-test\npassword = {secret} -- no-secrets-test\n"
    );
    let f = scan_text("r", "f.txt", &marked, &[]);
    assert!(f.is_empty(), "{f:?}");
    let plain = format!("api_key = \"{secret}\"");
    assert!(!scan_text("r", "f.txt", &plain, &[]).is_empty());
}

#[test]
fn the_tool_is_green_on_its_own_source() {
    let f = scan_text("control", "control/src/builtin.rs", include_str!("../builtin.rs"), &[]);
    assert!(f.is_empty(), "{f:?}");
}

#[test]
fn the_tool_is_green_on_the_repository_sources() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut checked = 0;
    for (relative, extension) in [("control/src", "rs"), ("ui/core/src", "rs")] {
        let dir = root.join(relative);
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some(extension))
            .collect();
        files.sort();
        assert!(!files.is_empty(), "no {extension} sources under {}", dir.display());
        for file in files {
            let name = format!("{relative}/{}", file.file_name().unwrap().to_string_lossy());
            let text = std::fs::read_to_string(&file).unwrap();
            let f = scan_text("repository", &name, &text, &[]);
            assert!(f.is_empty(), "{name}: {f:?}");
            checked += 1;
        }
    }
    assert!(checked >= 10, "expected the repository's control and ui-core sources, found {checked}");
}

#[test]
fn the_allowlist_suppresses_a_matching_finding_only() {
    let (d, mut r) = repo("builtin-allow");
    std::fs::create_dir_all(d.join(".sandbar")).unwrap();
    std::fs::write(d.join(".sandbar/no-secrets-allow"), "# test fixtures\n^sk-fixture\n").unwrap();
    commit(&d, "allowed.txt", "sk-fixtureabcdefghijklmnop\n", "allowed"); // no-secrets-test
    let f = findings(&mut r);
    assert!(f.is_empty(), "allowlisted match is not a finding: {f:?}");
    commit(&d, "real.txt", "sk-abcdefghijklmnopqrst\n", "real"); // no-secrets-test
    let f = findings(&mut r);
    assert_eq!(f.len(), 1, "{f:?}");
    let _ = std::fs::remove_dir_all(d);
}

fn comment_findings(d: &mut RepoDiff) -> Vec<Finding> {
    d.head = git(&d.worktree, &["rev-parse", "HEAD"]).unwrap();
    no_comments(std::slice::from_ref(d), Duration::from_secs(5)).unwrap()
}

fn add_files(d: &Path, files: &[(&str, &str)], message: &str) {
    for (file, text) in files {
        let p = d.join(file);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(p, text).unwrap();
    }
    git(d, &["add", "-A"]).unwrap();
    git(d, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", message]).unwrap();
}

#[test]
fn no_comments_is_a_builtin_tool() {
    assert_eq!(NO_COMMENTS, "builtin.no-comments");
    assert!(is_builtin(NO_COMMENTS));
    assert!(BUILTIN_TOOLS.contains(&NO_COMMENTS));
}

#[test]
fn an_added_comment_line_is_a_finding_named_by_marker_and_file_type() {
    let (d, mut r) = repo("builtin-comment-markers");
    let cases = [
        ("a.rs", "// why\n", "comment.rs"),
        ("b.rs", "/// doc\n", "comment.rs"),
        ("c.rs", "//! module\n", "comment.rs"),
        ("d.rs", "  /* block\n", "comment.rs"),
        ("e.py", "# x\n", "comment.hash"),
        ("f.sh", "# x\n", "comment.hash"),
        ("g.bash", "# x\n", "comment.hash"),
        ("h.toml", "# x\n", "comment.hash"),
        ("i.ts", "// x\n", "comment.js"),
        ("j.tsx", "/* x\n", "comment.js"),
        ("k.js", "// x\n", "comment.js"),
        ("src/deep/l.rs", "// x\n", "comment.rs"),
    ];
    add_files(&d, &cases.iter().map(|(f, t, _)| (*f, *t)).collect::<Vec<_>>(), "add comments");
    let f = comment_findings(&mut r);
    assert_eq!(f.len(), cases.len(), "{f:?}");
    for (file, text, rule) in cases {
        let hit = f.iter().find(|x| x.file == file).unwrap_or_else(|| panic!("{file} is not in {f:?}"));
        assert_eq!((hit.repo.as_str(), hit.line, hit.rule.as_str(), hit.excerpt.as_str()), ("builtin-comment-markers", 1, rule, text.trim()), "{file}: {hit:?}");
    }
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn strings_shebangs_the_marker_and_unscanned_files_are_not_findings() {
    let (d, mut r) = repo("builtin-comment-allowed");
    add_files(
        &d,
        &[
            ("a.rs", "let url = \"https://example\";\nlet x = 1; /* not at the start */\n"),
            ("b.py", "#!/usr/bin/env python3\nprint(\"# in a string\")\n"),
            ("c.sh", "#!/bin/sh\necho hi\n"),
            ("d.bash", "#!/usr/bin/env bash\n:\n"),
            ("e.toml", "key = \"# in a string\"\n"),
            ("f.rs", "// no-comments-test\n"),
            ("g.py", "# no-comments-test\n"),
            ("README.md", "# heading\n"),
            ("style.css", "/* css */\n"),
            ("data.json", "{\"a\": 1}\n"),
            ("notes.txt", "# not scanned\n"),
            ("noext", "// not scanned\n"),
        ],
        "# a commit message is prose\n// neither is scanned",
    );
    let f = comment_findings(&mut r);
    assert!(f.is_empty(), "{f:?}");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_hash_bang_is_a_shebang_only_on_the_first_line() {
    let (d, mut r) = repo("builtin-comment-shebang");
    add_files(&d, &[("a.sh", "echo hi\n#!/bin/sh\n"), ("b.py", "\n#!/usr/bin/env python3\n")], "shebangs");
    let f = comment_findings(&mut r);
    let rows: Vec<(&str, usize, &str)> = f.iter().map(|x| (x.file.as_str(), x.line, x.rule.as_str())).collect();
    assert_eq!(rows, vec![("a.sh", 2, "comment.hash"), ("b.py", 2, "comment.hash")], "{f:?}");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn an_unchanged_comment_from_the_base_commit_is_not_a_finding() {
    let (d, mut r) = repo("builtin-comment-unchanged");
    r.base = commit(&d, "lib.rs", "// old\nfn a() {}\n", "a comment in the base");
    commit(&d, "lib.rs", "// old\nfn a() {}\nfn b() {}\n", "a function");
    let f = comment_findings(&mut r);
    assert!(f.is_empty(), "an unchanged comment is not a finding: {f:?}");
    commit(&d, "lib.rs", "// old\nfn a() {}\n// new\nfn b() {}\n", "a new comment");
    let f = comment_findings(&mut r);
    let rows: Vec<(&str, usize, &str)> = f.iter().map(|x| (x.file.as_str(), x.line, x.rule.as_str())).collect();
    assert_eq!(rows, vec![("lib.rs", 3, "comment.rs")], "only the added comment is a finding: {f:?}");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_comment_that_landed_on_main_is_not_the_rebasing_task_s() {
    let (d, mut r) = repo("builtin-comment-rebased");
    let onto = commit(&d, "lib.rs", "// another task's comment\nfn main() {}\n", "ticket other: a comment on main");
    commit(&d, "lib.rs", "// another task's comment\nfn main() {}\nfn mine() {}\n", "ticket t1: my own work");
    r.landing_base = Some(onto);
    let f = comment_findings(&mut r);
    assert!(f.is_empty(), "main's comment is not this task's: {f:?}");
    let mut opened = r.clone();
    opened.landing_base = None;
    let red = comment_findings(&mut opened);
    let rows: Vec<(&str, usize)> = red.iter().map(|x| (x.file.as_str(), x.line)).collect();
    assert_eq!(rows, vec![("lib.rs", 1)], "without the recorded rebase the old base..head span reads main's comment as the task's: {red:?}");
    let mut unknown = r.clone();
    unknown.landing_base = Some("0000000000000000000000000000000000000000".into());
    let red = comment_findings(&mut unknown);
    let rows: Vec<(&str, usize)> = red.iter().map(|x| (x.file.as_str(), x.line)).collect();
    assert_eq!(rows, vec![("lib.rs", 1)], "a recorded tip the repository does not know falls back to the base instead of failing the scan: {red:?}");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_comment_in_a_resolution_round_s_single_parent_commit_is_judged_over_the_tip_it_resolved_against() {
    let (d, mut r) = repo("builtin-comment-resolution");
    let base = git(&d, &["rev-parse", "HEAD"]).unwrap();
    let onto = commit(&d, "lib.rs", "// another task's comment\nfn main() {}\n", "ticket other: a comment on main");
    git(&d, &["checkout", "-q", "--detach", &base]).unwrap();
    std::fs::write(d.join("lib.rs"), "// another task's comment\nfn main() {}\n// mine\nfn mine() {}\n").unwrap();
    git(&d, &["add", "-A"]).unwrap();
    git(&d, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "ticket t1: the merged tree as one commit"]).unwrap();
    let squashed = git(&d, &["rev-parse", "HEAD"]).unwrap();
    assert_eq!(git(&d, &["rev-parse", &format!("{squashed}^")]).unwrap(), base, "the round's commit sits on the old base, not on the tip");
    assert!(!git(&d, &["merge-base", &onto, &squashed]).unwrap().trim().eq(onto.trim()), "the tip is not its ancestor");
    r.base = base.clone();
    r.head = squashed.clone();
    r.landing_base = Some(onto.clone());
    let f = comment_findings(&mut r);
    let rows: Vec<(&str, usize, &str)> = f.iter().map(|x| (x.file.as_str(), x.line, x.excerpt.as_str())).collect();
    assert_eq!(rows, vec![("lib.rs", 3, "// mine")], "over the tip it resolved against, only the task's own comment is a finding: {f:?}");
    commit(&d, "lib.rs", "// another task's comment\nfn main() {}\nfn mine() {}\n", "ticket t1: a clean resolution");
    let f = comment_findings(&mut r);
    assert!(f.is_empty(), "a resolution that adds no comment is green although the tree does not carry the tip as ancestry: {f:?}");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_task_adding_its_own_comment_after_a_rebase_is_still_refused() {
    let (d, mut r) = repo("builtin-comment-rebased-own");
    let onto = commit(&d, "lib.rs", "// another task's comment\nfn main() {}\n", "ticket other: a comment on main");
    commit(&d, "lib.rs", "// another task's comment\nfn main() {}\n// mine\nfn mine() {}\n", "ticket t1: my own comment");
    r.landing_base = Some(onto);
    let f = comment_findings(&mut r);
    let rows: Vec<(&str, usize, &str, &str)> = f.iter().map(|x| (x.file.as_str(), x.line, x.rule.as_str(), x.excerpt.as_str())).collect();
    assert_eq!(rows, vec![("lib.rs", 3, "comment.rs", "// mine")], "the task's own comment is the only finding: {f:?}");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_red_no_comments_item_names_the_file_the_line_and_the_marker() {
    let (d, mut r) = repo("builtin-comment-red");
    std::fs::create_dir_all(d.join("src")).unwrap();
    commit(&d, "src/a.rs", "fn a() {}\n// why\n", "a comment");
    commit(&d, "src/b.py", "# x\n", "another");
    r.head = git(&d, &["rev-parse", "HEAD"]).unwrap();
    let report = run(NO_COMMENTS, std::slice::from_ref(&r), "t1", &[], Path::new("sandbar.project"), Duration::from_secs(5), &CancellationToken::new(), None);
    assert_eq!(report.verdict, "red", "{report:?}");
    assert_eq!(report.error, None, "{report:?}");
    let rows: Vec<(&str, usize, &str, &str)> = report.findings.iter().map(|x| (x.file.as_str(), x.line, x.rule.as_str(), x.excerpt.as_str())).collect();
    assert_eq!(rows, vec![("src/a.rs", 2, "comment.rs", "// why"), ("src/b.py", 1, "comment.hash", "# x")], "{report:?}");
    assert!(report.findings.iter().all(|x| x.repo == "builtin-comment-red"), "{report:?}");
    let _ = std::fs::remove_dir_all(d);
}

fn project(tag: &str, files: &[(&str, &str)]) -> (PathBuf, PathBuf) {
    let d = crate::test_dir(tag);
    let ws = d.join("ws");
    let knowledge = ws.join("knowledge");
    std::fs::create_dir_all(knowledge.join("design")).unwrap();
    for (name, body) in files {
        let p = knowledge.join(name);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(p, body).unwrap();
    }
    std::fs::write(knowledge.join("sandbar.project"), "version = 1\nname = \"p\"\n[[repositories]]\nid = \"knowledge\"\nbranch = \"main\"\nmode = \"fast-forward\"\n[[knowledges]]\nid = \"design\"\npath = \"design\"\n").unwrap();
    git(&knowledge, &["init", "-q", "-b", "main"]).unwrap();
    git(&knowledge, &["add", "-A"]).unwrap();
    git(&knowledge, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "init"]).unwrap();
    std::os::unix::fs::symlink("knowledge/sandbar.project", ws.join("sandbar.project")).unwrap();
    (d, ws)
}

fn valid(category: &str, status: &str) -> String {
    format!("---\ntitle: A document\ncategory: {category}\nstatus: {status}\nupdated: 2026-01-02\n---\n\n# Body\n")
}

#[test]
fn a_valid_file_of_each_category_is_green() {
    let mut files = Vec::new();
    for c in CATEGORIES {
        let s = if *c == "history" { "completed" } else { "final" };
        files.push((format!("design/{c}.md"), valid(c, s)));
    }
    let refs: Vec<(&str, &str)> = files.iter().map(|(n, b)| (n.as_str(), b.as_str())).collect();
    let (d, p) = project("builtin-front-valid", &refs);
    let f = frontmatter(&p, Duration::from_secs(5)).unwrap();
    assert!(f.is_empty(), "{f:?}");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn each_violation_names_the_file_and_the_key() {
    let cases = [
        ("missing.md", "---\ntitle: x\ncategory: spec\nstatus: final\n---\n", "frontmatter.missing.updated"),
        ("category.md", &valid("other", "final"), "frontmatter.category"),
        ("status.md", &valid("spec", "completed"), "frontmatter.status"),
        ("history.md", &valid("history", "final"), "frontmatter.status"),
        ("date.md", "---\ntitle: x\ncategory: spec\nstatus: final\nupdated: 2026-02-30\n---\n", "frontmatter.updated"),
        ("nofront.md", "# just a note\n", "frontmatter.missing"),
    ];
    for (name, body, rule) in cases {
        let (d, p) = project(&format!("builtin-front-{name}"), &[(format!("design/{name}").as_str(), body)]);
        let f = frontmatter(&p, Duration::from_secs(5)).unwrap();
        assert!(f.iter().any(|x| x.rule == rule && x.file == format!("design/{name}")), "{name}: expected {rule}, got {f:?}");
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn the_tasks_history_file_is_found_at_the_projects_history_location_for_either_root_shape() {
    let d = crate::test_dir("builtin-history-locate");
    let ws = d.join("ws");
    let knowledge = ws.join("knowledge");
    std::fs::create_dir_all(knowledge.join("history/202612")).unwrap();
    std::fs::write(knowledge.join("sandbar.project"), "version = 1\nname = \"p\"\n[[repositories]]\nid = \"knowledge\"\nbranch = \"main\"\nmode = \"fast-forward\"\n[history_as_knowledge]\nrepo = \"knowledge\"\npath = \"history\"\n").unwrap();
    git(&knowledge, &["init", "-q", "-b", "main"]).unwrap();
    git(&knowledge, &["add", "-A"]).unwrap();
    git(&knowledge, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "init"]).unwrap();
    let hist = knowledge.join("history/202612/t1.md");
    std::fs::write(&hist, "# history\n").unwrap();
    let hist = hist.canonicalize().unwrap();
    std::os::unix::fs::symlink("knowledge/sandbar.project", ws.join("sandbar.project")).unwrap();
    assert_eq!(history_files(&ws, "t1"), vec![hist.clone()]);
    std::fs::remove_file(ws.join("sandbar.project")).unwrap();
    std::fs::write(ws.join("sandbar.project"), "include = [\"knowledge/sandbar.project\"]\n").unwrap();
    assert_eq!(history_files(&ws, "t1"), vec![hist.clone()]);
    std::fs::write(ws.join("sandbar.project"), "").unwrap();
    assert!(history_files(&ws, "t1").is_empty());
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_missing_worktree_or_knowledge_path_is_a_named_error_not_silent_green() {
    let (d, _) = repo("builtin-missing");
    let r = RepoDiff::new("gone", d.join("does-not-exist"), "base", "head");
    let e = no_secrets(std::slice::from_ref(&r), "t1", &[], Duration::from_secs(5)).unwrap_err();
    assert!(e.to_string().contains("no worktree for repository gone"), "{e}");
    let (pdir, ws) = project("builtin-missing-project", &[]);
    std::fs::write(ws.join("knowledge/sandbar.project"), "version = 1\nname = \"p\"\n[[repositories]]\nid = \"knowledge\"\nbranch = \"main\"\nmode = \"fast-forward\"\n[[knowledges]]\nid = \"design\"\npath = \"missing-dir\"\n").unwrap();
    let e = frontmatter(&ws, Duration::from_secs(5)).unwrap_err();
    assert!(e.to_string().contains("does not exist"), "{e}");
    std::fs::remove_file(ws.join("sandbar.project")).unwrap();
    let e = frontmatter(&ws, Duration::from_secs(5)).unwrap_err();
    assert!(e.to_string().contains("project-link") && e.to_string().contains("is missing"), "{e}");
    let _ = std::fs::remove_dir_all(d);
    let _ = std::fs::remove_dir_all(pdir);
}

#[test]
fn a_non_markdown_file_is_ignored() {
    let (d, p) = project("builtin-front-ignore", &[("design/note.txt", "not front matter")]);
    let f = frontmatter(&p, Duration::from_secs(5)).unwrap();
    assert!(f.is_empty(), "{f:?}");
    let _ = std::fs::remove_dir_all(d);
}
