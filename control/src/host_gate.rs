#![allow(unreachable_pub)]
use std::collections::{HashMap, VecDeque};
use std::ffi::OsStr;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use serde_json::{Value, json};

use sandbar_agent::build_cache::BuildCache;
use sandbar_agent::sandbox::{CacheClient, SANDBOX_EXEC, SandboxRuntime, prepare_sandbox_with_cache, sandbox_exec_available, sandbox_shell_env};
use sandbar_agent::sweep::{TurnSweep, sentence};

pub const PERMISSION: &str = "workspace-write";

pub const SHELL: &str = "/bin/sh";
pub const HEARTBEAT_EVERY: Duration = Duration::from_secs(10);
pub const FETCH_COMMAND: &str = "cargo fetch --locked";
pub const FETCH_BUDGET: Duration = Duration::from_secs(300);
pub const METADATA_COMMAND: &str = "cargo metadata --format-version 1 --no-deps --offline";
const METADATA_BUDGET: Duration = Duration::from_secs(10);
const PROBES_BUDGET: Duration = Duration::from_secs(30);
const FETCH_DEPTH: usize = 4;
const FETCH_MAX_DIRS: usize = 16;
const FETCH_SKIP: &[&str] = &["target", "node_modules"];

pub struct HostRun {
    pub worktree: PathBuf,
    pub command: String,
    pub timeout: Duration,
    pub stdout_path: PathBuf,
    pub stderr_path: PathBuf,
    pub turn: String,
}

#[derive(Debug)]
pub struct HostOutcome {
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub processes_stopped: Value,
}

pub fn available() -> bool {
    sandbox_exec_available()
}

pub fn cache_client(cache: Option<&BuildCache>) -> Option<CacheClient> {
    cache.and_then(CacheClient::of)
}

pub fn prepare(worktree: &Path, state_dir: &Path, control: &Path, cache: Option<&BuildCache>) -> anyhow::Result<SandboxRuntime> {
    let client = cache_client(cache);
    prepare_sandbox_with_cache(PERMISSION, &[worktree.to_path_buf()], state_dir, control, &[], client.as_ref())
}

pub fn environment(state_dir: &Path, cache: Option<&BuildCache>) -> Vec<(String, String)> {
    let serve_env: HashMap<String, String> = std::env::vars().collect();
    environment_in(&serve_env, state_dir, cache)
}

pub fn environment_in(serve_env: &HashMap<String, String>, state_dir: &Path, cache: Option<&BuildCache>) -> Vec<(String, String)> {
    let mut env = sandbox_shell_env(serve_env, state_dir);
    env.insert("SANDBAR_PERMISSION".into(), PERMISSION.into());
    let own = |name: &str| serve_env.get(name).map(String::as_str).map(OsStr::new);
    if let Some(path) = crate::toolchain::path_for_verification(own("PATH"), own("CARGO_HOME"), own("HOME")) {
        env.insert("PATH".into(), path.to_string_lossy().into_owned());
    }
    match cache {
        Some(cache) if cache.wrapped() => {
            env.insert("SANDBAR_SCCACHE_DIR".into(), cache.dir.clone());
            env.insert(crate::builtin::ATTACHED_ENV.into(), "1".into());
            for (name, value) in cache.env() {
                env.insert(name, value);
            }
        }
        Some(cache) => {
            env.insert("SANDBAR_SCCACHE_DIR".into(), cache.dir.clone());
            env.insert("SANDBAR_NO_BUILD_CACHE".into(), "1".into());
        }
        None => {
            env.insert("SANDBAR_NO_BUILD_CACHE".into(), "1".into());
        }
    }
    env.into_iter().collect()
}

pub fn args(profile: &Path, command: &str) -> Vec<String> {
    vec![SANDBOX_EXEC.into(), "-f".into(), profile.to_string_lossy().into_owned(), SHELL.into(), "-c".into(), command.to_owned()]
}

fn kill_group(pid: u32) {
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGKILL);
        libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
    }
}

fn spawn(run: &HostRun, program: &str, args: &[String], env: &[(String, String)]) -> anyhow::Result<tokio::process::Child> {
    for path in [&run.stdout_path, &run.stderr_path] {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).with_context(|| format!("cannot create {}", parent.display()))?;
        }
    }
    let stdout = std::fs::File::create(&run.stdout_path).with_context(|| format!("cannot create {}", run.stdout_path.display()))?;
    let stderr = std::fs::File::create(&run.stderr_path).with_context(|| format!("cannot create {}", run.stderr_path.display()))?;
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .current_dir(&run.worktree)
        .env_clear()
        .env(sandbar_agent::sweep::TURN_VAR, &run.turn)
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .process_group(0)
        .kill_on_drop(true);
    for (name, value) in env {
        cmd.env(name, value);
    }
    cmd.spawn().with_context(|| format!("cannot start {program} for `{}` in {}", run.command, run.worktree.display()))
}

async fn stop(child: &mut tokio::process::Child, pid: u32) {
    kill_group(pid);
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
}

pub async fn run<F, Fut, C>(run: HostRun, runtime: &SandboxRuntime, env: &[(String, String)], beat: F, cancelled: C) -> anyhow::Result<HostOutcome>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
    C: Future<Output = ()>,
{
    let child = spawn(&run, SANDBOX_EXEC, &args(&runtime.profile, &run.command)[1..], env)?;
    waited(run, child, runtime.state_dir.clone(), "sandbox-exec", beat, cancelled).await
}

async fn waited<F, Fut, C>(run: HostRun, mut child: tokio::process::Child, sweep_dir: PathBuf, program: &str, mut beat: F, cancelled: C) -> anyhow::Result<HostOutcome>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
    C: Future<Output = ()>,
{
    let sweep = TurnSweep::new(&run.turn);
    sweep.dir(sweep_dir);
    sweep.dir(run.worktree.clone());
    let _sweep = sweep.guard();
    let pid = child.id().with_context(|| format!("{program} did not start a process"))?;
    sweep.started(pid);
    let deadline = tokio::time::Instant::now() + run.timeout;
    tokio::pin!(cancelled);
    let status = loop {
        tokio::select! {
            st = child.wait() => break Some(st),
            _ = tokio::time::sleep_until(deadline) => {
                kill_group(pid);
                break None;
            }
            _ = tokio::time::sleep(HEARTBEAT_EVERY) => {
                if !beat().await {
                    kill_group(pid);
                    bail!("the activity was cancelled or timed out while `{}` ran on the host; its process group was killed{}", run.command, sentence(&sweep.stopped()));
                }
            }
            _ = &mut cancelled => {
                kill_group(pid);
                bail!("the activity was cancelled while `{}` ran on the host; its process group was killed{}", run.command, sentence(&sweep.stopped()));
            }
        }
    };
    sweep.ended(pid);
    let Some(status) = status else {
        stop(&mut child, pid).await;
        return Ok(HostOutcome { exit_code: None, timed_out: true, processes_stopped: sweep.stopped() });
    };
    let status = status.with_context(|| format!("{program} did not report a status"))?;
    Ok(HostOutcome { exit_code: status.code(), timed_out: false, processes_stopped: sweep.stopped() })
}

#[derive(Debug, Clone, Default)]
pub struct Fetched {
    pub dirs: Vec<PathBuf>,
    pub exits: Vec<Option<i32>>,
    pub timed_out: bool,
    pub stopped: Value,
    pub error: Option<String>,
    pub elapsed: Duration,
    pub downloaded: Vec<String>,
    pub text: String,
    pub tail: String,
    pub not_workspace_roots: Vec<PathBuf>,
    pub undecided: Vec<PathBuf>,
    pub log: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    Root,
    NotRoot,
    Unanswered,
}

#[derive(Debug, Clone, Copy)]
pub struct Probes {
    pub each: Duration,
    pub total: Duration,
}

pub const PROBES: Probes = Probes { each: METADATA_BUDGET, total: PROBES_BUDGET };

pub async fn workspace_roots(dirs: &[PathBuf], env: &[(String, String)], probes: Probes) -> Vec<Asked> {
    let began = Instant::now();
    let mut asked = Vec::with_capacity(dirs.len());
    for dir in dirs {
        let left = probes.total.saturating_sub(began.elapsed()).min(probes.each);
        asked.push(if left.is_zero() { Asked::Unanswered } else { ask_workspace_root(dir, env, left).await });
    }
    asked
}

async fn ask_workspace_root(dir: &Path, env: &[(String, String)], left: Duration) -> Asked {
    let mut command = tokio::process::Command::new(SHELL);
    command.args(["-c", &format!("exec {METADATA_COMMAND}")]).current_dir(dir).env_clear().envs(env.iter().cloned()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).process_group(0).kill_on_drop(true);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(_) => return Asked::Unanswered,
    };
    let pid = child.id();
    let mut stdout = child.stdout.take();
    let mut out = Vec::new();
    let status = tokio::time::timeout(left, async { tokio::try_join!(drain(&mut stdout, &mut out), child.wait()) }).await;
    let (_, status) = match status {
        Ok(Ok(answered)) => answered,
        Ok(Err(_)) => return Asked::Unanswered,
        Err(_) => {
            if let Some(pid) = pid {
                kill_group(pid);
            }
            let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
            return Asked::Unanswered;
        }
    };
    if !status.success() {
        return Asked::NotRoot;
    }
    let Ok(value) = serde_json::from_slice::<Value>(&out) else { return Asked::Unanswered };
    match value.get("workspace_root").and_then(Value::as_str).map(Path::new) {
        Some(root) if same_path(root, dir) => Asked::Root,
        Some(_) => Asked::NotRoot,
        None => Asked::Unanswered,
    }
}

async fn drain<P: tokio::io::AsyncRead + Unpin>(pipe: &mut Option<P>, into: &mut Vec<u8>) -> std::io::Result<()> {
    match pipe {
        Some(pipe) => tokio::io::AsyncReadExt::read_to_end(pipe, into).await.map(|_| ()),
        None => Ok(()),
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

fn last_lines(text: &str) -> String {
    crate::gate::tail(&crate::gate::keep_tail_bytes(text, crate::gate::OUTPUT_TAIL_BYTES), crate::gate::DETAIL_LINES)
}

impl Fetched {
    pub fn ok(&self) -> bool {
        self.error.is_none() && !self.timed_out && self.exits.len() == self.dirs.len() && self.exits.iter().all(|code| *code == Some(0))
    }

    pub fn json(&self) -> Value {
        json!({
            "command": FETCH_COMMAND,
            "dirs": self.dirs.iter().map(|d| d.display().to_string()).collect::<Vec<_>>(),
            "exit_codes": self.exits,
            "timed_out": self.timed_out,
            "stopped": self.stopped,
            "error": self.error,
            "elapsed_s": (self.elapsed.as_secs_f64() * 100.0).round() / 100.0,
            "downloaded": self.downloaded,
            "failed_dirs": self.failures().iter().map(|(dir, _)| dir.display().to_string()).collect::<Vec<_>>(),
            "not_workspace_roots": self.not_workspace_roots.iter().map(|d| d.display().to_string()).collect::<Vec<_>>(),
            "undecided": self.undecided.iter().map(|d| d.display().to_string()).collect::<Vec<_>>(),
            "log": self.log,
        })
    }

    pub fn said(&self) -> String {
        if self.dirs.is_empty() {
            return if self.timed_out {
                format!("No `{FETCH_COMMAND}` ran before the command: its budget was spent before the first one could start, {} s after the step began.", self.elapsed.as_secs())
            } else {
                "No crate was fetched on the host before the run: cargo names no workspace root among the directories that hold a Cargo.lock.".to_owned()
            };
        }
        let dirs = self.dirs.iter().map(|d| d.display().to_string()).collect::<Vec<_>>().join(", ");
        let undecided = if self.undecided.is_empty() {
            String::new()
        } else {
            let undecided = self.undecided.iter().map(|d| d.display().to_string()).collect::<Vec<_>>().join(", ");
            format!("; cargo could not say in time whether {undecided} is a workspace root, so each was fetched too")
        };
        let base = format!("Before the command ran, `{FETCH_COMMAND}` ran on the host, outside the sandbox, in {dirs}, to fill the cargo registry cache the sandbox may only read{undecided}");
        if self.ok() {
            return format!("{base}; it put {} crate(s) there: {}.", self.downloaded.len(), self.downloaded.join(", "));
        }
        let why = if let Some(error) = &self.error {
            error.clone()
        } else if self.timed_out {
            format!("it was stopped after using its whole budget of {} s", self.elapsed.as_secs())
        } else {
            self.failures().iter().map(|(dir, code)| format!("`{}` ended with {} in {}", FETCH_COMMAND, code.map(|c| format!("exit status {c}")).unwrap_or_else(|| "no status".into()), dir.display())).collect::<Vec<_>>().join("; ")
        };
        format!("{base}; {why}. Its own last lines:\n{}", self.tail)
    }

    pub fn failures(&self) -> Vec<(&Path, Option<i32>)> {
        self.dirs.iter().zip(self.exits.iter()).filter(|(_, code)| **code != Some(0)).map(|(dir, code)| (dir.as_path(), *code)).collect()
    }
}

pub fn lockfile_dirs(worktree: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut queue = VecDeque::from([(worktree.to_path_buf(), 0usize)]);
    while let Some((dir, depth)) = queue.pop_front() {
        if dir.join("Cargo.toml").is_file() && dir.join("Cargo.lock").is_file() {
            found.push(dir.clone());
        }
        if depth >= FETCH_DEPTH || found.len() >= FETCH_MAX_DIRS {
            continue;
        }
        let mut children: Vec<PathBuf> = std::fs::read_dir(&dir).map(|read| read.flatten().filter_map(|entry| entry.file_type().ok().filter(|t| t.is_dir()).map(|_| entry.path())).collect()).unwrap_or_default();
        children.sort();
        for child in children {
            let name = child.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.starts_with('.') || FETCH_SKIP.contains(&name) {
                continue;
            }
            queue.push_back((child, depth + 1));
        }
    }
    found
}

pub fn downloaded(output: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for line in output.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix("Downloaded ").map(str::trim).filter(|n| !n.is_empty()) {
            if !names.iter().any(|seen| seen == name) {
                names.push(name.to_owned());
            }
        }
    }
    names
}

pub async fn fetch_locked<F, Fut, C>(dirs: &[PathBuf], log: &Path, turn: &str, budget: Duration, probes: Probes, env: &[(String, String)], mut beat: F, cancelled: C) -> anyhow::Result<Fetched>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
    C: Future<Output = ()>,
{
    let began = Instant::now();
    let mut fetched = Fetched { log: log.to_path_buf(), ..Default::default() };
    let asked = workspace_roots(dirs, env, probes).await;
    let of = |answer: Asked| dirs.iter().zip(&asked).filter(|(_, asked)| **asked == answer).map(|(dir, _)| dir.clone()).collect::<Vec<_>>();
    fetched.not_workspace_roots = of(Asked::NotRoot);
    fetched.undecided = of(Asked::Unanswered);
    let roots = dirs.iter().zip(&asked).filter(|(_, asked)| **asked != Asked::NotRoot).map(|(dir, _)| dir.clone()).collect::<Vec<_>>();
    let fetching = Instant::now();
    let (stdout_path, stderr_path) = (log.with_extension("stdout.log"), log.with_extension("stderr.log"));
    let mut text = String::new();
    tokio::pin!(cancelled);
    for dir in &roots {
        let left = budget.saturating_sub(fetching.elapsed());
        if left.is_zero() {
            fetched.timed_out = true;
            break;
        }
        let run = HostRun { worktree: dir.clone(), command: FETCH_COMMAND.to_owned(), timeout: left, stdout_path: stdout_path.clone(), stderr_path: stderr_path.clone(), turn: turn.to_owned() };
        fetched.dirs.push(dir.clone());
        let child = match spawn(&run, SHELL, &["-c".to_owned(), FETCH_COMMAND.to_owned()], env) {
            Ok(child) => child,
            Err(e) => {
                fetched.error = Some(format!("`{FETCH_COMMAND}` could not start: {e:#}"));
                break;
            }
        };
        let outcome = match waited(run, child, dir.clone(), &format!("`{FETCH_COMMAND}`"), &mut beat, cancelled.as_mut()).await {
            Ok(outcome) => outcome,
            Err(e) => {
                fetched.text = text;
                let _ = std::fs::write(log, &fetched.text);
                return Err(e);
            }
        };
        let mut block = format!("== `{FETCH_COMMAND}` in {} ==\n", dir.display());
        for part in [std::fs::read_to_string(&stdout_path).unwrap_or_default(), std::fs::read_to_string(&stderr_path).unwrap_or_default()] {
            block.push_str(&part);
            if !part.is_empty() && !part.ends_with('\n') {
                block.push('\n');
            }
        }
        for name in downloaded(&block) {
            if !fetched.downloaded.iter().any(|seen| *seen == name) {
                fetched.downloaded.push(name);
            }
        }
        if outcome.timed_out {
            fetched.timed_out = true;
            fetched.stopped = outcome.processes_stopped;
            block.push_str("(stopped: its budget was spent)\n");
        } else {
            fetched.exits.push(outcome.exit_code);
        }
        if outcome.timed_out || outcome.exit_code != Some(0) {
            fetched.tail = last_lines(&block);
        }
        text.push_str(&block);
    }
    fetched.text = text;
    let _ = std::fs::write(log, &fetched.text);
    let _ = std::fs::remove_file(&stdout_path);
    let _ = std::fs::remove_file(&stderr_path);
    if fetched.tail.is_empty() {
        fetched.tail = last_lines(&fetched.text);
    }
    fetched.elapsed = began.elapsed();
    Ok(fetched)
}

#[derive(Debug, Clone)]
pub struct Measured {
    pub timed_out: bool,
    pub exit_code: Option<i32>,
    pub processes_stopped: Value,
    pub output: String,
}

#[derive(Debug)]
pub struct Measuring {
    pub last: Measured,
    pub lost_server: crate::gate::LostServer,
}

pub async fn run_measuring<F, Fut>(began: Instant, budget_s: u64, server: &str, mut run_once: F) -> anyhow::Result<Measuring>
where
    F: FnMut(u64) -> Fut,
    Fut: Future<Output = anyhow::Result<Measured>> + 'static,
{
    let mut lost_server = crate::gate::LostServer::default();
    let last = loop {
        let left = budget_s.saturating_sub(began.elapsed().as_secs());
        let ran = run_once(left).await?;
        if ran.timed_out || ran.exit_code == Some(0) || !crate::gate::LostServer::due(&ran.output) {
            break ran;
        }
        if !lost_server.went_away(server, &ran.output, Duration::from_secs(budget_s.saturating_sub(began.elapsed().as_secs()))) {
            break ran;
        }
    };
    Ok(Measuring { last, lost_server })
}

pub async fn toolchain() -> (String, String) {
    let mut sh = tokio::process::Command::new("sh");
    sh.args(["-c", "hostname; rustc --version; cargo --version; git --version"]);
    if let Some(path) = crate::toolchain::own_path_for_verification() {
        sh.env("PATH", path);
    }
    let out = sh.output().await;
    let text = match out {
        Ok(o) => format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)),
        Err(_) => String::new(),
    };
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let runner = lines.next().unwrap_or("control-plane").to_owned();
    let said = lines.collect::<Vec<_>>().join("; ");
    (runner, if said.is_empty() { "missing".into() } else { said })
}

pub async fn receipt_environment(cache: Option<&BuildCache>) -> Value {
    let (runner, toolchain) = toolchain().await;
    json!({
        "runner": runner,
        "runtime": crate::types::RUNTIME_HOST,
        "toolchain": toolchain,
        "fingerprint": crate::gate::fingerprint(crate::types::RUNTIME_HOST, &toolchain),
        "build_cache": cache.map(|c| serde_json::to_value(c).unwrap_or(Value::Null)).unwrap_or(Value::Null),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sandbar_agent::sandbox::prepare_sandbox_for;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    fn scratch(tag: &str) -> PathBuf {
        let d = crate::test_dir(&format!("host-gate-{tag}"));
        std::fs::create_dir_all(d.join("wt")).unwrap();
        std::fs::create_dir_all(d.join("run")).unwrap();
        d
    }

    fn runtime(d: &Path) -> SandboxRuntime {
        prepare_sandbox_for(PERMISSION, &[d.join("wt")], &d.join("run/state/verify-tests"), &d.join("run/state/verify-tests-control"), &[]).unwrap()
    }

    fn host_run(d: &Path, command: &str, timeout_s: u64) -> HostRun {
        let tag = d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        HostRun {
            worktree: d.join("wt"),
            command: command.to_owned(),
            timeout: Duration::from_secs(timeout_s),
            stdout_path: d.join("run/verify_tests.stdout.log"),
            stderr_path: d.join("run/verify_tests.stderr.log"),
            turn: format!("verify:host-gate-tests-{tag}"),
        }
    }

    #[test]
    fn the_command_is_sh_c_under_sandbox_exec_with_the_profiles_own_path() {
        if !available() {
            eprintln!("note: sandbox-exec is not available here; the host run's profile was not written");
            return;
        }
        let d = scratch("args");
        let rt = runtime(&d);
        let a = args(&rt.profile, "./verify.sh");
        assert_eq!(a[0], SANDBOX_EXEC);
        assert_eq!(&a[1..3], &["-f".to_owned(), rt.profile.to_string_lossy().into_owned()]);
        assert_eq!(&a[3..], &["/bin/sh".to_owned(), "-c".to_owned(), "./verify.sh".to_owned()]);
        assert!(rt.profile.is_file(), "the profile a round's sandbox would run under is on disk: {}", rt.profile.display());
        let profile = std::fs::read_to_string(&rt.profile).unwrap();
        assert!(profile.contains("(deny default)") && profile.contains("file-write*"), "{profile}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_host_run_reaches_the_shared_cache_as_a_client_and_owns_nothing_of_it() {
        let d = scratch("cache");
        let cache = BuildCache { dir: d.join("cache").to_string_lossy().into_owned(), wrapper: Some("/opt/sccache".into()), basedir: None, note: None };
        let client = cache_client(Some(&cache)).expect("a wrapped cache has a client");
        assert_eq!(client.socket, cache.socket(), "the client reaches the daemon's socket");
        let plain = BuildCache { dir: cache.dir.clone(), wrapper: None, basedir: None, note: Some("no daemon".into()) };
        assert!(cache_client(Some(&plain)).is_none(), "a cache with no daemon hands over no client, and the run builds with plain rustc");
        assert!(cache_client(None).is_none());
        if !available() {
            eprintln!("note: sandbox-exec is not available here; the host run's profile was not written");
            let _ = std::fs::remove_dir_all(&d);
            return;
        }
        let rt = prepare(&d.join("wt"), &d.join("run/state/verify-tests"), &d.join("run/state/verify-tests-control"), Some(&cache)).unwrap();
        let profile = std::fs::read_to_string(&rt.profile).unwrap();
        assert!(profile.contains("(allow file-write-data (literal \""), "{profile}");
        assert!(profile.contains("server.sock"), "{profile}");
        assert!(!profile.contains(&format!("(subpath \"{}\")", std::fs::canonicalize(d.join("cache")).unwrap_or_else(|_| d.join("cache")).display())), "the cache directory itself is never a writable root: {profile}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_environment_is_the_sandbox_one_plus_the_cache_the_control_plane_hands_over() {
        let d = scratch("env");
        let cache = BuildCache { dir: d.join("cache").to_string_lossy().into_owned(), wrapper: Some("/opt/sccache".into()), basedir: None, note: None };
        let state = d.join("state");
        let env: HashMap<String, String> = environment(&state, Some(&cache)).into_iter().collect();
        assert_eq!(env["HOME"], state.join("home").to_string_lossy());
        assert_eq!(env["TMPDIR"], state.join("tmp").to_string_lossy());
        assert_eq!(env["SANDBAR_PERMISSION"], PERMISSION);
        assert_eq!(env["RUSTC_WRAPPER"], "/opt/sccache");
        assert_eq!(env["SCCACHE_SERVER_UDS"], cache.socket().to_string_lossy());
        assert_eq!(env[crate::builtin::ATTACHED_ENV], "1");
        assert!(!env.contains_key("SANDBAR_NO_BUILD_CACHE"), "{env:?}");

        let plain = BuildCache { dir: cache.dir.clone(), wrapper: None, basedir: None, note: Some("no daemon".into()) };
        let env: HashMap<String, String> = environment(&state, Some(&plain)).into_iter().collect();
        assert!(!env.contains_key("RUSTC_WRAPPER") && !env.contains_key(crate::builtin::ATTACHED_ENV), "{env:?}");
        assert_eq!(env["SANDBAR_NO_BUILD_CACHE"], "1");
        assert_eq!(env["SANDBAR_SCCACHE_DIR"], cache.dir);
        for name in env.keys() {
            assert!(!name.contains("KEY") && !name.contains("TOKEN") && !name.contains("SECRET"), "{name}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_control_plane_whose_path_reaches_no_cargo_hands_the_host_run_a_path_that_does() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = scratch("env-toolchain");
        let person = d.join("person");
        std::fs::create_dir_all(person.join(".cargo/bin")).unwrap();
        let installed = person.join(".cargo/bin/cargo");
        std::fs::write(&installed, "#!/bin/sh\necho cargo 1.97.1\n").unwrap();
        std::fs::set_permissions(&installed, std::fs::Permissions::from_mode(0o755)).unwrap();
        let elsewhere = d.join("elsewhere");
        std::fs::create_dir_all(elsewhere.join("bin")).unwrap();
        let other = elsewhere.join("bin/cargo");
        std::fs::write(&other, "#!/bin/sh\necho cargo 1.97.1\n").unwrap();
        std::fs::set_permissions(&other, std::fs::Permissions::from_mode(0o755)).unwrap();
        let handed = |serve: &[(&str, &str)]| -> HashMap<String, String> {
            let serve_env: HashMap<String, String> = serve.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
            environment_in(&serve_env, &d.join("state"), None).into_iter().collect()
        };
        let bare = "/usr/bin:/bin:/usr/sbin:/sbin";
        let homebrew_has_cargo = ["/opt/homebrew/bin/cargo", "/usr/local/bin/cargo"].iter().any(|p| std::fs::metadata(p).map(|m| m.is_file()).unwrap_or(false));

        let env = handed(&[("PATH", bare), ("HOME", person.to_str().unwrap())]);
        assert_eq!(env["PATH"], format!("{bare}:{}", person.join(".cargo/bin").display()), "the run's PATH reaches the toolchain the control plane's does not: {env:?}");
        assert_eq!(env["CARGO_HOME"], person.join(".cargo").to_string_lossy());
        assert_eq!(env["HOME"], d.join("state/home").to_string_lossy(), "the sandbox's home is the state directory's; the toolchain it reaches is the person's");

        let env = handed(&[("PATH", bare), ("HOME", person.to_str().unwrap()), ("CARGO_HOME", elsewhere.to_str().unwrap())]);
        assert_eq!(env["PATH"], format!("{bare}:{}", elsewhere.join("bin").display()), "the cargo home is looked in before the home directory, as the gate takes them: {env:?}");

        let reaches = format!("{}:/usr/bin:/bin", person.join(".cargo/bin").display());
        let env = handed(&[("PATH", reaches.as_str()), ("HOME", person.to_str().unwrap())]);
        assert_eq!(env["PATH"], reaches, "a PATH that already reaches a cargo is handed down as it is");
        if !homebrew_has_cargo {
            let env = handed(&[("PATH", bare), ("HOME", d.join("nobody").to_str().unwrap())]);
            assert_eq!(env["PATH"], bare, "with no cargo anywhere the PATH is handed down as it is, and the command fails as it would have");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn the_receipt_environment_names_the_host_and_hashes_its_toolchain() {
        let d = scratch("receipt-env");
        let env = receipt_environment(None).await;
        assert_eq!(env["runtime"], json!("host"));
        assert!(env["runner"].as_str().is_some_and(|r| !r.is_empty()));
        assert!(env["toolchain"].as_str().is_some_and(|t| t.contains("rustc") || t == "missing"), "{env}");
        assert_eq!(env["fingerprint"], json!(crate::gate::fingerprint("host", env["toolchain"].as_str().unwrap_or_default())));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_green_command_writes_its_output_and_a_write_outside_the_roots_is_denied() {
        if !available() {
            eprintln!("note: sandbox-exec is not available here; the host run was not exercised");
            return;
        }
        let d = scratch("run");
        let rt = runtime(&d);
        let env = environment(&rt.state_dir, None);
        let run = host_run(&d, "pwd; echo out; echo err >&2; exit 0", 60);
        let outcome = run_host(run, &rt, &env).await.unwrap();
        assert_eq!((outcome.exit_code, outcome.timed_out), (Some(0), false));
        let stdout = std::fs::read_to_string(d.join("run/verify_tests.stdout.log")).unwrap();
        let stderr = std::fs::read_to_string(d.join("run/verify_tests.stderr.log")).unwrap();
        assert!(stdout.contains("out") && stderr.contains("err"), "{stdout} / {stderr}");
        let outside = d.join("outside");
        let run = host_run(&d, &format!("touch '{}'", outside.display()), 60);
        let outcome = run_host(run, &rt, &env).await.unwrap();
        assert_ne!(outcome.exit_code, Some(0), "a write outside the roots is denied by the profile");
        assert!(!outside.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_sandbox_shell_runs_the_structural_search_tool_from_the_path_it_inherits() {
        if !available() {
            eprintln!("note: sandbox-exec is not available here; the search tool was not run under the profile");
            return;
        }
        use std::os::unix::fs::PermissionsExt as _;
        let d = scratch("search-tool");
        let rt = runtime(&d);
        let fake = d.join("bin");
        std::fs::create_dir_all(&fake).unwrap();
        for tool in ["sg", "ast-grep"] {
            let script = fake.join(tool);
            std::fs::write(&script, "#!/bin/sh\necho ast-grep 0.0.0-fake\n").unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let run = |serve_env: &HashMap<String, String>, command: &str| -> std::process::Output {
            std::process::Command::new(&rt.shell)
                .args(["-c", command])
                .env_clear()
                .envs(sandbox_shell_env(serve_env, &rt.state_dir))
                .current_dir(&d.join("wt"))
                .output()
                .unwrap()
        };
        let handed: HashMap<String, String> = [("PATH".to_owned(), format!("{}:/usr/bin:/bin", fake.display()))].into_iter().collect();
        for tool in ["sg", "ast-grep"] {
            let out = run(&handed, &format!("{tool} --version"));
            assert!(out.status.success(), "{tool} --version through the sandbox shell: {}", String::from_utf8_lossy(&out.stderr));
            assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ast-grep 0.0.0-fake", "{tool} is the one on the PATH the serve process hands down");
        }

        let host_path = std::env::var("PATH").unwrap_or_default();
        let real = std::env::split_paths(&host_path).map(|dir| dir.join("ast-grep")).find(|tool| tool.is_file());
        let Some(real) = real else {
            eprintln!("note: no ast-grep on this host's PATH; the fake stood in for the real binary");
            let _ = std::fs::remove_dir_all(&d);
            return;
        };
        let host: HashMap<String, String> = [("PATH".to_owned(), host_path)].into_iter().collect();
        let mut tools = vec!["ast-grep"];
        if real.with_file_name("sg").is_file() {
            tools.push("sg");
        }
        for tool in tools {
            let out = run(&host, &format!("{tool} --version"));
            assert!(out.status.success(), "the real {tool} at {} runs under the profile: {}", real.display(), String::from_utf8_lossy(&out.stderr));
            assert!(String::from_utf8_lossy(&out.stdout).trim().starts_with("ast-grep "), "the real {tool} prints its version: {}", String::from_utf8_lossy(&out.stdout));
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    const LOST_DAEMON_OUTPUT: &str = "sccache: error: failed to execute compile\nsccache: caused by: Failed to send data to or receive data from server\nsccache: warning: The server looks like it shut down unexpectedly, compiling locally instead\nerror: could not compile `serde_core` (lib)\n";

    const LOST_DAEMON_LINES: &str = "echo 'sccache: error: failed to execute compile' >&2; \
     echo 'sccache: caused by: Failed to send data to or receive data from server' >&2; \
     echo 'sccache: caused by: Broken pipe (os error 32)' >&2; \
     echo 'sccache: warning: The server looks like it shut down unexpectedly, compiling locally instead' >&2; \
     echo 'error: could not compile `serde_core` (lib)'; exit 101";

    #[tokio::test]
    async fn a_measuring_whose_build_loses_the_cache_daemon_is_run_once_more_and_a_green_second_run_is_green_saying_what_happened() {
        let died = Arc::new(AtomicBool::new(true));
        let runs = Arc::new(AtomicUsize::new(0));
        let server = "sccache's daemon on /c/s.sock";
        let run_once = |left: u64| {
            let (died, runs) = (died.clone(), runs.clone());
            async move {
                let first = died.swap(false, Ordering::SeqCst);
                runs.fetch_add(1, Ordering::SeqCst);
                assert!(left > 0, "each run is handed the seconds it has left");
                let output = if first { LOST_DAEMON_OUTPUT.to_owned() } else { "test result: ok. 3 passed; 0 failed; 0 ignored; finished in 0.01s\n".to_owned() };
                let exit_code = if first { Some(101) } else { Some(0) };
                Ok(Measured { timed_out: false, exit_code, processes_stopped: Value::Null, output })
            }
        };
        let measuring = super::run_measuring(Instant::now(), 60, server, run_once).await.unwrap();
        assert_eq!(runs.load(Ordering::SeqCst), 2, "the measuring ran once more: losing the daemon is not a result of the code");
        assert_eq!(measuring.last.exit_code, Some(0));
        assert!(!died.load(Ordering::SeqCst));
        let said = measuring.lost_server.said().expect("the measuring remembers the lost daemon");
        assert!(said.contains("The build lost the shared build cache's daemon while it ran") && said.contains(server) && said.contains("The server looks like it shut down unexpectedly"), "{said}");
        assert!(measuring.last.output.contains("test result: ok. 3 passed"), "the second run's own output is the receipt's: {}", measuring.last.output);
        assert!(!measuring.lost_server.red_receipt(crate::gate::parse_reds(&measuring.last.output), "tail", &measuring.last.output).0.iter().any(|r| r.name == "<unparsed>"));
    }

    #[tokio::test]
    async fn a_measuring_whose_build_loses_the_cache_daemon_on_every_run_is_run_once_more_only_once_and_its_reds_name_the_daemon() {
        let runs = Arc::new(AtomicUsize::new(0));
        let run_once = |_left: u64| {
            let runs = runs.clone();
            async move {
                runs.fetch_add(1, Ordering::SeqCst);
                Ok(Measured { timed_out: false, exit_code: Some(101), processes_stopped: Value::Null, output: LOST_DAEMON_OUTPUT.to_owned() })
            }
        };
        let measuring = super::run_measuring(Instant::now(), 60, "sccache's daemon on /c/s.sock", run_once).await.unwrap();
        assert_eq!(runs.load(Ordering::SeqCst), 2, "once more, and once more only");
        let output = &measuring.last.output;
        let (reds, detail) = measuring.lost_server.red_receipt(crate::gate::parse_reds(output), "tail", output);
        assert_eq!(reds, vec![crate::gate::Red { name: crate::gate::LOST_SERVER_RED.into(), class: "real".into() }], "never <unparsed>: {reds:?}");
        assert_eq!(detail.matches("could not compile `serde_core` (lib)").count(), 2, "both runs' own lines, once each: {detail}");
        assert!(detail.contains("the command was run once more") && !detail.contains("its budget was spent, so it could not be run again"), "the rerun happened and the budget was not spent: {detail}");
    }

    #[tokio::test]
    async fn a_measuring_whose_budget_is_spent_when_the_daemon_is_lost_is_not_run_again_and_its_receipt_still_names_the_daemon() {
        let runs = Arc::new(AtomicUsize::new(0));
        let run_once = |_left: u64| {
            let runs = runs.clone();
            async move {
                runs.fetch_add(1, Ordering::SeqCst);
                Ok(Measured { timed_out: false, exit_code: Some(101), processes_stopped: Value::Null, output: LOST_DAEMON_OUTPUT.to_owned() })
            }
        };
        let measuring = super::run_measuring(Instant::now() - Duration::from_secs(60), 60, "sccache's daemon on /c/s.sock", run_once).await.unwrap();
        assert_eq!(runs.load(Ordering::SeqCst), 1, "no budget, no second run");
        let (reds, detail) = measuring.lost_server.red_receipt(crate::gate::parse_reds(&measuring.last.output), "tail", &measuring.last.output);
        assert_eq!(reds, vec![crate::gate::Red { name: crate::gate::LOST_SERVER_RED.into(), class: "real".into() }], "even with no rerun the red names the daemon, never <unparsed>: {reds:?}");
        assert!(detail.contains("The server looks like it shut down unexpectedly") && detail.contains("its budget was spent, so it could not be run again") && !detail.contains("the command was run once more"), "{detail}");
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn under_sandbox_exec_a_measuring_whose_build_loses_the_cache_daemon_is_run_once_more_and_its_green_receipt_names_the_daemon() {
        if !available() {
            eprintln!("note: sandbox-exec is not available here; the host run was not exercised");
            return;
        }
        let d = scratch("measuring-lost-server");
        let rt = runtime(&d);
        let env = environment(&rt.state_dir, None);
        let died = d.join("wt/daemon-gone");
        std::fs::write(&died, b"").unwrap();
        let suite = format!("if [ -e '{died}' ]; then rm -f '{died}'; {LOST_DAEMON_LINES}; fi; echo 'test result: ok. 3 passed; 0 failed; 0 ignored; finished in 0.01s'; exit 0", died = died.display());
        let runs = Arc::new(AtomicUsize::new(0));
        let server = "sccache's daemon on /c/s.sock";
        let run_once = |left: u64| {
            let (d, rt, env, suite, runs) = (d.clone(), rt.clone(), env.clone(), suite.clone(), runs.clone());
            async move {
                runs.fetch_add(1, Ordering::SeqCst);
                let outcome = run_host(host_run(&d, &suite, left), &rt, &env).await?;
                Ok(Measured { timed_out: outcome.timed_out, exit_code: outcome.exit_code, processes_stopped: outcome.processes_stopped, output: output_of(&d) })
            }
        };
        let measuring = super::run_measuring(Instant::now(), 60, server, run_once).await.unwrap();
        assert_eq!(runs.load(Ordering::SeqCst), 2, "the measuring ran its command twice: the daemon was lost under the first run, which is not a result of the code");
        assert!(!died.exists(), "the suite ran twice");
        let last = &measuring.last;
        assert_eq!((last.exit_code, last.timed_out), (Some(0), false), "the second run reached the suite's tests: {}", last.output);
        assert!(measuring.lost_server.said().is_some(), "the measuring remembers that the daemon was lost under its first run");
        let (reds, detail) = measuring.lost_server.red_receipt(crate::gate::parse_reds(&last.output), &crate::gate::tail(&last.output, crate::gate::DETAIL_LINES), &last.output);
        let detail = if reds.is_empty() { format!("{}\n\n{}", crate::gate::tail(&last.output, crate::gate::DETAIL_LINES), measuring.lost_server.said().unwrap_or_default()) } else { detail };
        assert!(reds.is_empty(), "a green second run is green: {reds:?}");
        assert!(detail.contains("test result: ok. 3 passed"), "{detail}");
        assert!(detail.contains("The build lost the shared build cache's daemon") && detail.contains(server), "the receipt says what happened to the first run and names the daemon: {detail}");
        assert!(detail.contains("The server looks like it shut down unexpectedly") && detail.contains("could not compile `serde_core` (lib)"), "and carries the tail of its own log: {detail}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn under_sandbox_exec_a_measuring_that_loses_the_cache_daemon_on_every_run_is_run_once_more_and_its_red_receipt_names_the_daemon() {
        if !available() {
            eprintln!("note: sandbox-exec is not available here; the host run was not exercised");
            return;
        }
        let d = scratch("measuring-lost-server-twice");
        let rt = runtime(&d);
        let env = environment(&rt.state_dir, None);
        let suite = format!("{LOST_DAEMON_LINES}");
        let runs = Arc::new(AtomicUsize::new(0));
        let run_once = |left: u64| {
            let (d, rt, env, suite, runs) = (d.clone(), rt.clone(), env.clone(), suite.clone(), runs.clone());
            async move {
                runs.fetch_add(1, Ordering::SeqCst);
                let outcome = run_host(host_run(&d, &suite, left), &rt, &env).await?;
                Ok(Measured { timed_out: outcome.timed_out, exit_code: outcome.exit_code, processes_stopped: outcome.processes_stopped, output: output_of(&d) })
            }
        };
        let measuring = super::run_measuring(Instant::now(), 60, "sccache's daemon on /c/s.sock", run_once).await.unwrap();
        assert_eq!(runs.load(Ordering::SeqCst), 2, "run once more, and once more only");
        let last = &measuring.last;
        assert_eq!(last.exit_code, Some(101));
        let output = crate::gate::keep_tail_bytes(&last.output, crate::gate::OUTPUT_TAIL_BYTES);
        let (reds, detail) = measuring.lost_server.red_receipt(crate::gate::parse_reds(&output), &crate::gate::tail(&output, crate::gate::DETAIL_LINES), &output);
        assert_eq!(reds, vec![crate::gate::Red { name: crate::gate::LOST_SERVER_RED.into(), class: "real".into() }], "a red after the second run names the daemon, never <unparsed>: {reds:?}");
        assert!(!detail.contains("<unparsed>"), "{detail}");
        assert_eq!(detail.matches("could not compile `serde_core` (lib)").count(), 2, "both runs' own lines are carried, once each: {detail}");
        let _ = std::fs::remove_dir_all(&d);
    }

    fn output_of(d: &Path) -> String {
        let mut out = std::fs::read_to_string(d.join("run/verify_tests.stdout.log")).unwrap_or_default();
        let err = std::fs::read_to_string(d.join("run/verify_tests.stderr.log")).unwrap_or_default();
        if !err.is_empty() {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(&err);
        }
        out
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_command_that_outlives_its_budget_is_killed_with_its_process_group() {
        if !available() {
            eprintln!("note: sandbox-exec is not available here; the host run was not exercised");
            return;
        }
        let d = scratch("timeout");
        let rt = runtime(&d);
        let env = environment(&rt.state_dir, None);
        // The command may write in its worktree and in its state directory, and nowhere else:
        // `run/` itself is not a root, so the marker belongs in the worktree.
        let marker = d.join("wt/child.pid");
        let run = host_run(&d, &format!("sleep 30 & echo $! > '{}'; wait", marker.display()), 1);
        let started = std::time::Instant::now();
        let outcome = run_host(run, &rt, &env).await.unwrap();
        assert!(outcome.timed_out && outcome.exit_code.is_none(), "{outcome:?}");
        assert!(started.elapsed() < Duration::from_secs(20), "{:?}", started.elapsed());
        let pid: u32 = std::fs::read_to_string(&marker).unwrap().trim().parse().unwrap();
        for _ in 0..50 {
            if !crate::cli::procs::alive(pid) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(!crate::cli::procs::alive(pid), "the command's children die with it");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(target_os = "macos")]
    async fn run_host(run: HostRun, rt: &SandboxRuntime, env: &[(String, String)]) -> anyhow::Result<HostOutcome> {
        super::run(run, rt, env, || async { true }, std::future::pending::<()>()).await
    }

    const STUB_CARGO: &str = "#!/bin/sh\nif [ \"$1\" = metadata ]; then [ ! -f NOT_A_ROOT ] || exit 101; echo \"{\\\"workspace_root\\\":\\\"$PWD\\\"}\"; exit 0; fi\necho \"$(pwd) $*\" >> '$FETCH_RECORD'\necho '   Updating crates.io index'\necho ' Downloading crates ...' >&2\necho '  Downloaded rpi-durable v1.4.0' >&2\n[ ! -f STOP ] || sleep 30\nexit ${STATUS:-0}\n";

    async fn fetch_scratch(tag: &str, body: &str) -> (PathBuf, Vec<(String, String)>) {
        let d = scratch(tag);
        let (record, stub) = (d.join("record"), d.join("stub"));
        std::fs::create_dir_all(&stub).unwrap();
        std::fs::write(&stub.join("cargo"), body.replace("$FETCH_RECORD", &record.display().to_string())).unwrap();
        let mut permissions = std::fs::metadata(&stub.join("cargo")).unwrap().permissions();
        use std::os::unix::fs::PermissionsExt as _;
        permissions.set_mode(0o755);
        std::fs::set_permissions(&stub.join("cargo"), permissions).unwrap();
        let person = d.join("person");
        let serve_env: HashMap<String, String> = [
            ("PATH".to_owned(), format!("{}:/usr/bin:/bin", stub.display())),
            ("HOME".to_owned(), person.display().to_string()),
            ("CARGO_HOME".to_owned(), person.join(".cargo").display().to_string()),
            ("RUSTUP_HOME".to_owned(), person.join(".rustup").display().to_string()),
        ]
        .into();
        let state = d.join("run/state/verify-fetch");
        std::fs::create_dir_all(&state).unwrap();
        let mut env = super::environment_in(&serve_env, &state, None);
        env.push(("FETCH_RECORD".into(), record.display().to_string()));
        let mut warm = tokio::process::Command::new(super::SHELL);
        warm.args(["-c", &format!("exec {}", super::METADATA_COMMAND)]).current_dir(&stub).env_clear().envs(env.iter().cloned()).stdin(std::process::Stdio::null()).kill_on_drop(true);
        let warm = match tokio::time::timeout(Duration::from_secs(120), warm.output()).await {
            Ok(Ok(out)) => out,
            Ok(Err(e)) => panic!("the stub cargo did not start: {e}"),
            Err(_) => panic!("the stub cargo's first run was not over after 120 s"),
        };
        assert!(warm.status.success() && String::from_utf8_lossy(&warm.stdout).contains("workspace_root"), "the stub's first run, which the host assesses before every later one is quick: {}{}", String::from_utf8_lossy(&warm.stdout), String::from_utf8_lossy(&warm.stderr));
        (d, env)
    }

    fn workspaces(d: &Path) -> (PathBuf, PathBuf) {
        let (root, ui) = (d.join("wt"), d.join("wt/ui"));
        for dir in [&root, &ui, &d.join("wt/target"), &d.join("wt/.hidden"), &d.join("wt/node_modules"), &d.join("wt/a/b/c/d"), &d.join("wt/a/b/c/d/e")] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("Cargo.toml"), "[workspace]\n").unwrap();
            std::fs::write(dir.join("Cargo.lock"), "version = 4\n").unwrap();
        }
        std::fs::create_dir_all(ui.join("src/member")).unwrap();
        std::fs::write(ui.join("src/member/Cargo.toml"), "[package]\n").unwrap();
        (root, ui)
    }

    #[tokio::test]
    async fn the_lockfile_directories_are_every_directory_with_its_own_lock_up_to_four_below_the_root_and_nothing_built_vendored_or_hidden() {
        let d = scratch("lockfile-dirs");
        let (root, ui) = workspaces(&d);
        let deep = d.join("wt/a/b/c/d");
        assert_eq!(super::lockfile_dirs(&root), vec![root.clone(), ui, deep.clone()], "the root comes first, then every directory up to four below it that holds its own Cargo.lock, in breadth-first order; target, node_modules, a hidden directory and a deeper one are left alone");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn a_fetch_runs_cargo_fetch_locked_in_every_lockfile_directory_and_reads_what_it_downloaded() {
        let (d, env) = fetch_scratch("fetch-ok", STUB_CARGO).await;
        let (root, ui) = workspaces(&d);
        let log = d.join("run/verify_tests.fetch.log");
        let fetched = super::fetch_locked(&super::lockfile_dirs(&root), &log, "verify:tests:fetch", Duration::from_secs(60), super::PROBES, &env, || async { true }, std::future::pending::<()>()).await.unwrap();
        assert!(fetched.ok(), "{:?}", fetched);
        assert_eq!(fetched.dirs, vec![root.clone(), ui.clone(), d.join("wt/a/b/c/d")]);
        assert_eq!(fetched.exits, vec![Some(0), Some(0), Some(0)]);
        assert_eq!(fetched.downloaded, vec!["rpi-durable v1.4.0".to_owned()], "a crate cargo reports downloaded once is named once");
        let record: Vec<String> = std::fs::read_to_string(d.join("record")).unwrap().lines().map(str::to_owned).collect();
        assert_eq!(fetched.not_workspace_roots, Vec::<PathBuf>::new());
        assert_eq!(fetched.undecided, Vec::<PathBuf>::new(), "every directory was answered about");
        assert_eq!(record, fetched.dirs.iter().map(|dir| format!("{} fetch --locked", dir.display())).collect::<Vec<_>>(), "the command is cargo fetch --locked, run in each directory");
        let text = std::fs::read_to_string(&log).unwrap();
        for expected in ["== `cargo fetch --locked` in ".to_owned() + &root.display().to_string() + " ==", "   Updating crates.io index".to_owned(), " Downloading crates ...".to_owned(), "  Downloaded rpi-durable v1.4.0".to_owned()] {
            assert!(text.contains(&expected), "the log holds the command's own lines: {text}");
        }
        assert_eq!(text.matches("== `cargo fetch --locked`").count(), 3, "one block per directory");
        assert_eq!(fetched.text, text, "the receipt carries the whole log");
        assert!(!d.join("run/verify_tests.fetch.stdout.log").exists() && !d.join("run/verify_tests.fetch.stderr.log").exists(), "the per-run files are folded into the one log");
        assert!(fetched.tail.contains("Downloaded rpi-durable v1.4.0") && fetched.failures().is_empty(), "nothing failed, so the last lines are the log's: {}", fetched.tail);
        let said = fetched.said();
        assert!(said.starts_with("Before the command ran, `cargo fetch --locked` ran on the host, outside the sandbox, in ") && said.contains(&root.display().to_string()) && said.ends_with("it put 1 crate(s) there: rpi-durable v1.4.0."), "{said}");
        let json = fetched.json();
        assert_eq!(json["command"], "cargo fetch --locked");
        assert_eq!(json["exit_codes"], serde_json::json!([0, 0, 0]));
        assert_eq!(json["failed_dirs"], serde_json::json!([]));
        assert_eq!(json["not_workspace_roots"], serde_json::json!([]));
        assert_eq!(json["undecided"], serde_json::json!([]));
        assert_eq!(json["downloaded"], serde_json::json!(["rpi-durable v1.4.0"]));
        assert_eq!(json["log"], serde_json::json!(log));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn a_directory_cargo_does_not_take_for_a_workspace_root_is_not_fetched_and_is_named_on_the_receipt() {
        let (d, env) = fetch_scratch("fetch-not-a-root", STUB_CARGO).await;
        let (root, _ui) = workspaces(&d);
        std::fs::write(d.join("wt/a/b/c/d/NOT_A_ROOT"), "").unwrap();
        std::fs::write(d.join("wt/ui/NOT_A_ROOT"), "").unwrap();
        let log = d.join("run/verify_tests.fetch.log");
        let fetched = super::fetch_locked(&super::lockfile_dirs(&root), &log, "verify:tests:fetch", Duration::from_secs(60), super::PROBES, &env, || async { true }, std::future::pending::<()>()).await.unwrap();
        assert!(fetched.ok(), "{}", fetched.said());
        assert_eq!(fetched.dirs, vec![root.clone()], "only the directory cargo names as a workspace root is fetched");
        assert_eq!(fetched.not_workspace_roots, vec![d.join("wt/ui"), d.join("wt/a/b/c/d")], "the others are on the receipt");
        assert_eq!(fetched.exits, vec![Some(0)]);
        let record = std::fs::read_to_string(d.join("record")).unwrap();
        assert_eq!(record.lines().count(), 1, "{record}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn a_fetch_that_fails_in_one_directory_goes_on_to_the_next_and_says_what_cargo_said() {
        let (d, env) = fetch_scratch("fetch-fails", &STUB_CARGO.replace("exit ${STATUS:-0}", "if [ -f STOP ]; then echo 'error: failed to download from `https://static.crates.io/crates/rpi-durable/1.4.0/download`' >&2; exit 101; fi\nexit 0")).await;
        let (root, _ui) = workspaces(&d);
        std::fs::write(root.join("STOP"), "").unwrap();
        let log = d.join("run/verify_tests.fetch.log");
        let fetched = super::fetch_locked(&super::lockfile_dirs(&root), &log, "verify:tests:fetch", Duration::from_secs(60), super::PROBES, &env, || async { true }, std::future::pending::<()>()).await.unwrap();
        assert!(!fetched.ok());
        assert_eq!(fetched.exits, vec![Some(101), Some(0), Some(0)], "a failure in one directory does not keep the others from being fetched");
        assert_eq!(fetched.failures(), vec![(root.as_path(), Some(101))]);
        assert_eq!(crate::gate::missing_crate(&fetched.text), Some("rpi-durable v1.4.0".to_owned()), "the log names the crate");
        let said = fetched.said();
        assert!(said.contains(&format!("`cargo fetch --locked` ended with exit status 101 in {}", root.display())), "{said}");
        assert_eq!(said.matches("exit status").count(), 1, "only the failing directory is named: {said}");
        assert!(said.ends_with("error: failed to download from `https://static.crates.io/crates/rpi-durable/1.4.0/download`"), "the lines said are the failing directory's own, though two more were fetched after it: {said}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn a_fetch_past_its_budget_is_stopped_and_says_so() {
        let (d, env) = fetch_scratch("fetch-timeout", STUB_CARGO).await;
        let root = d.join("wt");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();
        std::fs::write(root.join("Cargo.lock"), "version = 4\n").unwrap();
        std::fs::write(root.join("STOP"), "").unwrap();
        let log = d.join("run/verify_tests.fetch.log");
        let started = std::time::Instant::now();
        let fetched = super::fetch_locked(&[root.clone()], &log, "verify:tests:fetch", Duration::from_secs(1), super::PROBES, &env, || async { true }, std::future::pending::<()>()).await.unwrap();
        assert!(fetched.timed_out && !fetched.ok() && fetched.exits.is_empty(), "{fetched:?}");
        assert!(started.elapsed() < Duration::from_secs(25), "the stub sleeps 30 s: it was killed, and the sweep after it is bounded: {:?}", started.elapsed());
        assert!(fetched.said().contains("it was stopped after using its whole budget of"), "{}", fetched.said());
        let _ = std::fs::remove_dir_all(&d);
    }

    const SLOW_PROBE: &str = "[ ! -f NOT_A_ROOT ] || exit 101; ";
    const SLOW_PROBE_WITH: &str = "[ ! -f NOT_A_ROOT ] || exit 101; [ ! -f SLOW ] || { sleep 30 & echo $! > SLEEP_PID; wait; }; ";

    fn sleep_state(pid: u32) -> &'static str {
        let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
        if r == 0 {
            "alive"
        } else if std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) {
            "not ours to signal"
        } else {
            "gone"
        }
    }

    async fn wait_for_the_sleep_to_go(pid: u32) -> &'static str {
        for _ in 0..50 {
            let state = sleep_state(pid);
            if state != "alive" {
                return state;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        sleep_state(pid)
    }

    async fn the_sleep_died_with_its_group(pid: u32, what: &str) {
        match wait_for_the_sleep_to_go(pid).await {
            "gone" => {}
            "not ours to signal" => eprintln!("note: this sandbox does not let a process signal its children; whether the probe's sleep died with its group was not checked"),
            _ => panic!("the probe's own sleep outlived its process group's kill: {what}"),
        }
    }

    #[tokio::test]
    async fn a_probe_that_runs_out_of_its_budget_leaves_its_directory_unanswered_kills_what_it_started_and_goes_on_to_the_next() {
        let (d, env) = fetch_scratch("probe-unanswered", &STUB_CARGO.replace(SLOW_PROBE, SLOW_PROBE_WITH)).await;
        let (root, ui) = workspaces(&d);
        std::fs::write(root.join("SLOW"), "").unwrap();
        std::fs::write(ui.join("NOT_A_ROOT"), "").unwrap();
        let dirs = super::lockfile_dirs(&root);
        let started = std::time::Instant::now();
        let asked = super::workspace_roots(&dirs, &env, Probes { each: Duration::from_secs(1), total: Duration::from_secs(10) }).await;
        assert_eq!(asked, vec![Asked::Unanswered, Asked::NotRoot, Asked::Root], "one that does not answer in time is neither taken for a workspace root nor for a stranded package; the rest are still asked");
        assert!(started.elapsed() < Duration::from_secs(20), "the sleeping probe (30 s) was stopped at its 1 s budget and the wait after its kill is bounded: {:?}", started.elapsed());
        let pid: u32 = std::fs::read_to_string(root.join("SLEEP_PID")).unwrap().trim().parse().unwrap();
        the_sleep_died_with_its_group(pid, "asking").await;
        assert!(!std::fs::read_to_string(d.join("record")).unwrap_or_default().contains("fetch"), "asking is not fetching");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn a_directory_the_probe_cannot_answer_about_in_time_is_fetched_anyway_and_the_receipt_names_it() {
        let (d, env) = fetch_scratch("fetch-unanswered", &STUB_CARGO.replace(SLOW_PROBE, SLOW_PROBE_WITH)).await;
        let (root, ui) = workspaces(&d);
        let deep = d.join("wt/a/b/c/d");
        std::fs::write(root.join("SLOW"), "").unwrap();
        std::fs::write(ui.join("NOT_A_ROOT"), "").unwrap();
        let log = d.join("run/verify_tests.fetch.log");
        let fetched = super::fetch_locked(&super::lockfile_dirs(&root), &log, "verify:tests:fetch", Duration::from_secs(60), Probes { each: Duration::from_secs(1), total: Duration::from_secs(10) }, &env, || async { true }, std::future::pending::<()>()).await.unwrap();
        assert!(fetched.ok(), "{}", fetched.said());
        assert_eq!(fetched.dirs, vec![root.clone(), deep.clone()], "the directory the probe could not answer about is fetched, in its place; the one cargo refused is not");
        assert_eq!(fetched.exits, vec![Some(0), Some(0)]);
        assert_eq!(fetched.undecided, vec![root.clone()], "the receipt names what cargo did not say in time");
        assert_eq!(fetched.not_workspace_roots, vec![ui.clone()], "and still what cargo refused");
        let json = fetched.json();
        assert_eq!(json["undecided"], serde_json::json!([root.display().to_string()]));
        assert_eq!(json["not_workspace_roots"], serde_json::json!([ui.display().to_string()]));
        let said = fetched.said();
        assert!(said.contains(&format!("; cargo could not say in time whether {} is a workspace root, so each was fetched too; ", root.display())) && said.ends_with("it put 1 crate(s) there: rpi-durable v1.4.0."), "{said}");
        let pid: u32 = std::fs::read_to_string(root.join("SLEEP_PID")).unwrap().trim().parse().unwrap();
        the_sleep_died_with_its_group(pid, "before anything was fetched there").await;
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn a_real_cargo_fetch_puts_a_locked_crate_into_a_cargo_home_a_sandbox_may_only_read() {
        let Ok(person) = std::env::var("SANDBAR_TEST_CARGO_PERSON") else {
            eprintln!("note: SANDBAR_TEST_CARGO_PERSON is not set; the real cargo was not fetched with (it needs a scratch home and the network)");
            return;
        };
        let person = PathBuf::from(person);
        let _ = std::fs::remove_dir_all(&person);
        std::fs::create_dir_all(&person).unwrap();
        let d = scratch("fetch-real");
        let root = d.join("wt");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"exp\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nrpi-durable = \"1.4.0\"\n").unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
        let serve_env: HashMap<String, String> = [
            ("PATH".to_owned(), std::env::var("PATH").unwrap_or_default()),
            ("HOME".to_owned(), person.display().to_string()),
            ("CARGO_HOME".to_owned(), person.join(".cargo").display().to_string()),
        ]
        .into_iter()
        .chain(std::env::var("RUSTUP_HOME").ok().map(|v| ("RUSTUP_HOME".to_owned(), v)))
        .collect();
        let state = d.join("run/state/verify-fetch-real");
        std::fs::create_dir_all(&state).unwrap();
        let env = super::environment_in(&serve_env, &state, None);
        let cargo = |args: &[&str]| {
            let mut command = std::process::Command::new("cargo");
            command.args(args).current_dir(&root).env_clear().envs(env.iter().map(|(k, v)| (k, v.clone()))).output().expect("cargo starts")
        };
        let locked = cargo(&["generate-lockfile"]);
        assert!(locked.status.success(), "{}{}", String::from_utf8_lossy(&locked.stdout), String::from_utf8_lossy(&locked.stderr));
        let log = d.join("run/verify_tests.fetch.log");
        let fetched = super::fetch_locked(&[root.clone()], &log, "verify:tests:fetch-real", Duration::from_secs(300), super::PROBES, &env, || async { true }, std::future::pending::<()>()).await.unwrap();
        assert!(fetched.ok(), "{}", fetched.said());
        assert!(fetched.downloaded.iter().any(|c| c == "rpi-durable v1.4.0"), "{:?}", fetched.downloaded);
        let files = |under: &str| -> Vec<PathBuf> {
            std::fs::read_dir(person.join(".cargo/registry").join(under)).map(|read| read.flatten().flat_map(|entry| std::fs::read_dir(entry.path()).map(|read| read.flatten().map(|entry| entry.path()).collect::<Vec<_>>()).unwrap_or_default()).collect()).unwrap_or_default()
        };
        assert!(files("cache").iter().any(|p| p.file_name().is_some_and(|f| f == "rpi-durable-1.4.0.crate")), "the crate is in the cargo registry cache: {:?}", files("cache"));
        assert!(files("src").iter().any(|p| p.file_name().is_some_and(|f| f == "rpi-durable-1.4.0")), "and unpacked in its sources: {:?}", files("src"));
        let registry = person.join(".cargo/registry");
        let _ = std::process::Command::new("chmod").args(["-R", "a-w", registry.to_str().unwrap()]).status();
        let read_only = cargo(&["build", "--locked"]);
        let _ = std::process::Command::new("chmod").args(["-R", "u+w", registry.to_str().unwrap()]).status();
        assert!(read_only.status.success(), "a build that may only read the registry succeeds once the fetch put the locked crates there:\n{}{}", String::from_utf8_lossy(&read_only.stdout), String::from_utf8_lossy(&read_only.stderr));
        let _ = std::fs::remove_dir_all(&person);
        let _ = std::fs::remove_dir_all(&d);
    }
}
