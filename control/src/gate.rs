
use std::path::Path;
use std::time::Duration;

use ring::digest::SHA256;

/// The number of output lines a receipt keeps as its detail tail.
pub const DETAIL_LINES: usize = 40;
/// The amount of output kept while a command runs. Gates can be chatty; the tail is what a
/// person reads and what the red parser needs.
pub const OUTPUT_TAIL_BYTES: usize = 256 * 1024;
const CARGO_BLOCK_LINES: usize = 30;

pub const SERVER_WENT_AWAY: &str = "The server looks like it shut down unexpectedly";
pub const SERVER_IO_ERROR: &str = "Failed to send data to or receive data from server";

pub const BROKEN_PIPE: &str = "Broken pipe";

/// One red the gate output names. `class` is always `real` now that the control plane owns
/// the gate; a timeout is reported separately as `<timeout>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Red {
    pub name: String,
    pub class: String,
}

impl Red {
    pub fn as_json(&self) -> serde_json::Value {
        serde_json::json!({"name": self.name, "class": self.class})
    }
}

/// Verdict from what the command did: 0 is green, anything else (including a timeout or a
/// command that never started) is red.
pub fn verdict(timed_out: bool, exit_code: Option<i32>) -> &'static str {
    if !timed_out && exit_code == Some(0) { "green" } else { "red" }
}

/// Keep only the last `max` bytes of `text`, losing at most a partial UTF-8 sequence.
pub fn keep_tail_bytes(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut start = text.len() - max;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_owned()
}

/// The last `n` non-empty-tail lines of `text`.
pub fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.trim_end().lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// Failing test names, by gate output format. Unknown formats yield one `<unparsed>` red.
/// The Python unittest format is handled both for >= 3.11 (`FAIL: name (module.Class.name)`)
/// and older (`FAIL: name (module.Class)`); pytest's `FAILED path::test - reason` too.
pub fn parse_reds(output: &str) -> Vec<Red> {
    scan(output).0
}

fn list_entry(line: &str) -> Option<&str> {
    line.strip_prefix("    ").filter(|name| !name.is_empty() && !name.starts_with(' '))
}

fn scan(output: &str) -> (Vec<Red>, bool) {
    let mut reds: Vec<Red> = Vec::new();
    let mut from_cargo = true;
    let mut listed = false;
    let mut in_block = false;
    for line in output.lines() {
        let line = line.trim_end();
        if let Some(rest) = line.strip_prefix("FAIL:").or_else(|| line.strip_prefix("ERROR:")) {
            let rest = rest.trim_start();
            let Some((name, module)) = rest.split_once(char::is_whitespace) else { continue };
            let Some(module) = module.trim().strip_prefix('(').and_then(|m| m.strip_suffix(')')) else { continue };
            if name.is_empty() || module.is_empty() || module.contains(')') {
                continue;
            }
            let id = if module.ends_with(&format!(".{name}")) { module.to_owned() } else { format!("{module}.{name}") };
            let short = id.rsplit('.').next().unwrap_or(&id).to_owned();
            if !reds.iter().any(|r| r.name == short) {
                reds.push(Red { name: short, class: "real".into() });
            }
            from_cargo = false;
            listed = false;
            continue;
        }
        if let Some(rest) = line.strip_prefix("FAILED") {
            let Some(first) = rest.split_whitespace().next() else { continue };
            if !first.contains("::") {
                continue;
            }
            let short = first.rsplit("::").next().unwrap_or(first).to_owned();
            if !short.is_empty() && !reds.iter().any(|r| r.name == short) {
                reds.push(Red { name: short, class: "real".into() });
            }
            from_cargo = false;
            listed = false;
            continue;
        }
        if line.starts_with("---- ") {
            in_block = true;
            listed = false;
            continue;
        }
        if line.starts_with("failures:") {
            in_block = false;
            listed = true;
            continue;
        }
        if in_block {
            continue;
        }
        if let Some(rest) = line.strip_prefix("test ") {
            listed = false;
            if let Some((name, after)) = rest.split_once(" ... FAILED") {
                if after.is_empty() || after.starts_with(':') || after.starts_with(" (") {
                    if !name.is_empty() && !reds.iter().any(|r| r.name == name) {
                        reds.push(Red { name: name.to_owned(), class: "real".into() });
                    }
                }
            }
            continue;
        }
        if listed {
            if let Some(name) = list_entry(line) {
                if !reds.iter().any(|r| r.name == name) {
                    reds.push(Red { name: name.to_owned(), class: "real".into() });
                }
                continue;
            }
        }
        listed = false;
    }
    if reds.is_empty() {
        return (vec![Red { name: "<unparsed>".into(), class: "real".into() }], false);
    }
    (reds, from_cargo)
}

fn cargo_block<'a>(stdout: &'a str, name: &str) -> Option<Vec<&'a str>> {
    let header = format!("---- {name} stdout ----");
    let lines: Vec<&str> = stdout.lines().collect();
    let start = lines.iter().position(|line| *line == header)?;
    let end = (start + 1..lines.len())
        .find(|&i| lines[i].starts_with("---- ") || lines[i].starts_with("failures:"))
        .unwrap_or(lines.len())
        .min(start + CARGO_BLOCK_LINES);
    let block = &lines[start..end];
    let last = block.iter().rposition(|line| !line.trim().is_empty())?;
    Some(block[..=last].to_vec())
}

fn cargo_lists(stdout: &str) -> Vec<String> {
    let mut lists: Vec<String> = Vec::new();
    let mut list: Vec<&str> = Vec::new();
    for line in stdout.lines() {
        if line.starts_with("failures:") {
            list = vec![line];
            continue;
        }
        if list.is_empty() {
            continue;
        }
        if list_entry(line).is_some() {
            list.push(line);
            continue;
        }
        if list.len() > 1 {
            lists.push(list.join("\n"));
        }
        list.clear();
    }
    if list.len() > 1 {
        lists.push(list.join("\n"));
    }
    lists
}

pub fn detail(stdout: &str, stderr: &str, reds: &[Red]) -> String {
    let mut output = stdout.to_owned();
    if !stderr.is_empty() {
        if !output.is_empty() && !output.ends_with('\n') {
            output.push('\n');
        }
        output.push_str(stderr);
    }
    let kept = keep_tail_bytes(&output, OUTPUT_TAIL_BYTES);
    let today = tail(&kept, DETAIL_LINES);
    let (parsed, from_cargo) = scan(&kept);
    if !from_cargo || parsed != reds {
        return today;
    }
    let blocks: Vec<Option<Vec<&str>>> = reds.iter().map(|red| cargo_block(stdout, &red.name)).collect();
    let lists = cargo_lists(stdout);
    if blocks.iter().all(Option::is_none) && lists.is_empty() {
        return today;
    }
    let mut parts: Vec<String> = Vec::new();
    for (block, red) in blocks.into_iter().zip(reds) {
        parts.push(block.map(|lines| lines.join("\n")).unwrap_or_else(|| red.name.clone()));
    }
    parts.extend(lists);
    parts.join("\n\n")
}

pub fn build_lost_the_cache_server(output: &str) -> bool {
    output.contains(SERVER_WENT_AWAY) || output.contains(SERVER_IO_ERROR) || output.contains(BROKEN_PIPE)
}

#[cfg(test)]
fn crate_that_failed(output: &str) -> Option<&str> {
    output.lines().map(str::trim).find_map(|line| line.strip_prefix("error: could not compile ").map(str::trim))
}

pub fn cache_server_lines(output: &str) -> Vec<String> {
    let lines: Vec<&str> = output.lines().map(str::trim).filter(|l| l.contains("sccache:") || l.starts_with("error: could not compile")).collect();
    let mut out: Vec<String> = Vec::new();
    for line in lines {
        if !out.iter().any(|o| o == line) {
            out.push(line.chars().take(300).collect());
        }
    }
    out
}

pub const LOST_SERVER_RED: &str = "<build cache server>";

pub fn daemon_named(cache: Option<&sandbar_agent::build_cache::BuildCache>) -> String {
    match cache.filter(|c| c.wrapped()) {
        Some(c) => format!("sccache's daemon on {}, whose own log is {}", c.socket().display(), c.dir().join(sandbar_agent::build_cache::SERVER_LOG).display()),
        None => "no shared build cache was handed to this run".to_owned(),
    }
}

pub fn lost_server_said(server: &str, output: &str) -> String {
    format!(
        "The build lost the shared build cache's daemon while it ran ({server}), which is not a result of the code; the command was run once more. The daemon's own lines:\n{}",
        cache_server_lines(output).join("\n")
    )
}

#[derive(Debug, Default)]
pub struct LostServer {
    said: Option<String>,
}

impl LostServer {
    pub fn went_away(&mut self, server: &str, output: &str, left: Duration) -> bool {
        if self.said.is_some() {
            return false;
        }
        let said = lost_server_said(server, output);
        self.said = Some(if left.is_zero() { said.replace("the command was run once more", "its budget was spent, so it could not be run again") } else { said });
        !left.is_zero()
    }

    pub fn due(output: &str) -> bool {
        build_lost_the_cache_server(output)
    }

    pub fn lost(&self) -> bool {
        self.said.is_some()
    }

    pub fn said(&self) -> Option<&str> {
        self.said.as_deref()
    }

    pub fn red_receipt(&self, reds: Vec<Red>, detail: &str, last_output: &str) -> (Vec<Red>, String) {
        let Some(said) = &self.said else { return (reds, detail.to_owned()) };
        receipt_after_lost_server(said, &reds, detail, last_output)
    }
}

pub fn receipt_after_lost_server(said: &str, reds: &[Red], detail: &str, last_output: &str) -> (Vec<Red>, String) {
    let mut reds = reds.to_vec();
    if reds.iter().any(|r| r.name == "<unparsed>") {
        reds = vec![Red { name: LOST_SERVER_RED.into(), class: "real".into() }];
    }
    let lines = cache_server_lines(last_output);
    let mut detail = format!("{detail}\n\n{said}");
    if !lines.is_empty() {
        detail.push_str(&format!("\nThe last run's own lines about it:\n{}", lines.join("\n")));
    }
    (reds, detail)
}

pub const MISSING_CRATE_RED: &str = "<missing crate";
const UNPARSED_RED: &str = "<unparsed>";

pub fn missing_crate_red(name: &str) -> Red {
    Red { name: format!("{MISSING_CRATE_RED} {name}>"), class: "real".into() }
}

fn crate_file_name(file: &str) -> Option<String> {
    let stem = file.strip_suffix(".crate")?;
    let at = stem.rmatch_indices('-').find(|(at, _)| stem[*at + 1..].starts_with(|c: char| c.is_ascii_digit())).map(|(at, _)| at)?;
    Some(format!("{} v{}", &stem[..at], &stem[at + 1..]))
}

fn crate_in_download_url(url: &str) -> Option<String> {
    let parts: Vec<&str> = url.trim_end_matches('/').split('/').collect();
    match parts.as_slice() {
        [.., "crates", name, version, "download"] => Some(format!("{name} v{version}")),
        _ => None,
    }
}

pub fn missing_crate(output: &str) -> Option<String> {
    output.lines().map(str::trim).find_map(|line| {
        let line = line.strip_prefix("error: ")?;
        let quoted = |rest: &str, prefix: &str| rest.strip_prefix(prefix).and_then(|rest| rest.strip_suffix('`')).map(str::to_owned);
        if let Some(name) = quoted(line, "failed to download `") {
            return Some(name);
        }
        if let Some(path) = quoted(line, "failed to open `") {
            return Path::new(&path).file_name().and_then(|file| file.to_str()).and_then(crate_file_name);
        }
        if let Some(url) = quoted(line, "failed to download from `") {
            return crate_in_download_url(&url);
        }
        if let Some(rest) = line.strip_prefix("failed to select a version for the requirement `") {
            return rest.split_whitespace().next().map(str::to_owned);
        }
        line.strip_prefix("no matching package named `").and_then(|rest| rest.strip_suffix("` found")).map(str::to_owned)
    })
}

pub fn receipt_with_missing_crate(reds: Vec<Red>, detail: &str, name: &str, said: &str) -> (Vec<Red>, String) {
    let reds = if reds.iter().any(|r| r.name == UNPARSED_RED) { vec![missing_crate_red(name)] } else { reds };
    (reds, format!("{detail}\n\nThe command's build could not get `{name}`. {said}"))
}

/// sha256 over the image id and the toolchain the image reports. It names the environment a
/// receipt is evidence of, not the command's output.
pub fn fingerprint(image_id: &str, toolchain: &str) -> String {
    let mut ctx = ring::digest::Context::new(&SHA256);
    ctx.update(image_id.as_bytes());
    ctx.update(b"\n--\n");
    ctx.update(toolchain.as_bytes());
    ctx.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_green_exit_is_green_and_every_other_outcome_is_red() {
        assert_eq!(verdict(false, Some(0)), "green");
        assert_eq!(verdict(false, Some(1)), "red");
        assert_eq!(verdict(false, Some(127)), "red");
        assert_eq!(verdict(false, None), "red");
        assert_eq!(verdict(true, Some(0)), "red", "a timed-out command is never green");
    }

    #[test]
    fn unittest_failures_are_parsed_with_the_short_name_for_both_python_spellings() {
        let output = "test_add (test_calc.CalcTest.test_add) ... ok\n\
FAIL: test_div_negative (test_calc.CalcTest.test_div_negative)\n\
ERROR: test_old (test_calc.CalcTest)\n\
FAILED (failures=1, errors=1)\n";
        assert_eq!(
            parse_reds(output),
            vec![
                Red { name: "test_div_negative".into(), class: "real".into() },
                Red { name: "test_old".into(), class: "real".into() },
            ]
        );
    }

    #[test]
    fn pytest_failures_are_parsed_and_duplicates_collapse() {
        let output = "FAILED test_calc.py::test_div - AssertionError: 2 != 2.5\n\
FAILED test_calc.py::test_div - AssertionError\n\
FAILED test_other.py::TestX::test_y - ValueError\n";
        assert_eq!(
            parse_reds(output),
            vec![
                Red { name: "test_div".into(), class: "real".into() },
                Red { name: "test_y".into(), class: "real".into() },
            ]
        );
    }

    #[test]
    fn an_output_in_no_known_format_is_still_one_unparsed_red() {
        let unparsed = vec![Red { name: "<unparsed>".into(), class: "real".into() }];
        assert_eq!(parse_reds("make: *** [all] Error 2\n"), unparsed);
        assert_eq!(parse_reds(""), unparsed);
    }

    const READY: &str = "a_resolution_round_whose_tree_already_holds_the_resolution_is_done_with_nothing_to_change";
    const STAGED: &str = "a_resolution_round_s_other_unstaged_change_is_staged_too_so_the_rebase_can_be_continued";
    const CHECKS: &str = "a_round_opens_with_its_checks_and_the_guides_checks_topic_answers_the_same_words";
    const MARKERS: &str = "a_resolution_round_that_touched_nothing_fails_naming_the_markers_and_the_hand_over_says_what_the_round_staged";

    fn lines(parts: &[&str]) -> String {
        parts.join("\n")
    }

    fn the_red_run_of_261216_kjef() -> String {
        lines(&[
            "test a_later_round_reporting_done_with_unmerged_paths_fails_naming_them ... ok",
            &format!("test {READY} ... FAILED"),
            &format!("test {STAGED} ... FAILED"),
            &format!("test {CHECKS} ... FAILED"),
            &format!("test {MARKERS} ... FAILED"),
            "test a_previous_round_without_a_report_yields_the_facts_and_the_one_line_reason ... ok",
            "",
            "failures:",
            "",
            &format!("---- {READY} stdout ----"),
            "",
            &format!("thread '{READY}' (367474851) panicked at agent/tests/task_agent/handover.rs:460:5:"),
            "assertion `left == right` failed: Object {\"error\": String(\"agent: Failed to verify writer lease\")}",
            "  left: \"failed\"",
            " right: \"done\"",
            "",
            &format!("---- {STAGED} stdout ----"),
            "",
            &format!("thread '{STAGED}' (367474334) panicked at agent/tests/task_agent/handover.rs:41:46:"),
            "called `Result::unwrap()` on an `Err` value: cannot run git",
            "",
            "Caused by:",
            "    Too many open files (os error 24)",
            "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace",
            "",
            &format!("---- {CHECKS} stdout ----"),
            "",
            &format!("thread '{CHECKS}' (367475395) panicked at agent/tests/task_agent/handover.rs:105:5:"),
            "assertion `left == right` failed: Object {\"error\": String(\"agent: Failed to verify writer lease\")}",
            "  left: \"failed\"",
            " right: \"blocked\"",
            "",
            &format!("---- {MARKERS} stdout ----"),
            "",
            &format!("thread '{MARKERS}' (367474625) panicked at agent/tests/task_agent/resolution.rs:156:50:"),
            "called `Option::unwrap()` on a `None` value",
            "",
            "",
            "failures:",
            &format!("    {STAGED}"),
            &format!("    {MARKERS}"),
            &format!("    {READY}"),
            &format!("    {CHECKS}"),
            "",
            "test result: FAILED. 47 passed; 4 failed; 0 ignored; 0 measured; 0 filtered out; finished in 21.75s",
        ])
    }

    fn names(reds: &[Red]) -> Vec<&str> {
        reds.iter().map(|r| r.name.as_str()).collect()
    }

    #[test]
    fn cargo_failures_are_named_once_each_in_order() {
        let reds = parse_reds(&the_red_run_of_261216_kjef());
        assert_eq!(names(&reds), [READY, STAGED, CHECKS, MARKERS]);
        assert!(reds.iter().all(|r| r.class == "real"), "{reds:?}");
        let lines_only = lines(&[&format!("test {READY} ... FAILED"), &format!("test {STAGED} ... FAILED"), &format!("test {CHECKS} ... FAILED"), &format!("test {MARKERS} ... FAILED")]);
        assert_eq!(names(&parse_reds(&lines_only)), [READY, STAGED, CHECKS, MARKERS]);
        let list_only = lines(&["failures:", &format!("    {MARKERS}"), &format!("    {CHECKS}"), ""]);
        assert_eq!(names(&parse_reds(&list_only)), [MARKERS, CHECKS]);
        let nothing_failed = lines(&["test fine ... ok", "test skipped ... ignored", "test result: FAILED. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out"]);
        assert_eq!(names(&parse_reds(&nothing_failed)), ["<unparsed>"]);
        let lines_inside_a_block_are_not_its_own = lines(&[
            "test outer ... FAILED",
            "",
            "failures:",
            "",
            "---- outer stdout ----",
            "test inner ... FAILED",
            "    nested_list_entry",
            "",
            "failures:",
            "    outer",
        ]);
        assert_eq!(names(&parse_reds(&lines_inside_a_block_are_not_its_own)), ["outer"]);
    }

    fn forty_five_lines(prefix: &str) -> String {
        (1..=45).map(|i| format!("{prefix} {i}\n")).collect()
    }

    fn ten_warnings() -> String {
        (1..=10).map(|i| format!("warning {i}\n")).collect()
    }

    #[test]
    fn a_green_runs_detail_is_unchanged() {
        let stdout = forty_five_lines("out");
        let stderr = ten_warnings();
        let expected = (16..=45).map(|i| format!("out {i}")).chain((1..=10).map(|i| format!("warning {i}"))).collect::<Vec<_>>().join("\n");
        assert_eq!(detail(&stdout, &stderr, &[]), expected);
    }

    #[test]
    fn a_red_cargo_runs_detail_shows_each_failing_tests_block_and_the_failures_list() {
        let stdout = lines(&[
            "running 3 tests",
            "test fine ... ok",
            &format!("test {READY} ... FAILED"),
            &format!("test {STAGED} ... FAILED"),
            "",
            "failures:",
            "",
            &format!("---- {READY} stdout ----"),
            "",
            &format!("thread '{READY}' (7) panicked at agent/tests/task_agent/handover.rs:460:5:"),
            "assertion `left == right` failed",
            "  left: \"failed\"",
            " right: \"done\"",
            "",
            &format!("---- {STAGED} stdout ----"),
            "",
            &format!("thread '{STAGED}' (8) panicked at agent/tests/task_agent/handover.rs:41:46:"),
            "called `Result::unwrap()` on an `Err` value: cannot run git",
            "",
            "",
            "failures:",
            &format!("    {STAGED}"),
            &format!("    {READY}"),
            "",
            "test result: FAILED. 1 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out; finished in 21.75s",
        ]);
        let stderr = (0..60)
            .map(|i| format!("warning: unused variable `x{i}`\n  --> control/src/api.rs:{i}:45\n"))
            .chain(["error: test failed, to rerun pass `-p sandbar-agent --test task_agent`\n".to_owned()])
            .collect::<String>();
        let reds = parse_reds(&stdout);
        assert_eq!(names(&reds), [READY, STAGED]);
        let detail = detail(&stdout, &stderr, &reds);
        let expected = lines(&[
            &format!("---- {READY} stdout ----"),
            "",
            &format!("thread '{READY}' (7) panicked at agent/tests/task_agent/handover.rs:460:5:"),
            "assertion `left == right` failed",
            "  left: \"failed\"",
            " right: \"done\"",
            "",
            &format!("---- {STAGED} stdout ----"),
            "",
            &format!("thread '{STAGED}' (8) panicked at agent/tests/task_agent/handover.rs:41:46:"),
            "called `Result::unwrap()` on an `Err` value: cannot run git",
            "",
            "failures:",
            &format!("    {STAGED}"),
            &format!("    {READY}"),
        ]);
        assert_eq!(detail, expected);
        assert!(detail.contains(READY) && detail.contains(STAGED), "{detail}");
        assert!(detail.contains("assertion `left == right` failed") && detail.contains("cannot run git"), "{detail}");
        assert!(!detail.contains("warning") && !detail.contains("test failed, to rerun"), "{detail}");
    }

    #[test]
    fn the_tail_keeps_the_last_lines_and_the_byte_cap_keeps_whole_characters() {
        let text = "a\nb\nc\nd\n";
        assert_eq!(tail(text, 2), "c\nd");
        assert_eq!(tail("", 40), "");
        let long = "x".repeat(100) + "é";
        let kept = keep_tail_bytes(&long, 5);
        assert!(kept.ends_with('é'), "{kept}");
        assert!(kept.len() <= 5);
    }

    #[test]
    fn a_build_that_lost_the_cache_daemon_is_named_and_is_not_a_failing_test() {
        let output = "   Compiling zerofrom-derive v0.1.0\nsccache: error: failed to execute compile\nsccache: caused by: Failed to send data to or receive data from server\nsccache: caused by: Broken pipe (os error 32)\nsccache: warning: The server looks like it shut down unexpectedly, compiling locally instead\nerror: could not compile `serde_core` (lib)\n";
        assert!(build_lost_the_cache_server(output));
        assert_eq!(crate_that_failed(output), Some("`serde_core` (lib)"));
        let said = cache_server_lines(output);
        assert_eq!(said.iter().filter(|l| l.contains("shut down")).count(), 1, "the same warning three times is said once: {said:?}");
        assert!(said.iter().any(|l| l.contains("Broken pipe")), "{said:?}");
        assert!(said.iter().any(|l| l.contains("could not compile `serde_core`")), "{said:?}");
        assert!(!build_lost_the_cache_server("test a_red_case ... FAILED\nfailures:\n    a_red_case\n"), "a failing test is the tree's, not the cache's");
        assert_eq!(cache_server_lines("test result: FAILED"), Vec::<String>::new());
        let said = lost_server_said("sccache's daemon on /c/s.sock", output);
        assert!(said.contains("sccache's daemon on /c/s.sock") && said.contains("the command was run once more"), "{said}");
        assert!(said.contains("could not compile `serde_core` (lib)"), "the log tail names the crate: {said}");
        let (reds, detail) = receipt_after_lost_server(&said, &parse_reds(output), "first tail", output);
        assert_eq!(reds, vec![Red { name: LOST_SERVER_RED.into(), class: "real".into() }], "an unparsed red of a lost daemon names the daemon");
        assert!(detail.starts_with("first tail\n\n") && detail.contains("The server looks like it shut down unexpectedly") && detail.contains("could not compile `serde_core` (lib)"), "the detail carries the first run's daemon lines and the crate: {detail}");
        let (reds, _) = receipt_after_lost_server(&said, &[Red { name: "a_real_test".into(), class: "real".into() }], "t", output);
        assert_eq!(reds[0].name, "a_real_test", "a failing test the second run reached is the tree's own, and is named");
    }

    #[test]
    fn a_crate_the_build_could_not_get_is_named_from_what_cargo_said_whichever_way_it_said_it() {
        let aoq6 = " Downloading crates ...\n  Downloaded rpi-durable v1.4.0\nerror: failed to open `/Users/example/.cargo/registry/cache/index.crates.io-1949cf8c6b5b557f/rpi-durable-1.4.0.crate`\n\nCaused by:\n  Operation not permitted (os error 1)\n";
        assert_eq!(missing_crate(aoq6), Some("rpi-durable v1.4.0".to_owned()), "the 261221-AOq6 log");
        assert_eq!(missing_crate("error: failed to download `equivalent v1.0.3`\n\nCaused by:\n  attempting to make an HTTP request, but --offline was specified\n"), Some("equivalent v1.0.3".to_owned()));
        assert_eq!(missing_crate("error: failed to download from `https://static.crates.io/crates/rpi-durable/1.4.0/download`\n\nCaused by:\n  [7] Couldn't connect to server\n"), Some("rpi-durable v1.4.0".to_owned()));
        assert_eq!(missing_crate("error: failed to select a version for the requirement `rpi-durable = \"^0.35.0\"` (locked to 0.35.99)\ncandidate versions found which didn't match: 1.4.0, 1.3.0, 1.2.1, ...\n"), Some("rpi-durable".to_owned()), "a version the index does not hold is named by its crate, with no version to give");
        assert_eq!(missing_crate("error: no matching package named `rpi-durble` found\nlocation searched: crates-io index\n"), Some("rpi-durble".to_owned()));
        assert_eq!(missing_crate("error: failed to open `/r/objc2-app-kit-2.2.0.crate`\n"), Some("objc2-app-kit v2.2.0".to_owned()), "a crate whose name holds hyphens");
        assert_eq!(missing_crate("error: failed to download from `https://static.crates.io/crates/rpi-durable/1.4.0/download`"), Some("rpi-durable v1.4.0".to_owned()), "a line without a newline after it");
        assert_eq!(missing_crate("    error: failed to download `x v1`\n"), Some("x v1".to_owned()), "a line a wrapper indented");
        for not_a_missing_crate in [" Downloading crates ...\n  Downloaded rpi-durable v1.4.0\nerror: could not compile `exp` (bin)\n", "warning: failed to write cache, path: /r/.cache/te/mp/temporalio-macros, error: Operation not permitted (os error 1)\n", "test a_red_case ... FAILED\nfailures:\n    a_red_case\n", "", "error: failed to verify the checksum of `rpi-durable v1.4.0`\n"] {
            assert_eq!(missing_crate(not_a_missing_crate), None, "{not_a_missing_crate}");
        }
    }

    #[test]
    fn an_unparsed_red_of_a_crate_the_build_could_not_get_names_the_crate_and_the_detail_says_what_was_fetched() {
        let (reds, detail) = receipt_with_missing_crate(vec![Red { name: "<unparsed>".into(), class: "real".into() }], "tail", "rpi-durable v1.4.0", "Before the command ran, `cargo fetch --locked` ran on the host, outside the sandbox, in /w, to fill the cargo registry cache the sandbox may only read; `cargo fetch --locked` ended with exit status 101 in /w. Its own last lines:\nerror: failed to download from `https://static.crates.io/crates/rpi-durable/1.4.0/download`");
        assert_eq!(reds, vec![Red { name: "<missing crate rpi-durable v1.4.0>".into(), class: "real".into() }]);
        assert!(detail.starts_with("tail\n\nThe command's build could not get `rpi-durable v1.4.0`. Before the command ran"), "{detail}");
        assert!(detail.ends_with("rpi-durable/1.4.0/download`"), "the fetch's own lines come last, where the brief shows them: {detail}");
        let (reds, detail) = receipt_with_missing_crate(vec![Red { name: "a_real_test".into(), class: "real".into() }], "tail", "rpi-durable v1.4.0", "said");
        assert_eq!(reds[0].name, "a_real_test", "a failing test the run reached is the tree's own, and is named");
        assert_eq!(detail, "tail\n\nThe command's build could not get `rpi-durable v1.4.0`. said", "the detail still says what the build could not get");
        let (reds, _) = receipt_with_missing_crate(Vec::new(), "tail", "rpi-durable v1.4.0", "said");
        assert!(reds.is_empty(), "a green run keeps no red");
    }

    #[test]
    fn the_fingerprint_names_the_image_and_toolchain_and_changes_with_either() {
        let a = fingerprint("sha256:abc", "rustc 1.92.0; cargo 1.92.0; git 2.39");
        let b = fingerprint("sha256:abc", "rustc 1.92.0; cargo 1.92.0; git 2.39");
        let c = fingerprint("sha256:def", "rustc 1.92.0; cargo 1.92.0; git 2.39");
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    }
}
