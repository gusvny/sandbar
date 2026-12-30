#![allow(unreachable_pub)]
use std::ffi::OsStr;
use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use crate::cli::args::Args;
use crate::cli::client::cut;
use crate::cli::paths::{Paths, Ports};
use crate::cli::procs;
use crate::disk;
use crate::gateway::Gateway;
use crate::toolchain::{cargo_not_on_path, dirs, on_path};

pub const NAME_WIDTH: usize = 14;
const DOCTOR_TOKEN_TTL_S: u64 = 60;
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub name: &'static str,
    pub ok: bool,
    pub detail: String,
}

impl Line {
    pub fn ok(name: &'static str, detail: impl Into<String>) -> Line {
        Line { name, ok: true, detail: detail.into() }
    }

    pub fn failed(name: &'static str, detail: impl Into<String>) -> Line {
        Line { name, ok: false, detail: detail.into() }
    }

    pub fn text(&self) -> String {
        format!("{:<width$} {:<6} {}", self.name, if self.ok { "ok" } else { "failed" }, self.detail, width = NAME_WIDTH)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub lines: Vec<Line>,
}

impl Report {
    pub fn add(&mut self, line: Line) {
        self.lines.push(line);
    }

    pub fn failed(&self) -> Vec<&Line> {
        self.lines.iter().filter(|l| !l.ok).collect()
    }

    pub fn exit_code(&self) -> i32 {
        if self.failed().is_empty() {
            0
        } else {
            1
        }
    }

    pub fn printed(&self) -> Vec<String> {
        let mut out: Vec<String> = self.lines.iter().filter(|l| l.ok).map(Line::text).collect();
        out.extend(self.failed().into_iter().map(|l| l.text()));
        out
    }

    pub fn print(&self) {
        for text in self.printed() {
            println!("{text}");
        }
    }
}

pub async fn run(a: Args) -> anyhow::Result<()> {
    a.check(&[], &[])?;
    let report = doctor(&Paths::detect()).await;
    report.print();
    if report.exit_code() != 0 {
        std::process::exit(1);
    }
    Ok(())
}

pub async fn doctor(home: &Path) -> Report {
    let p = Paths { home: home.to_path_buf() };
    let mut report = Report::default();
    report.add(tool_line("git", &["--version"]));
    report.add(tool_line("bash", &["--version"]));
    report.add(cargo_line());
    report.add(seatbelt_line());
    let ports = p.try_ports().map_err(|e| format!("{e:#}"));
    report.add(gateway_line(&p, ports.as_ref().ok()).await);
    report.add(ports_line(ports, &p));
    report.add(data_dir_line(&p.home));
    report
}

pub fn http(timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder().no_proxy().timeout(timeout).build().expect("reqwest client")
}

pub fn cargo_line() -> Line {
    cargo_line_in(std::env::var_os("PATH").as_deref(), std::env::var_os("CARGO_HOME").as_deref(), std::env::var_os("HOME").as_deref())
}

pub fn cargo_line_in(path: Option<&OsStr>, cargo_home: Option<&OsStr>, home: Option<&OsStr>) -> Line {
    if let Some(program) = on_path(path, "cargo") {
        return program_line("cargo", &program, &["--version"]);
    }
    match cargo_not_on_path(path, cargo_home, home) {
        Some(found) => Line::failed("cargo", format!("cargo is not on PATH: a control plane started from this environment reaches the one installed at {} when it runs a verification itself, and the Dock launcher reaches it once `sandbar release shortcut` has written it, but a shell that control plane starts for a session inherits this PATH and finds none", found.display())),
        None => Line::failed("cargo", format!("cargo is neither on PATH nor in {}: the Rust toolchain is not installed, or not where sandbar and ./verify.sh look", dirs(cargo_home, home).iter().map(|d| d.display().to_string()).collect::<Vec<_>>().join(", "))),
    }
}

fn first_line(s: &str) -> String {
    s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default().to_owned()
}

fn said(stderr: &[u8], stdout: &[u8]) -> String {
    let said = first_line(std::str::from_utf8(stderr).unwrap_or_default());
    if said.is_empty() {
        first_line(std::str::from_utf8(stdout).unwrap_or_default())
    } else {
        said
    }
}

pub fn tool_line(name: &'static str, args: &[&str]) -> Line {
    match on_path(std::env::var_os("PATH").as_deref(), name) {
        Some(program) => program_line(name, &program, args),
        None => Line::failed(name, format!("{name} is not on PATH")),
    }
}

pub fn program_line(name: &'static str, program: &Path, args: &[&str]) -> Line {
    let mut attempts = 0;
    let out = loop {
        match std::process::Command::new(program).args(args).output() {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && attempts < 49 => {
                attempts += 1;
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            other => break other,
        }
    };
    let out = match out {
        Ok(o) => o,
        Err(e) => return Line::failed(name, format!("cannot run {}: {e}", program.display())),
    };
    if !out.status.success() {
        let said = said(&out.stderr, &out.stdout);
        return Line::failed(name, format!("{} exited {}: {}", command(program, args), out.status.code().unwrap_or(-1), if said.is_empty() { "no output" } else { &said }));
    }
    Line::ok(name, format!("{} ({})", first_line(&String::from_utf8_lossy(&out.stdout)), program.display()))
}

fn command(program: &Path, args: &[&str]) -> String {
    let mut shown = program.display().to_string();
    for a in args {
        shown.push(' ');
        shown.push_str(a);
    }
    shown
}

pub const SEATBELT: &str = "/usr/bin/sandbox-exec";

pub fn seatbelt_line() -> Line {
    if !cfg!(target_os = "macos") {
        return Line::ok("seatbelt", format!("not applicable: the Seatbelt sandbox is macOS only (this host is {})", std::env::consts::OS));
    }
    let dir = crate::test_dir("doctor-seatbelt-line");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return Line::failed("seatbelt", format!("cannot write a profile under {}: {e}", dir.display()));
    }
    let root = dir.join("root");
    let state = dir.join("state");
    let mut profiles: Vec<(String, String)> = sandbar_agent::types::PERMISSIONS
        .iter()
        .map(|permission| (permission.to_string(), sandbar_agent::sandbox::sandbox_profile(permission, &root, &state).unwrap_or_default()))
        .collect();
    profiles.push(("review".to_owned(), sandbar_agent::sandbox::review_sandbox_profile(&state)));
    let mut problems = Vec::new();
    let mut not_applied: Option<String> = None;
    for (label, text) in &profiles {
        match compile_profile(text, &dir.join(format!("{label}.sb"))) {
            Err(e) => problems.push(format!("{label}: {e}")),
            Ok(Compiled::Applied) => {}
            Ok(Compiled::NotApplied(why)) => {
                if not_applied.is_none() {
                    not_applied = Some(why);
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    if !problems.is_empty() {
        return Line::failed("seatbelt", format!("a profile does not compile with {SEATBELT}: {}", problems.join("; ")));
    }
    match not_applied {
        None => Line::ok("seatbelt", format!("{} profile(s) compile with {SEATBELT}", profiles.len())),
        Some(why) => Line::ok("seatbelt", format!("{} profile(s) compile with {SEATBELT}; not applied here: {why}", profiles.len())),
    }
}

pub const PROFILE_ERROR: i32 = 65;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Compiled {
    Applied,
    NotApplied(String),
}

pub fn compile_profile(text: &str, file: &Path) -> Result<Compiled, String> {
    std::fs::write(file, text).map_err(|e| format!("cannot write {}: {e}", file.display()))?;
    let out = std::process::Command::new(SEATBELT).arg("-f").arg(file).arg("/usr/bin/true").output().map_err(|e| format!("cannot run {SEATBELT}: {e}"))?;
    let _ = std::fs::remove_file(file);
    if out.status.success() {
        return Ok(Compiled::Applied);
    }
    let said = said(&out.stderr, &out.stdout);
    let said = if said.is_empty() { "no output".to_owned() } else { said };
    if out.status.code() == Some(PROFILE_ERROR) {
        return Err(format!("does not compile: {said}"));
    }
    Ok(Compiled::NotApplied(said))
}

pub fn gateway(p: &Paths, ports: &Ports) -> Gateway {
    Gateway::with_proxy(&format!("http://127.0.0.1:{}", ports.gateway_admin_port), &format!("http://127.0.0.1:{}", ports.gateway_proxy_port)).with_owner(&p.home)
}

pub async fn gateway_line(p: &Paths, ports: Option<&Ports>) -> Line {
    let Some(ports) = ports else {
        return Line::failed("gateway", "the ports cannot be read from ports.json, so the gateway's address is unknown");
    };
    let gw = gateway(p, ports);
    match models_answer(&gw).await {
        Ok((n, with_token)) => Line::ok(
            "gateway",
            format!(
                "GET /v1/models on {} answered with {n} model(s), {}",
                gw.proxy,
                if with_token { "read with a token issued for this check and revoked after" } else { "no token asked for" }
            ),
        ),
        Err(e) => Line::failed("gateway", e),
    }
}

pub async fn models_answer(gw: &Gateway) -> Result<(usize, bool), String> {
    let url = format!("{}/v1/models", gw.proxy);
    match http(HTTP_TIMEOUT).get(&url).send().await {
        Ok(r) if r.status().is_success() => model_count(r).await.map(|n| (n, false)),
        Ok(r) => {
            let status = r.status();
            let issued = gw.issue("doctor", "_doctor", DOCTOR_TOKEN_TTL_S).await.map_err(|e| format!("GET /v1/models on {url} answered {status}, and the gateway will not issue a token for it: {e:#}"))?;
            let out = match http(HTTP_TIMEOUT).get(&url).bearer_auth(&issued.token).send().await {
                Err(e) => Err(format!("GET /v1/models on {url} with a token issued for this check is not reachable: {e}")),
                Ok(r) if r.status().is_success() => model_count(r).await,
                Ok(r) => {
                    let status = r.status();
                    let body = r.text().await.unwrap_or_default();
                    Err(format!("GET /v1/models on {url} with a token issued for this check answered {status}: {}", cut(&body, 200)))
                }
            };
            let _ = gw.revoke(&issued.id).await;
            out.map(|n| (n, true))
        }
        Err(e) => match gw.issue("doctor", "_doctor", DOCTOR_TOKEN_TTL_S).await {
            Err(admin) => Err(format!("the gateway answers neither at {url} nor on its admin API at {} (is `sandbar up` done?): {e}; {admin:#}", gw.admin)),
            Ok(issued) => {
                let _ = gw.revoke(&issued.id).await;
                Err(format!("the gateway's proxy at {url} is not reachable (its admin API at {} answers): {e}", gw.admin))
            }
        },
    }
}

async fn model_count(r: reqwest::Response) -> Result<usize, String> {
    let body = r.text().await.map_err(|e| format!("the answer cannot be read: {e}"))?;
    let v: Value = serde_json::from_str(&body).map_err(|_| format!("the answer is not JSON: {}", cut(&body, 200)))?;
    let data = v.get("data").and_then(Value::as_array).ok_or_else(|| format!("the answer has no `data` array: {}", cut(&body, 200)))?;
    Ok(data.len())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Holder {
    Free,
    Ours(u32),
    Other(u32, String),
    Taken,
    Unavailable(String),
}

pub fn port_holder(port: u16, home: &Path, recorded: Option<u32>) -> Holder {
    match procs::listener_on(port) {
        Some((pid, cmd)) => {
            if recorded == Some(pid) || procs::is_ours_pid(pid, home) {
                Holder::Ours(pid)
            } else {
                Holder::Other(pid, cmd)
            }
        }
        None => match std::net::TcpListener::bind(("127.0.0.1", port)) {
            Ok(_) => Holder::Free,
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => Holder::Taken,
            Err(e) => Holder::Unavailable(e.to_string()),
        },
    }
}

fn recorded_pid(p: &Paths, name: &str) -> Option<u32> {
    procs::recorded(&p.record(name)).filter(|(pid, _)| procs::alive(*pid)).map(|(pid, _)| pid)
}

pub fn ports_line(ports: Result<Ports, String>, p: &Paths) -> Line {
    let ports = match ports {
        Ok(ports) => ports,
        Err(e) => return Line::failed("ports", format!("the configured ports cannot be read: {e}")),
    };
    let entries = [
        (ports.api_port, "control plane api", recorded_pid(p, "serve")),
        (ports.gateway_proxy_port, "gateway proxy", recorded_pid(p, "gateway")),
        (ports.gateway_admin_port, "gateway admin", recorded_pid(p, "gateway")),
    ]
    .map(|(port, role, recorded)| (port, role, port_holder(port, &p.home, recorded)));
    ports_verdict(&entries)
}

fn holder_text(h: &Holder) -> String {
    match h {
        Holder::Free => "free".to_owned(),
        Holder::Ours(pid) => format!("held by this instance's pid {pid}"),
        Holder::Other(pid, cmd) => format!("held by pid {pid} ({cmd}), which `sandbar up` did not start for this data directory"),
        Holder::Taken => "taken, but its holder could not be named (lsof is not installed, or the process is another user's)".to_owned(),
        Holder::Unavailable(e) => format!("cannot be bound: {e}"),
    }
}

pub fn ports_verdict(entries: &[(u16, &str, Holder)]) -> Line {
    let parts: Vec<String> = entries.iter().map(|(port, role, h)| format!("{role} {port} {}", holder_text(h))).collect();
    let ok = entries.iter().all(|(_, _, h)| matches!(h, Holder::Free | Holder::Ours(_)));
    if ok {
        Line::ok("ports", parts.join("; "))
    } else {
        Line::failed("ports", parts.join("; "))
    }
}

pub fn data_dir_line(home: &Path) -> Line {
    data_dir_verdict(home, disk::LOW_FREE_BYTES, disk::free_bytes)
}

pub fn data_dir_verdict(home: &Path, floor: u64, free: impl FnOnce(&Path) -> Option<u64>) -> Line {
    if let Err(e) = std::fs::create_dir_all(home) {
        return Line::failed("data directory", format!("{} cannot be created: {e}", home.display()));
    }
    let probe = home.join(format!(".doctor-probe-{}", std::process::id()));
    let round_trip = std::fs::write(&probe, b"sandbar doctor\n").and_then(|_| std::fs::read(&probe));
    let _ = std::fs::remove_file(&probe);
    match round_trip {
        Err(e) => return Line::failed("data directory", format!("{} is not writable: {e}", home.display())),
        Ok(b) if b != b"sandbar doctor\n" => return Line::failed("data directory", format!("{} is not writable: the probe came back different", home.display())),
        Ok(_) => {}
    }
    match free(home) {
        None => Line::failed("data directory", format!("{} is writable, but its free space cannot be read", home.display())),
        Some(n) if n < floor => Line::failed("data directory", format!("{} is writable, but {} free is below the {} floor", home.display(), disk::human_bytes(n), disk::human_bytes(floor))),
        Some(n) => Line::ok("data directory", format!("{} is writable; {} free (floor {})", home.display(), disk::human_bytes(n), disk::human_bytes(floor))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::{Path as AxumPath, State};
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::{delete, get, post};
    use axum::Json;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    #[test]
    fn a_tool_on_the_path_reports_its_version_and_one_that_is_not_there_names_itself() {
        let git = tool_line("git", &["--version"]);
        assert!(git.ok, "{}", git.text());
        assert!(git.detail.starts_with("git version "), "{}", git.detail);
        let bash = tool_line("bash", &["--version"]);
        assert!(bash.ok, "{}", bash.text());
        assert!(bash.detail.starts_with("GNU bash, version "), "{}", bash.detail);
        let missing = tool_line("sandbar-no-such-tool", &["--version"]);
        assert!(!missing.ok);
        assert_eq!(missing.detail, "sandbar-no-such-tool is not on PATH");
        assert_eq!(missing.text(), "sandbar-no-such-tool failed sandbar-no-such-tool is not on PATH");
    }

    #[test]
    fn the_cargo_line_names_a_cargo_that_is_installed_only_where_the_path_does_not_reach() {
        let d = crate::test_dir("doctor-cargo-line");
        let person = d.join("person");
        std::fs::create_dir_all(person.join(".cargo/bin")).unwrap();
        std::fs::create_dir_all(d.join("elsewhere/bin")).unwrap();
        std::fs::create_dir_all(d.join("nobody")).unwrap();
        let installed = person.join(".cargo/bin/cargo");
        write_tool_script(&installed, "#!/bin/sh\necho cargo 1.97.1\n");
        let elsewhere = d.join("elsewhere/bin/cargo");
        write_tool_script(&elsewhere, "#!/bin/sh\necho cargo 1.97.1\n");
        let bare = std::ffi::OsStr::new("/usr/bin:/bin:/usr/sbin:/sbin");

        let line = cargo_line_in(Some(bare), None, Some(person.as_os_str()));
        assert!(!line.ok, "the PATH of a control plane started from this environment reaches no cargo: {}", line.text());
        assert_eq!(line.detail, format!("cargo is not on PATH: a control plane started from this environment reaches the one installed at {} when it runs a verification itself, and the Dock launcher reaches it once `sandbar release shortcut` has written it, but a shell that control plane starts for a session inherits this PATH and finds none", installed.display()));

        let line = cargo_line_in(Some(bare), Some(d.join("elsewhere").as_os_str()), Some(person.as_os_str()));
        assert!(!line.ok);
        assert!(line.detail.contains(&format!("reaches the one installed at {}", elsewhere.display())) && !line.detail.contains(&installed.display().to_string()), "the cargo home is looked in before the home directory: {}", line.detail);

        let line = cargo_line_in(Some(std::ffi::OsStr::new(&format!("{}:/usr/bin:/bin", person.join(".cargo/bin").display()))), None, Some(person.as_os_str()));
        assert!(line.ok, "{}", line.text());
        assert_eq!(line.detail, format!("cargo 1.97.1 ({})", installed.display()));

        let line = cargo_line_in(Some(bare), Some(std::ffi::OsStr::new("")), Some(std::ffi::OsStr::new("")));
        let homebrew_has_cargo = ["/opt/homebrew/bin/cargo", "/usr/local/bin/cargo"].iter().any(|p| std::fs::metadata(p).map(|m| m.is_file()).unwrap_or(false));
        if homebrew_has_cargo {
            assert!(!line.ok);
        } else {
            assert_eq!(line.detail, "cargo is neither on PATH nor in /opt/homebrew/bin, /usr/local/bin: the Rust toolchain is not installed, or not where sandbar and ./verify.sh look", "an empty cargo home and an empty home add no directory: {}", line.detail);
        }
        let line = cargo_line_in(Some(bare), None, Some(d.join("nobody").as_os_str()));
        if !homebrew_has_cargo {
            assert_eq!(line.detail, format!("cargo is neither on PATH nor in {}, /opt/homebrew/bin, /usr/local/bin: the Rust toolchain is not installed, or not where sandbar and ./verify.sh look", d.join("nobody/.cargo/bin").display()), "{}", line.detail);
        }
        assert_eq!(dirs(None, None), vec![PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin")], "with neither home named, only the two Homebrew directories are looked in");
        assert_eq!(cargo_line().name, "cargo");
        let _ = std::fs::remove_dir_all(d);
    }

    fn write_tool_script(path: &std::path::Path, body: &str) {
        let temp = path.with_extension("writing");
        std::fs::write(&temp, body).unwrap();
        std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::rename(&temp, path).unwrap();
    }

    #[test]
    fn a_tool_that_exits_non_zero_is_a_failed_line_naming_its_exit_and_what_it_said() {
        let d = crate::test_dir("doctor-tool-fails");
        std::fs::create_dir_all(&d).unwrap();
        let script = d.join("git");
        write_tool_script(&script, "#!/bin/sh\necho boom from git >&2\nexit 3\n");
        let line = program_line("git", &script, &["--version"]);
        assert!(!line.ok);
        assert_eq!(line.detail, format!("{} --version exited 3: boom from git", script.display()));
        let silent = d.join("silent");
        write_tool_script(&silent, "#!/bin/sh\nexit 2\n");
        assert_eq!(program_line("git", &silent, &[]).detail, format!("{} exited 2: no output", silent.display()));
        let gone = program_line("git", &d.join("nothing-here"), &["--version"]);
        assert!(!gone.ok);
        assert!(gone.detail.starts_with("cannot run ") && gone.detail.contains("nothing-here"), "{}", gone.detail);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_tool_the_kernel_reports_as_busy_is_run_once_the_writer_lets_go() {
        let d = crate::test_dir("doctor-tool-busy");
        std::fs::create_dir_all(&d).unwrap();
        let script = d.join("git");
        write_tool_script(&script, "#!/bin/sh\necho boom from git >&2\nexit 3\n");
        let open = std::fs::OpenOptions::new().write(true).open(&script).unwrap();
        let holder = std::thread::spawn(move || {
            let _open = open;
            std::thread::sleep(std::time::Duration::from_millis(300));
        });
        let line = program_line("git", &script, &["--version"]);
        holder.join().unwrap();
        assert!(!line.ok, "{}", line.text());
        assert_eq!(line.detail, format!("{} --version exited 3: boom from git", script.display()));
        let _ = std::fs::remove_dir_all(d);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_tool_the_kernel_never_lets_go_of_is_still_a_failure_naming_the_path() {
        let d = crate::test_dir("doctor-tool-stuck");
        std::fs::create_dir_all(&d).unwrap();
        let script = d.join("git");
        write_tool_script(&script, "#!/bin/sh\nexit 2\n");
        let open = std::fs::OpenOptions::new().write(true).open(&script).unwrap();
        let line = program_line("git", &script, &[]);
        drop(open);
        assert!(!line.ok, "{}", line.text());
        assert!(line.detail.starts_with("cannot run ") && line.detail.contains(&script.display().to_string()) && line.detail.contains("os error 26"), "{}", line.detail);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_report_prints_its_ok_lines_in_order_and_its_failed_lines_last() {
        let mut r = Report::default();
        r.add(Line::ok("git", "git version 2.48.1"));
        r.add(Line::failed("gateway", "refused"));
        r.add(Line::ok("bash", "GNU bash, version 5.2"));
        r.add(Line::failed("ports", "8793 taken"));
        assert_eq!(r.exit_code(), 1);
        assert_eq!(
            r.printed(),
            vec![
                format!("{:<14} ok     git version 2.48.1", "git"),
                format!("{:<14} ok     GNU bash, version 5.2", "bash"),
                format!("{:<14} failed refused", "gateway"),
                format!("{:<14} failed 8793 taken", "ports")
            ]
        );
        let clean = Report { lines: vec![Line::ok("git", "fine")] };
        assert_eq!(clean.exit_code(), 0);
        assert!(clean.failed().is_empty());
    }

    #[test]
    fn every_profile_compiles_on_a_mac_and_a_broken_one_is_refused_with_what_seatbelt_said() {
        if !cfg!(target_os = "macos") {
            let line = seatbelt_line();
            assert!(line.ok, "not applicable elsewhere is not a failure: {}", line.text());
            assert!(line.detail.starts_with("not applicable"), "{}", line.detail);
            return;
        }
        let d = crate::test_dir("doctor-seatbelt");
        std::fs::create_dir_all(&d).unwrap();
        let state = d.join("state");
        let good = compile_profile(&sandbar_agent::sandbox::sandbox_profile("workspace-write", &d, &state).unwrap(), &d.join("good.sb")).unwrap();
        assert!(!d.join("good.sb").exists(), "the profile file is removed after the check");
        assert!(matches!(good, Compiled::Applied | Compiled::NotApplied(_)), "{good:?}");
        let e = compile_profile("(version 1)\n(allow nosuchoperation)\n", &d.join("bad.sb")).unwrap_err();
        assert!(e.starts_with("does not compile: ") && e.contains("nosuchoperation"), "{e}");
        assert!(!d.join("bad.sb").exists());
        let line = seatbelt_line();
        assert!(line.ok, "{}", line.text());
        assert!(line.detail.starts_with(&format!("{} profile(s) compile with {SEATBELT}", sandbar_agent::types::PERMISSIONS.len() + 1)), "{}", line.detail);
        if let Compiled::NotApplied(why) = good {
            assert!(line.detail.ends_with(&format!("; not applied here: {why}")), "{}", line.detail);
        }
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_taken_port_fails_the_line_naming_who_holds_it_and_our_own_process_does_not() {
        let ok = ports_verdict(&[(8790, "control plane api", Holder::Free), (8793, "gateway proxy", Holder::Ours(4242)), (8794, "gateway admin", Holder::Free)]);
        assert!(ok.ok, "{}", ok.text());
        assert_eq!(ok.detail, "control plane api 8790 free; gateway proxy 8793 held by this instance's pid 4242; gateway admin 8794 free");
        let taken = ports_verdict(&[(8790, "control plane api", Holder::Free), (8793, "gateway proxy", Holder::Other(501, "python3".to_owned()))]);
        assert!(!taken.ok);
        assert_eq!(taken.detail, "control plane api 8790 free; gateway proxy 8793 held by pid 501 (python3), which `sandbar up` did not start for this data directory");
        let unbindable = ports_verdict(&[(8790, "control plane api", Holder::Unavailable("Permission denied (os error 13)".to_owned()))]);
        assert!(!unbindable.ok);
        assert!(unbindable.detail.contains("cannot be bound: Permission denied"), "{}", unbindable.detail);
        let taken = ports_verdict(&[(8790, "control plane api", Holder::Taken)]);
        assert!(!taken.ok);
        assert_eq!(taken.detail, "control plane api 8790 taken, but its holder could not be named (lsof is not installed, or the process is another user's)");
        let unreadable = ports_line(Err("ports-invalid: api_port in ports.json must be a port number".to_owned()), &Paths { home: Path::new("/nonexistent-home").to_path_buf() });
        assert!(!unreadable.ok);
        assert!(unreadable.detail.contains("cannot be read") && unreadable.detail.contains("ports-invalid"), "{}", unreadable.detail);
    }

    async fn a_free_port(home: &Path) -> Option<u16> {
        for _ in 0..8 {
            let probe = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = probe.local_addr().unwrap().port();
            drop(probe);
            if port_holder(port, home, None) == Holder::Free {
                return Some(port);
            }
        }
        None
    }

    #[tokio::test]
    async fn a_port_this_test_holds_is_not_free_a_released_one_is_and_our_recorded_pid_makes_it_ours() {
        let home = Path::new("/nonexistent-home-for-ports");
        let held = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = held.local_addr().unwrap().port();
        let h = port_holder(port, home, None);
        assert!(
            matches!(h, Holder::Other(pid, _) if pid == std::process::id()) || matches!(h, Holder::Taken | Holder::Unavailable(_)),
            "a port held by this test process is neither free nor sandbar's own: {h:?}"
        );
        if let Holder::Other(pid, _) = &h {
            assert_eq!(port_holder(port, home, Some(*pid)), Holder::Ours(*pid), "the pid `up` recorded for this data directory is ours");
            assert_eq!(port_holder(port, home, Some(pid + 1)), h, "another recorded pid does not make the holder ours");
        }
        drop(held);
        let spare = a_free_port(home).await.expect("a port nobody holds is free (eight tries)");
        let d = crate::test_dir("doctor-ports-record");
        std::fs::create_dir_all(&d).unwrap();
        let held = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = held.local_addr().unwrap().port();
        let ports = Ports { api_port: port, gateway_proxy_port: spare, gateway_admin_port: spare, ..Ports::default() };
        let p = Paths { home: d.clone() };
        crate::cli::paths::write_ports(&d, &ports).unwrap();
        let line = ports_line(Ok(ports), &p);
        let failed_detail = line.detail.clone();
        assert!(!line.ok, "{failed_detail}");
        std::fs::create_dir_all(d.join("run")).unwrap();
        crate::cli::paths::write_record(&p.record("serve"), &serde_json::json!({"pid": std::process::id(), "command": "this test", "port": port, "started_at": "now"})).unwrap();
        let line = ports_line(Ok(ports), &p);
        let _ = std::fs::remove_dir_all(d);
        if matches!(h, Holder::Other(pid, _) if pid == std::process::id()) {
            assert!(line.ok, "a port held by the pid this data directory recorded for serve is ours: {} (was: {failed_detail})", line.text());
        } else {
            assert!(!line.ok && line.detail.contains("taken, but its holder could not be named"), "where no listener table names the holder, a held port stays failed and says why: {} (was: {failed_detail})", line.text());
        }
    }

    #[test]
    fn the_data_directory_is_created_and_probed_and_a_low_or_unknown_disk_fails_by_name() {
        let d = crate::test_dir("doctor-data-dir");
        let home = d.join("home");
        let ok = data_dir_verdict(&home, 1, |_| Some(120 * (1 << 30)));
        assert!(ok.ok, "{}", ok.text());
        assert!(home.is_dir(), "a missing data directory is created, as `status` creates it");
        assert!(!home.join(format!(".doctor-probe-{}", std::process::id())).exists(), "the probe file is removed");
        assert_eq!(ok.detail, format!("{} is writable; 120.0 GiB free (floor 1 B)", home.display()));
        let low = data_dir_verdict(&home, 10 * (1 << 30), |_| Some(9 * (1 << 30)));
        assert!(!low.ok);
        assert_eq!(low.detail, format!("{} is writable, but 9.0 GiB free is below the 10.0 GiB floor", home.display()));
        let unknown = data_dir_verdict(&home, 1, |_| None);
        assert!(!unknown.ok);
        assert!(unknown.detail.contains("free space cannot be read"), "{}", unknown.detail);
        let not_a_dir = d.join("a-file");
        std::fs::write(&not_a_dir, "x").unwrap();
        let e = data_dir_verdict(&not_a_dir, 1, |_| Some(1));
        assert!(!e.ok);
        assert!(e.detail.contains("cannot be created"), "{}", e.detail);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_read_only_data_directory_is_not_writable_unless_the_test_runs_as_root() {
        if unsafe { libc::getuid() } == 0 {
            return;
        }
        let d = crate::test_dir("doctor-data-dir-readonly");
        let home = d.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o555)).unwrap();
        let line = data_dir_verdict(&home, 1, |_| Some(1));
        let _ = std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o755));
        assert!(!line.ok, "{}", line.text());
        assert!(line.detail.contains("is not writable"), "{}", line.detail);
        let _ = std::fs::remove_dir_all(d);
    }

    #[derive(Clone, Default)]
    struct FakeGateway {
        models_status: Option<u16>,
        issue_status: Option<u16>,
        models_requests: Arc<AtomicUsize>,
        issued: Arc<AtomicUsize>,
        revoked: Arc<Mutex<Vec<String>>>,
    }

    async fn spawn(app: axum::Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        format!("http://{addr}")
    }

    fn bearer(headers: &HeaderMap) -> Option<String> {
        headers.get(axum::http::header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ").map(str::to_owned))
    }

    async fn fake_gateway(st: FakeGateway) -> Gateway {
        let admin = axum::Router::new()
            .route("/admin/tokens", post(fg_issue))
            .route("/admin/tokens/{id}", delete(fg_revoke))
            .with_state(st.clone());
        let proxy = axum::Router::new().route("/v1/models", get(fg_models)).with_state(st.clone());
        let admin_url = spawn(admin).await;
        let proxy_url = spawn(proxy).await;
        Gateway::with_proxy(&admin_url, &proxy_url)
    }

    async fn fg_issue(State(st): State<FakeGateway>) -> (StatusCode, Json<Value>) {
        st.issued.fetch_add(1, Ordering::SeqCst);
        match st.issue_status {
            Some(status) => (StatusCode::from_u16(status).unwrap(), Json(serde_json::json!({"error": {"message": "cannot issue token: database is locked", "type": "gateway_error"}}))),
            None => (StatusCode::CREATED, Json(serde_json::json!({"id": "tok-doctor", "token": "sbt-doctor", "task_id": "doctor", "project": "_doctor", "expires_at": 4_000_000_000u64}))),
        }
    }

    async fn fg_revoke(State(st): State<FakeGateway>, AxumPath(id): AxumPath<String>) -> Json<Value> {
        st.revoked.lock().unwrap().push(id.clone());
        Json(serde_json::json!({"id": id, "revoked": true}))
    }

    async fn fg_models(State(st): State<FakeGateway>, headers: HeaderMap) -> (StatusCode, Json<Value>) {
        st.models_requests.fetch_add(1, Ordering::SeqCst);
        if bearer(&headers).as_deref() != Some("sbt-doctor") {
            return (StatusCode::UNAUTHORIZED, Json(serde_json::json!({"error": {"message": "missing bearer token", "type": "gateway_error"}})));
        }
        match st.models_status {
            Some(status) => (StatusCode::from_u16(status).unwrap(), Json(serde_json::json!({"error": {"message": "token is unknown, revoked or expired", "type": "gateway_error"}}))),
            None => (StatusCode::OK, Json(serde_json::json!({"object": "list", "data": [{"id": "deepseek-flash"}, {"id": "glm-5.4"}]}))),
        }
    }

    fn paths_on(gw: &Gateway) -> anyhow::Result<Paths> {
        let d = crate::test_dir("doctor-gateway-home");
        std::fs::create_dir_all(&d).unwrap();
        let port = |url: &str| url.rsplit(':').next().unwrap().parse::<u16>().unwrap();
        let ports = Ports { gateway_proxy_port: port(&gw.proxy), gateway_admin_port: port(&gw.admin), ..Ports::default() };
        crate::cli::paths::write_ports(&d, &ports)?;
        Ok(Paths { home: d })
    }

    #[tokio::test]
    async fn a_gateway_that_serves_its_models_with_a_fresh_token_is_ok_and_the_token_is_revoked() {
        let st = FakeGateway::default();
        let gw = fake_gateway(st.clone()).await;
        let p = paths_on(&gw).unwrap();
        let line = gateway_line(&p, p.try_ports().ok().as_ref()).await;
        assert!(line.ok, "{}", line.text());
        assert_eq!(line.detail, format!("GET /v1/models on {} answered with 2 model(s), read with a token issued for this check and revoked after", gw.proxy));
        assert_eq!(st.issued.load(Ordering::SeqCst), 1);
        assert_eq!(*st.revoked.lock().unwrap(), vec!["tok-doctor".to_owned()], "the token the check issued is revoked afterwards");
        assert_eq!(st.models_requests.load(Ordering::SeqCst), 2, "one try without a token, one with it");
        let _ = std::fs::remove_dir_all(p.home);
    }

    #[tokio::test]
    async fn a_gateway_that_refuses_its_models_fails_the_line_and_the_doctor_exits_non_zero() {
        let st = FakeGateway { models_status: Some(401), ..FakeGateway::default() };
        let gw = fake_gateway(st.clone()).await;
        let p = paths_on(&gw).unwrap();
        let report = doctor(&p.home).await;
        let gateway = report.failed().into_iter().find(|l| l.name == "gateway").expect("the gateway line failed");
        assert!(
            gateway.detail.starts_with(&format!("GET /v1/models on {}/v1/models with a token issued for this check answered 401 Unauthorized: ", gw.proxy)) && gateway.detail.contains("token is unknown, revoked or expired"),
            "{}",
            gateway.detail
        );
        assert_eq!(st.issued.load(Ordering::SeqCst), 1, "one token was issued for the check");
        assert_eq!(*st.revoked.lock().unwrap(), vec!["tok-doctor".to_owned()], "and revoked afterwards");
        assert_eq!(report.exit_code(), 1);
        let printed = report.printed();
        let oks = report.lines.iter().filter(|l| l.ok).count();
        assert!(printed.iter().position(|t| t == &gateway.text()).unwrap() >= oks, "the failing lines come after every ok line: {printed:?}");
        let _ = std::fs::remove_dir_all(p.home);
    }

    #[tokio::test]
    async fn a_gateway_that_will_not_issue_a_token_and_one_that_is_down_are_named() {
        let st = FakeGateway { issue_status: Some(500), ..FakeGateway::default() };
        let gw = fake_gateway(st).await;
        let p = paths_on(&gw).unwrap();
        let line = gateway_line(&p, p.try_ports().ok().as_ref()).await;
        assert!(!line.ok);
        assert!(
            line.detail.starts_with(&format!("GET /v1/models on {}/v1/models answered 401 Unauthorized, and the gateway will not issue a token for it: ", gw.proxy)) && line.detail.contains("cannot issue token: database is locked"),
            "{}",
            line.detail
        );
        let down = Gateway::with_proxy("http://127.0.0.1:1", "http://127.0.0.1:1");
        let e = models_answer(&down).await.unwrap_err();
        assert!(e.starts_with("the gateway answers neither at http://127.0.0.1:1/v1/models nor on its admin API at http://127.0.0.1:1 (is `sandbar up` done?)"), "{e}");
        let unreadable = gateway_line(&p, None).await;
        assert!(!unreadable.ok);
        assert!(unreadable.detail.contains("ports cannot be read"), "{}", unreadable.detail);
        let _ = std::fs::remove_dir_all(p.home);
    }
}
