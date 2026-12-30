use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sandbar_agent::sweep::{SweepGuard, TurnSweep};
use tokio_util::sync::CancellationToken;

use crate::build_cache::BuildCache;
use crate::gate::{DETAIL_LINES, OUTPUT_TAIL_BYTES, keep_tail_bytes, tail};

pub const HOST_COMMAND_STOPPED_WHY: &str = "the activity that ran it was cancelled or timed out";
pub const SUITE_LOG_VAR: &str = "SANDBAR_SUITE_LOG";
pub const LOG_TAIL_HEAD: &str = "The suite's own log, last lines:";
const SHELL_SIGNAL_BASE: i32 = 128;
const LAST_SIGNAL: i32 = 31;
static RUNS: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stopped {
    pub command: String,
    pub how: String,
    pub signal: i32,
    pub started_at: String,
    pub stopped_at: String,
    pub ran_s: f64,
    pub log: Option<String>,
    pub log_tail: String,
    pub sweep: String,
}

impl std::error::Error for Stopped {}

impl fmt::Display for Stopped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.signal == 0 {
            return write!(f, "`{}` was not run: {} (waited {} s); no test result was read", self.command, self.how, self.ran_s);
        }
        write!(f, "`{}` was stopped from outside while it ran: {} at {}, {} s after it started at {}; no test result was read{}", self.command, self.how, self.stopped_at, self.ran_s, self.started_at, self.sweep)?;
        match &self.log {
            Some(log) => write!(f, ". Its own log is kept at {log}; its last lines:\n{}", self.log_tail),
            None => write!(f, ". It left no log of its own"),
        }
    }
}

impl Stopped {
    pub fn new(command: &str, how: String, signal: i32, started_at: String, ran_for: Duration, log: Option<String>, log_tail: String, sweep: String) -> Self {
        Self {
            command: command.to_owned(),
            how,
            signal,
            started_at,
            stopped_at: now_text(),
            ran_s: (ran_for.as_secs_f64() * 10.0).round() / 10.0,
            log,
            log_tail,
            sweep,
        }
    }
}

pub fn now_text() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

pub fn signal_name(signal: i32) -> String {
    let names = [
        ("SIGHUP", libc::SIGHUP),
        ("SIGINT", libc::SIGINT),
        ("SIGQUIT", libc::SIGQUIT),
        ("SIGILL", libc::SIGILL),
        ("SIGTRAP", libc::SIGTRAP),
        ("SIGABRT", libc::SIGABRT),
        ("SIGFPE", libc::SIGFPE),
        ("SIGKILL", libc::SIGKILL),
        ("SIGBUS", libc::SIGBUS),
        ("SIGSEGV", libc::SIGSEGV),
        ("SIGPIPE", libc::SIGPIPE),
        ("SIGALRM", libc::SIGALRM),
        ("SIGTERM", libc::SIGTERM),
        ("SIGUSR1", libc::SIGUSR1),
        ("SIGUSR2", libc::SIGUSR2),
        ("SIGXCPU", libc::SIGXCPU),
        ("SIGXFSZ", libc::SIGXFSZ),
        ("SIGVTALRM", libc::SIGVTALRM),
        ("SIGPROF", libc::SIGPROF),
    ];
    names.iter().find(|(_, number)| *number == signal as libc::c_int).map(|(name, _)| (*name).to_owned()).unwrap_or_else(|| format!("signal {signal}"))
}

pub fn killed_by(signal: i32) -> String {
    format!("killed by signal {signal} ({})", signal_name(signal))
}

pub fn shell_signal(code: i32) -> Option<i32> {
    code.checked_sub(SHELL_SIGNAL_BASE).filter(|signal| (1..=LAST_SIGNAL).contains(signal))
}

fn stopped_how(status: &std::process::ExitStatus) -> Option<(String, i32)> {
    use std::os::unix::process::ExitStatusExt as _;
    match (status.signal(), status.code().and_then(|code| shell_signal(code).map(|signal| (code, signal)))) {
        (Some(signal), _) => Some((killed_by(signal), signal)),
        (None, Some((code, signal))) => Some((format!("ended with the exit status {code}, the one a shell gives a command {}", killed_by(signal)), signal)),
        (None, None) => None,
    }
}

fn log_tail(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let tail = tail(&keep_tail_bytes(&text, OUTPUT_TAIL_BYTES), DETAIL_LINES);
    (!tail.is_empty()).then_some(tail)
}

fn quoted(log_tail: &Option<String>) -> String {
    match log_tail {
        Some(log_tail) => format!("\n{LOG_TAIL_HEAD}\n{log_tail}"),
        None => String::new(),
    }
}

fn sweep_sentence(sweep: &Value) -> String {
    sandbar_agent::sweep::sentence(sweep)
}

struct Running {
    command: String,
    child: std::process::Child,
    log: PathBuf,
    suite_log: PathBuf,
    started: Instant,
    started_at: String,
    sweep: TurnSweep,
    _sweep: SweepGuard,
}

pub fn host_command(dir: &Path, command: &str, timeout: Duration, stop: &CancellationToken, cache: Option<&BuildCache>) -> anyhow::Result<(bool, String, Value)> {
    wait_host_command(start_host_command(dir, command, stop, cache)?, timeout, stop)
}

fn start_host_command(dir: &Path, command: &str, stop: &CancellationToken, cache: Option<&BuildCache>) -> anyhow::Result<Running> {
    let stamp = format!("{}-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0), RUNS.fetch_add(1, Ordering::Relaxed));
    let log = std::env::temp_dir().join(format!("sandbar-host-command-{}-{stamp}.log", std::process::id()));
    let suite_log = std::env::temp_dir().join(format!("sandbar-host-suite-{}-{stamp}.log", std::process::id()));
    if stop.is_cancelled() {
        bail!("`{command}` was not started: {HOST_COMMAND_STOPPED_WHY}");
    }
    let sweep = TurnSweep::new(&format!("builtin-host-command-{stamp}"));
    sweep.dir(dir.to_path_buf());
    let _sweep = sweep.guard();
    let out = std::fs::File::create(&log).with_context(|| format!("cannot create {}", log.display()))?;
    let err = out.try_clone()?;
    use std::os::unix::process::CommandExt as _;
    let mut shell = std::process::Command::new("sh");
    shell.arg("-c").arg(command).current_dir(dir).env(sandbar_agent::sweep::TURN_VAR, sweep.turn()).env(SUITE_LOG_VAR, &suite_log);
    if let Some(path) = crate::toolchain::own_path_for_verification() {
        shell.env("PATH", path);
    }
    for name in ["RUSTC_WRAPPER", "SCCACHE_DIR", "SCCACHE_CACHE_SIZE", "SCCACHE_IDLE_TIMEOUT", "SCCACHE_SERVER_UDS", "SCCACHE_IGNORE_SERVER_IO_ERROR", "SCCACHE_BASEDIRS", "SCCACHE_SERVER_PORT", "SANDBAR_SCCACHE_BASEDIR", "SANDBAR_SCCACHE", "SANDBAR_NO_BUILD_CACHE", "CARGO_INCREMENTAL"] {
        shell.env_remove(name);
    }
    if let Some(cache) = cache {
        if cache.wrapped() {
            shell.env("SANDBAR_SCCACHE_DIR", &cache.dir);
            for (name, value) in cache.env() {
                shell.env(name, value);
            }
        } else {
            shell.env("SANDBAR_NO_BUILD_CACHE", "1");
            shell.env("SANDBAR_SCCACHE_DIR", &cache.dir);
        }
    }
    let started = Instant::now();
    let started_at = now_text();
    let child = shell
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::from(out))
        .stderr(std::process::Stdio::from(err))
        .process_group(0)
        .spawn()
        .with_context(|| format!("cannot run `{command}` in {}", dir.display()))?;
    sweep.started(child.id());
    Ok(Running { command: command.to_owned(), child, log, suite_log, started, started_at, sweep, _sweep })
}

fn wait_host_command(running: Running, timeout: Duration, stop: &CancellationToken) -> anyhow::Result<(bool, String, Value)> {
    let Running { command, mut child, log, suite_log, started, started_at, sweep, _sweep } = running;
    let pid = child.id();
    let deadline = started + timeout;
    loop {
        match child.try_wait()? {
            Some(status) => {
                sweep.ended(pid);
                let output = std::fs::read_to_string(&log).unwrap_or_default();
                let _ = std::fs::remove_file(&log);
                let left = sweep.stopped();
                if let Some((how, signal)) = stopped_how(&status) {
                    let kept = suite_log.is_file().then(|| suite_log.display().to_string());
                    let log_tail = log_tail(&suite_log);
                    return Err(anyhow::Error::new(Stopped::new(&command, how, signal, started_at, started.elapsed(), kept, log_tail.unwrap_or_default(), sweep_sentence(&left))));
                }
                let output = if status.success() { output } else { with_log_tail(output, &suite_log) };
                let _ = std::fs::remove_file(&suite_log);
                return Ok((status.success(), output, left));
            }
            None if stop.is_cancelled() => {
                let output = end_host_command(&mut child, &log);
                let log_tail = log_tail(&suite_log);
                let _ = std::fs::remove_file(&suite_log);
                bail!("`{command}` was stopped, {HOST_COMMAND_STOPPED_WHY}; last output:\n{}{}{}", tail(&output, DETAIL_LINES), sweep_sentence(&sweep.stopped()), quoted(&log_tail));
            }
            None if Instant::now() >= deadline => {
                let output = end_host_command(&mut child, &log);
                let log_tail = log_tail(&suite_log);
                let _ = std::fs::remove_file(&suite_log);
                return Err(timed_out(&command, timeout, &output, &sweep.stopped(), log_tail));
            }
            None => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

fn timed_out(command: &str, timeout: Duration, output: &str, sweep: &Value, log_tail: Option<String>) -> anyhow::Error {
    anyhow::anyhow!("`{command}` timed out after {} s\n{}{}{}", timeout.as_secs(), tail(output, DETAIL_LINES), sweep_sentence(sweep), quoted(&log_tail))
}

fn with_log_tail(output: String, suite_log: &Path) -> String {
    let Some(log_tail) = log_tail(suite_log) else { return output };
    if output.contains(&log_tail) {
        return output;
    }
    format!("{}\n{LOG_TAIL_HEAD}\n{log_tail}", output.trim_end())
}

fn end_host_command(child: &mut std::process::Child, log: &Path) -> String {
    kill_process_group(child.id());
    let gone_by = Instant::now() + Duration::from_secs(5);
    while child.try_wait().ok().flatten().is_none() && Instant::now() < gone_by {
        std::thread::sleep(Duration::from_millis(100));
    }
    let output = std::fs::read_to_string(log).unwrap_or_default();
    let _ = std::fs::remove_file(log);
    output
}

pub fn kill_process_group(pid: u32) {
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGKILL);
        libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
    }
}

#[cfg(test)]
mod tests;
