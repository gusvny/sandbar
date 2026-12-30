//! Processes `up` starts and `down` stops: detached children with a record file each,
//! and the questions "is it alive?", "who holds this port?", "is the port free yet?".
#![allow(unreachable_pub)]
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use serde_json::{Value, json};

// The pid check moved with the transcript-lock helpers (a lock whose owner is gone is taken
// over); it lives in `sandbar_agent::procs` and is re-exported here for the CLI.
pub use sandbar_agent::procs::alive;

/// The pid listening on a TCP port, if any.
pub fn listener_on(port: u16) -> Option<(u32, String)> {
    let out = std::process::Command::new("lsof").args(["-nP", &format!("-iTCP:{port}"), "-sTCP:LISTEN", "-Fpc"]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut pid: Option<u32> = None;
    for line in text.lines() {
        if let Some(p) = line.strip_prefix("p") {
            pid = p.parse().ok();
        } else if let Some(c) = line.strip_prefix("c") {
            if let Some(p) = pid {
                return Some((p, c.to_owned()));
            }
        }
    }
    None
}

pub fn port_open(port: u16) -> bool {
    std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
}

/// Wait until `port` is open (or closed); false on timeout.
pub fn wait_port(port: u16, open: bool, timeout: Duration) -> bool {
    let t0 = Instant::now();
    loop {
        if port_open(port) == open {
            return true;
        }
        if t0.elapsed() > timeout {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Stop a process: SIGTERM, up to `grace` to exit, then SIGKILL. False if it is still there.
pub fn stop(pid: u32, grace: Duration) -> bool {
    if !alive(pid) {
        return true;
    }
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGTERM);
    }
    let t0 = Instant::now();
    while alive(pid) {
        if t0.elapsed() > grace {
            unsafe {
                libc::kill(pid as libc::pid_t, libc::SIGKILL);
            }
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let t1 = Instant::now();
    while alive(pid) {
        if t1.elapsed() > Duration::from_secs(5) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    true
}

/// Start a program detached (own process group, stdin closed, output appended to `log`).
pub fn spawn_detached(mut cmd: std::process::Command, log: &Path, cwd: Option<&Path>) -> anyhow::Result<u32> {
    if let Some(p) = log.parent() {
        std::fs::create_dir_all(p)?;
    }
    let f = std::fs::OpenOptions::new().create(true).append(true).open(log).with_context(|| format!("cannot write {}", log.display()))?;
    let cmd_line = format!("{}", cmd.get_program().to_string_lossy());
    use std::os::unix::process::CommandExt as _;
    cmd.stdin(std::process::Stdio::null()).stdout(f.try_clone()?).stderr(f).process_group(0);
    if let Some(c) = cwd {
        cmd.current_dir(c);
    }
    let child = cmd.spawn().with_context(|| format!("cannot start {cmd_line}"))?;
    Ok(child.id())
}

/// The command lines `sandbar up` starts. A match only makes a process a candidate; its
/// environment still has to name one of our data directories.
fn is_sandbar_command(cmd: &str) -> bool {
    ["sandbar serve", "sandbar-gateway serve", "temporal server start-dev"].iter().any(|name| cmd.contains(name))
}

/// Does this environment text contain `SANDBAR_HOME=<home>`? This is the only sign that a
/// process belongs to this installation, never its program name.
fn env_has_home(env: &str, home: &Path) -> bool {
    let home = home.to_string_lossy();
    env_homes(env).iter().any(|found| found == home.as_ref())
}

fn env_homes(env: &str) -> Vec<String> {
    let mut homes: Vec<String> = Vec::new();
    let mut value: Option<String> = None;
    for token in env.split_ascii_whitespace() {
        if let Some(first) = token.strip_prefix("SANDBAR_HOME=") {
            homes.extend(value.replace(first.to_owned()));
        } else if value.is_some() && names_an_assignment(token) {
            homes.extend(value.take());
        } else if let Some(words) = value.as_mut() {
            words.push(' ');
            words.push_str(token);
        }
    }
    homes.extend(value);
    homes
}

fn names_an_assignment(token: &str) -> bool {
    token.split_once('=').is_some_and(|(name, _)| !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
}

/// Is `home` at or under `dir`? A component-wise check, so `/a/bc` is not under `/a/b`;
/// symlinked paths also match their real path when both still exist.
fn path_under(home: &Path, dir: &Path) -> bool {
    if home.starts_with(dir) {
        return true;
    }
    match (home.canonicalize(), dir.canonicalize()) {
        (Ok(h), Ok(d)) => h.starts_with(d),
        _ => false,
    }
}

/// Does this environment name a `SANDBAR_HOME` at or under `dir`? Used by the close/project
/// sweep: a scratch control plane an agent left behind names its own home inside the task's
/// run directory or worktree, not this installation's home.
pub fn env_has_home_under(env: &str, dir: &Path) -> Option<String> {
    env.split_whitespace()
        .filter_map(|w| w.strip_prefix("SANDBAR_HOME="))
        .find(|home| path_under(Path::new(home), dir))
        .map(str::to_owned)
}

/// One process on the machine: its parent and command line. `ps` is the normal source;
/// where it is unavailable (a sandboxed control plane, for one), `pgrep -lf .` still lists
/// the processes and the parent is read directly (`proc_pidinfo` on macOS, `/proc/<pid>/stat`
/// on Linux).
#[derive(Clone, Debug)]
struct Process {
    pid: u32,
    ppid: u32,
    command: String,
}

fn all_processes() -> Vec<Process> {
    if let Ok(out) = std::process::Command::new("ps").args(["-A", "-ww", "-o", "pid=,ppid=,command="]).output() {
        if out.status.success() && !out.stdout.is_empty() {
            let found: Vec<Process> = String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter_map(|line| {
                    let line = line.trim_start();
                    let pid_end = line.find(char::is_whitespace)?;
                    let pid = line[..pid_end].trim().parse::<u32>().ok()?;
                    let rest = line[pid_end..].trim_start();
                    let ppid_end = rest.find(char::is_whitespace)?;
                    let ppid = rest[..ppid_end].trim().parse::<u32>().ok()?;
                    Some(Process { pid, ppid, command: rest[ppid_end..].trim().to_owned() })
                })
                .collect();
            if !found.is_empty() {
                return found;
            }
        }
    }
    let Ok(out) = std::process::Command::new("pgrep").arg("-lf").arg(".").output() else { return Vec::new() };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let line = line.trim_start();
            let (p, command) = line.split_once(char::is_whitespace)?;
            let pid = p.trim().parse::<u32>().ok()?;
            Some(Process { pid, ppid: process_ppid(pid).unwrap_or(0), command: command.trim().to_owned() })
        })
        .collect()
}

/// The parent of a pid when `ps` could not name it.
#[cfg(target_os = "macos")]
fn process_ppid(pid: u32) -> Option<u32> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let n = unsafe { libc::proc_pidinfo(pid as libc::c_int, libc::PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), size) };
    (n == size).then(|| unsafe { info.assume_init() }.pbi_ppid)
}

#[cfg(target_os = "linux")]
fn process_ppid(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name is parenthesized and may itself contain spaces and parentheses; the
    // parent is the second field after its closing `)` (state comes first).
    let rest = stat.rsplit_once(')')?.1;
    rest.split_whitespace().nth(1)?.parse().ok()
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn process_ppid(_pid: u32) -> Option<u32> {
    None
}

/// A process's current working directory. macOS reads `PROC_PIDVNODEPATHINFO` with
/// `proc_pidinfo`; Linux reads `/proc/<pid>/cwd`. None when the system refuses it.
#[cfg(target_os = "macos")]
pub(crate) fn process_cwd(pid: u32) -> Option<std::path::PathBuf> {
    let mut info = std::mem::MaybeUninit::<libc::proc_vnodepathinfo>::zeroed();
    let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
    let n = unsafe { libc::proc_pidinfo(pid as libc::c_int, libc::PROC_PIDVNODEPATHINFO, 0, info.as_mut_ptr().cast(), size) };
    if n != size {
        return None;
    }
    let info = unsafe { info.assume_init() };
    let bytes = unsafe { std::slice::from_raw_parts(info.pvi_cdir.vip_path.as_ptr().cast::<u8>(), std::mem::size_of_val(&info.pvi_cdir.vip_path)) };
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    (end > 0).then(|| std::path::PathBuf::from(String::from_utf8_lossy(&bytes[..end]).into_owned()))
}

#[cfg(target_os = "linux")]
pub(crate) fn process_cwd(pid: u32) -> Option<std::path::PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn process_cwd(_pid: u32) -> Option<std::path::PathBuf> {
    None
}

/// A process's environment when `ps eww` cannot read it.
#[cfg(target_os = "linux")]
fn read_process_env(pid: u32) -> Option<String> {
    let bytes = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
    Some(String::from_utf8_lossy(&bytes).replace('\0', " "))
}

/// A process's command line and environment from `KERN_PROCARGS2` (macOS), for the same
/// sandboxed case: `int argc`, the executable path, argv, then the NUL-separated environment.
#[cfg(target_os = "macos")]
fn read_process_args_env(pid: u32) -> Option<(String, String)> {
    const CTL_KERN: libc::c_int = 1;
    const KERN_PROCARGS2: libc::c_int = 49;
    let mut mib = [CTL_KERN, KERN_PROCARGS2, pid as libc::c_int];
    let mut size: libc::size_t = 0;
    let r = unsafe { libc::sysctl(mib.as_mut_ptr(), mib.len() as libc::c_uint, std::ptr::null_mut(), &mut size, std::ptr::null_mut(), 0) };
    if r != 0 || size == 0 {
        return None;
    }
    let mut buf = vec![0u8; size];
    let r = unsafe { libc::sysctl(mib.as_mut_ptr(), mib.len() as libc::c_uint, buf.as_mut_ptr().cast(), &mut size, std::ptr::null_mut(), 0) };
    if r != 0 || size < 4 {
        return None;
    }
    buf.truncate(size);
    let argc = i32::from_ne_bytes(buf[0..4].try_into().ok()?) as usize;
    let mut i = 4;
    while i < buf.len() && buf[i] != 0 { i += 1; }
    while i < buf.len() && buf[i] == 0 { i += 1; }
    let args_start = i;
    let mut args: Vec<String> = Vec::new();
    for _ in 0..argc {
        let start = i;
        while i < buf.len() && buf[i] != 0 { i += 1; }
        if i > start {
            args.push(String::from_utf8_lossy(&buf[start..i]).into_owned());
        }
        i += 1;
    }
    let env = String::from_utf8_lossy(&buf[i.min(buf.len())..]).replace('\0', " ");
    let command = if args.is_empty() { String::from_utf8_lossy(&buf[args_start..i.min(buf.len())]).replace('\0', " ") } else { args.join(" ") };
    Some((command.trim().to_owned(), env))
}

#[cfg(target_os = "macos")]
fn read_process_env(pid: u32) -> Option<String> {
    read_process_args_env(pid).map(|(_, env)| env)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn read_process_env(_pid: u32) -> Option<String> {
    None
}

/// Does this environment name a path at or under `dir`? `SANDBAR_HOME` is the usual one (a
/// scratch control plane names its own home); the other assignments are checked too, because
/// a shell can drop `SANDBAR_HOME` but keep `PWD` (or a wrapper can hold a worktree path).
fn env_path_under(env: &str, dir: &Path) -> Option<String> {
    if let Some(home) = env_has_home_under(env, dir) {
        return Some(home);
    }
    for token in env.split_whitespace() {
        let Some((_, value)) = token.split_once('=') else { continue };
        let value = value.trim_matches(|c| matches!(c, '"' | '\'' | ',' | ';'));
        if !value.is_empty() && Path::new(value).is_absolute() && path_under(Path::new(value), dir) {
            return Some(value.to_owned());
        }
    }
    None
}

/// Does this command line contain a path at or under `dir`? The test binary under a
/// worktree's `target/` is the usual one. Separators such as `=` and quotes are stripped so
/// `--manifest-path=/task/...` and `"`/task/...`"` count too.
fn command_path_under(command: &str, dir: &Path) -> Option<String> {
    for raw in command.split(|c: char| c.is_whitespace() || matches!(c, '\'' | '"' | '=' | ',' | ';' | '(' | ')' | '[' | ']')) {
        let token = raw.trim_matches(|c| matches!(c, '"' | '\'' | ',' | ';'));
        if !token.is_empty() && Path::new(token).is_absolute() && path_under(Path::new(token), dir) {
            return Some(token.to_owned());
        }
    }
    None
}

/// One task's directories, and whether the task is still running. A closed task, or a task
/// whose row is gone (a removed run directory), is not running.
#[derive(Clone, Debug)]
pub struct TaskScope {
    pub task: String,
    pub dirs: Vec<std::path::PathBuf>,
    pub running: bool,
}

/// A process found under a task's directories and how the match was made.
#[derive(Clone, Debug)]
struct Belongs {
    task: String,
    path: std::path::PathBuf,
    via: &'static str,
    parent: Option<u32>,
}

#[derive(Clone, Debug)]
struct Owned {
    pid: u32,
    command: String,
    belongs: Belongs,
}

struct Facts {
    process: Process,
    cwd: Option<std::path::PathBuf>,
    env: String,
}

fn direct_belongs(facts: &Facts, dirs: &[(String, std::path::PathBuf)]) -> Option<Belongs> {
    for (task, dir) in dirs {
        if let Some(path) = env_path_under(&facts.env, dir) {
            return Some(Belongs { task: task.clone(), path: std::path::PathBuf::from(path), via: "environment", parent: None });
        }
        if let Some(cwd) = &facts.cwd {
            if path_under(cwd, dir) {
                return Some(Belongs { task: task.clone(), path: cwd.clone(), via: "cwd", parent: None });
            }
        }
        if let Some(path) = command_path_under(&facts.process.command, dir) {
            return Some(Belongs { task: task.clone(), path: std::path::PathBuf::from(path), via: "command", parent: None });
        }
    }
    None
}

/// Resolve a process to a task, walking its parents when it does not match directly. A
/// process whose parent is gone (`ppid` 1, or no row for it) has no chain to inherit: it is
/// matched only by its own environment, cwd or command line.
fn resolve(pid: u32, table: &HashMap<u32, Process>, dirs: &[(String, std::path::PathBuf)], facts: &HashMap<u32, Facts>) -> Option<Belongs> {
    let mut visited = Vec::new();
    let mut cur = pid;
    let mut match_at = pid;
    let result = loop {
        visited.push(cur);
        if let Some(f) = facts.get(&cur) {
            if let Some(found) = direct_belongs(f, dirs) {
                match_at = cur;
                break Some(found);
            }
        }
        let Some(process) = table.get(&cur) else { break None };
        let parent = process.ppid;
        if parent <= 1 || parent == cur || !table.contains_key(&parent) || visited.contains(&parent) {
            break None;
        }
        cur = parent;
    };
    result.map(|mut found| {
        if match_at != pid {
            found.via = "parent";
            found.parent = Some(match_at);
        }
        found
    })
}

fn protected_data_dirs(_scopes: &[TaskScope]) -> Vec<std::path::PathBuf> {
    let mut dirs = vec![crate::cli::paths::Paths::plain_home(), crate::cli::paths::Paths::dev_home(), crate::cli::paths::Paths::detect()];
    dirs.sort();
    dirs.dedup();
    dirs
}

fn is_protected(facts: &Facts, dirs: &[std::path::PathBuf]) -> bool {
    if let Some(cwd) = &facts.cwd {
        if dirs.iter().any(|dir| path_under(cwd, dir)) {
            return true;
        }
    }
    if dirs.iter().any(|dir| command_path_under(&facts.process.command, dir).is_some()) {
        return true;
    }
    // A sandbar process whose environment names one of the data directories is that
    // installation's own, even when its working directory cannot be read.
    is_sandbar_command(&facts.process.command) && dirs.iter().any(|dir| env_path_under(&facts.env, dir).is_some())
}

fn owned_processes(scopes: &[TaskScope], protected: &[std::path::PathBuf]) -> Vec<Owned> {
    let dirs: Vec<(String, std::path::PathBuf)> = scopes.iter().flat_map(|s| s.dirs.iter().cloned().map(move |d| (s.task.clone(), d))).collect();
    if dirs.is_empty() {
        return Vec::new();
    }
    let me = std::process::id();
    let table: HashMap<u32, Process> = all_processes().into_iter().filter(|p| p.pid != me).map(|p| (p.pid, p)).collect();
    let mut facts: HashMap<u32, Facts> = HashMap::new();
    for (pid, process) in &table {
        if process.pid == me {
            continue;
        }
        let mut process = process.clone();
        if process.command.is_empty() {
            process.command = command_of(*pid);
            #[cfg(target_os = "macos")]
            if process.command.is_empty() {
                if let Some((c, _)) = read_process_args_env(*pid) {
                    process.command = c;
                }
            }
        }
        let cwd = process_cwd(*pid);
        let env = process_env(*pid).unwrap_or_default();
        if is_protected(&Facts { process: process.clone(), cwd: cwd.clone(), env: env.clone() }, protected) {
            continue;
        }
        facts.insert(*pid, Facts { process, cwd, env });
    }
    let mut found: Vec<Owned> = Vec::new();
    for pid in facts.keys().copied() {
        if let Some(belongs) = resolve(pid, &table, &dirs, &facts) {
            let command = facts.get(&pid).map(|f| f.process.command.clone()).unwrap_or_else(|| command_of(pid));
            found.push(Owned { pid, command, belongs });
        }
    }
    found.sort_by_key(|o| o.pid);
    found
}

fn owned_json(owned: &Owned, stopped: Option<bool>) -> Value {
    let path = owned.belongs.path.to_string_lossy().into_owned();
    let mut rec = json!({
        "pid": owned.pid,
        "command": owned.command,
        "home": path,
        "matched": path,
        "via": owned.belongs.via,
        "task": owned.belongs.task,
    });
    if let Some(parent) = owned.belongs.parent {
        rec["parent"] = json!(parent);
    }
    if let Some(stopped) = stopped {
        rec["stopped"] = json!(stopped);
    }
    rec
}

/// The CPU usage `ps` reports per pid; where `ps` is unavailable, two readings of the
/// process's own CPU time a moment apart. Used by `status` to name the top process.
fn cpu_percentages(pids: &[u32]) -> HashMap<u32, f64> {
    let mut out = HashMap::new();
    if let Ok(v) = std::process::Command::new("ps").args(["-A", "-ww", "-o", "pid=,pcpu="]).output() {
        if v.status.success() && !v.stdout.is_empty() {
            for line in String::from_utf8_lossy(&v.stdout).lines() {
                let mut fields = line.split_whitespace();
                let (Some(pid), Some(pcpu)) = (fields.next(), fields.next()) else { continue };
                if let (Ok(pid), Ok(pcpu)) = (pid.parse::<u32>(), pcpu.parse::<f64>()) {
                    out.insert(pid, pcpu);
                }
            }
            if !out.is_empty() {
                return out;
            }
        }
    }
    let before: HashMap<u32, u64> = pids.iter().filter_map(|pid| cpu_total_ns(*pid).map(|t| (*pid, t))).collect();
    if before.is_empty() {
        return out;
    }
    let t0 = Instant::now();
    std::thread::sleep(Duration::from_millis(100));
    let elapsed = t0.elapsed().as_secs_f64().max(0.001);
    for (pid, before) in before {
        if let Some(after) = cpu_total_ns(pid) {
            out.insert(pid, after.saturating_sub(before) as f64 / 1_000_000_000.0 / elapsed * 100.0);
        }
    }
    out
}

#[cfg(target_os = "macos")]
fn cpu_total_ns(pid: u32) -> Option<u64> {
    let mut info = std::mem::MaybeUninit::<libc::proc_taskinfo>::zeroed();
    let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
    let n = unsafe { libc::proc_pidinfo(pid as libc::c_int, libc::PROC_PIDTASKINFO, 0, info.as_mut_ptr().cast(), size) };
    (n == size).then(|| {
        let info = unsafe { info.assume_init() };
        info.pti_total_user + info.pti_total_system
    })
}

#[cfg(target_os = "linux")]
fn cpu_total_ns(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = stat.rsplit_once(')')?.1;
    let mut fields = rest.split_whitespace();
    let _state = fields.next()?;
    let utime: u64 = fields.nth(10)?.parse().ok()?;
    let stime: u64 = fields.next()?.parse().ok()?;
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as u64;
    Some((utime + stime).saturating_mul(1_000_000_000) / hz)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn cpu_total_ns(_pid: u32) -> Option<u64> {
    None
}

/// The load average (1, 5 and 15 minutes), or None when the system will not report it.
pub fn load_average() -> Option<(f64, f64, f64)> {
    let mut load = [0f64; 3];
    let n = unsafe { libc::getloadavg(load.as_mut_ptr(), 3) };
    (n == 3).then_some((load[0], load[1], load[2]))
}

/// The `status` line: the load average and the hottest process that belongs to a task's
/// directories. A process outside every task directory is not named.
pub fn load_line(load: Option<(f64, f64, f64)>, top: Option<&Value>) -> String {
    let mut line = match load {
        Some((one, five, fifteen)) => format!("load average   {one:.2} {five:.2} {fifteen:.2}"),
        None => "load average   unavailable".to_owned(),
    };
    if let Some(top) = top {
        let pid = top["pid"].as_u64().unwrap_or(0);
        let command = top["command"].as_str().unwrap_or("");
        let task = top["task"].as_str().unwrap_or("");
        let via = top["via"].as_str().unwrap_or("");
        let cpu = top["pcpu"].as_f64().map(|p| format!(", {p:.0}% cpu")).unwrap_or_default();
        line.push_str(&format!("  top: pid {pid} {command} (task {task}, {via}{cpu})"));
    }
    line
}

/// The hottest process that belongs to any of `scopes`' directories, if one does.
pub fn top_process_of(scopes: &[TaskScope]) -> Option<Value> {
    let protected = protected_data_dirs(scopes);
    let owned = owned_processes(scopes, &protected);
    if owned.is_empty() {
        return None;
    }
    let pids: Vec<u32> = owned.iter().map(|o| o.pid).collect();
    let cpu = cpu_percentages(&pids);
    let mut owned = owned;
    owned.sort_by(|a, b| {
        let ca = cpu.get(&a.pid).copied().unwrap_or(0.0);
        let cb = cpu.get(&b.pid).copied().unwrap_or(0.0);
        cb.partial_cmp(&ca).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.pid.cmp(&b.pid))
    });
    let top = owned.remove(0);
    let mut rec = owned_json(&top, None);
    rec["pcpu"] = json!(cpu.get(&top.pid).copied().unwrap_or(0.0));
    Some(rec)
}

/// Every task directory inside the registered projects' `.sandbar/runs`, with its run state.
/// A task whose row is gone still has a directory: no task is running there any more.
pub fn task_scopes_for(store: &crate::store::Store) -> Vec<TaskScope> {
    let mut scopes = Vec::new();
    let Ok(projects) = store.projects() else { return scopes };
    for project in projects {
        let runs = Path::new(&project.workspace).join(".sandbar/runs");
        let Ok(entries) = std::fs::read_dir(&runs) else { continue };
        for entry in entries.flatten() {
            if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            let task = entry.file_name().to_string_lossy().into_owned();
            let row = store.task(&task).ok().flatten();
            let running = row.as_ref().is_some_and(|t| t.close_state.is_none() && t.workflow_id.is_some());
            let mut dirs = vec![entry.path()];
            if let Some(row) = &row {
                for worktree in row.worktrees.as_array().into_iter().flatten() {
                    if let Some(path) = worktree.get("worktree").and_then(Value::as_str).filter(|p| !p.is_empty()) {
                        dirs.push(std::path::PathBuf::from(path));
                    }
                }
            }
            dirs.sort();
            dirs.dedup();
            scopes.push(TaskScope { task, dirs, running });
        }
    }
    scopes.sort_by(|a, b| a.task.cmp(&b.task));
    scopes
}

fn stop_owned(scopes: &[TaskScope], protected: &[std::path::PathBuf], grace: Duration) -> Vec<Value> {
    let mut found = Vec::new();
    for owned in owned_processes(scopes, protected) {
        let running = scopes.iter().find(|s| s.task == owned.belongs.task).is_some_and(|s| s.running);
        if running {
            continue;
        }
        let stopped = stop(owned.pid, grace);
        found.push(owned_json(&owned, Some(stopped)));
    }
    found
}

/// Stop every process that belongs to a task which is closed or no longer running. Returns
/// one record per process stopped (pid, command, task, how it matched, whether it is gone).
pub fn stop_stale_task_processes(store: &crate::store::Store, grace: Duration) -> Vec<Value> {
    let scopes = task_scopes_for(store);
    let protected = protected_data_dirs(&scopes);
    stop_owned(&scopes, &protected, grace)
}

/// Every process whose environment, cwd, command line or parent names a path at or under any
/// of `dirs`. Deliberately not limited to sandbar's own command names: a scratch `sandbar
/// serve`, a test binary under a worktree, a shell, a `yes` spawned by a test must all go.
pub fn processes_under(dirs: &[&Path]) -> Vec<Value> {
    let scopes = vec![TaskScope { task: String::new(), dirs: dirs.iter().map(|d| d.to_path_buf()).collect(), running: false }];
    let protected = protected_data_dirs(&scopes);
    owned_processes(&scopes, &protected).iter().map(|o| owned_json(o, None)).collect()
}

pub(crate) const SWEEP_BUDGET: Duration = Duration::from_secs(5);

/// Stop every process that belongs to the task whose directories are `dirs`. Returns one
/// record per process found, in the shape the close row stores: pid, command, the path that
/// matched, how it matched, and whether it is gone. Nothing is refused; a process that cannot
/// be stopped is recorded with `stopped: false` for the close row.
///
/// A command an agent round started that became a job names no `SANDBAR_HOME` (it runs under
/// the sandbox's environment): the job table under the task's directories names its process
/// group instead (`sandbar_agent::jobs::stop_jobs_under`), and its record carries the job's
/// number and the table it was found in.
pub fn stop_processes_under(dirs: &[&Path], grace: Duration) -> Vec<Value> {
    let mut found = processes_under(dirs);
    for rec in found.iter_mut() {
        let Some(pid) = rec.get("pid").and_then(Value::as_u64).map(|p| p as u32) else { continue };
        let stopped = stop(pid, grace);
        rec["stopped"] = json!(stopped);
    }
    let seen: std::collections::BTreeSet<u64> = found.iter().filter_map(|r| r["pid"].as_u64()).collect();
    found.extend(sandbar_agent::jobs::stop_jobs_under(dirs, grace, "stopped when its task closed").into_iter().filter(|r| r["pid"].as_u64().is_none_or(|pid| !seen.contains(&pid))));
    found
}

/// Is this process ours? Pure function of its command line, its environment text and our
/// data directory: another sandbar installation, even one running the same command line, is
/// not ours. Kept independent of `ps` so a test needs no real process.
pub fn is_ours_process(cmd: &str, env: &str, home: &Path) -> bool {
    is_sandbar_command(cmd) && env_has_home(env, home)
}

/// The old name for the same classification.
pub fn is_ours(cmd: &str, env: &str, home: &Path) -> bool {
    is_ours_process(cmd, env, home)
}

/// The command line and environment of a pid, as `ps eww` prints them. None when `ps`
/// cannot answer (a sandbox may deny it); the caller then reads the environment directly.
fn process_with_env(pid: u32) -> Option<String> {
    let out = std::process::Command::new("ps").args(["eww", "-o", "command=", "-p", &pid.to_string()]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    (!text.trim().is_empty()).then_some(text)
}

fn ps_named_it_alone(text: &str) -> bool {
    let text = text.trim();
    text.len() > 2 && text.starts_with('(') && text.ends_with(')') && !text[1..text.len() - 1].contains(char::is_whitespace)
}

fn readable_env(pid: u32) -> Option<String> {
    match process_with_env(pid) {
        Some(text) if !ps_named_it_alone(&text) => Some(text),
        _ => read_process_env(pid),
    }
}

/// The environment of a pid, by `ps` when it can answer and directly otherwise.
fn process_env(pid: u32) -> Option<String> {
    process_with_env(pid).or_else(|| read_process_env(pid))
}

pub fn is_ours_pid(pid: u32, home: &Path) -> bool {
    runs_in(pid, home) || env_names_home(pid, home)
}

fn runs_in(pid: u32, home: &Path) -> bool {
    process_cwd(pid).is_some_and(|cwd| path_under(&cwd, home))
}

fn env_names_home(pid: u32, home: &Path) -> bool {
    readable_env(pid).is_some_and(|env| env_has_home(&env, home))
}

/// Is any sandbar process running? `migrate-dev` refuses while one is, because moving the
/// database or run records under a live process would leave two halves behind. Recorded pids
/// are the normal check; the command names are the fallback for a record that was removed.
pub fn any_sandbar_running(homes: &[&Path]) -> bool {
    for home in homes {
        for name in ["serve", "gateway", "temporal"] {
            if let Some((pid, _)) = recorded(&home.join("run").join(format!("{name}.json"))) {
                if alive(pid) {
                    return true;
                }
            }
        }
    }
    let Ok(out) = std::process::Command::new("ps").args(["-A", "-ww", "-o", "pid=,command="]).output() else { return false };
    let text = String::from_utf8_lossy(&out.stdout);
    let me = std::process::id();
    for line in text.lines() {
        let line = line.trim_start();
        let Some((pid, cmd)) = line.split_once(char::is_whitespace) else { continue };
        let parsed = pid.trim().parse::<u32>().ok();
        if parsed == Some(me) || !is_sandbar_command(cmd) {
            continue;
        }
        let Some(env) = parsed.and_then(process_with_env) else { continue };
        if homes.iter().any(|home| is_ours_process(cmd, &env, home)) {
            return true;
        }
    }
    false
}

/// The command line of a pid (for "who holds this port").
pub fn command_of(pid: u32) -> String {
    std::process::Command::new("ps")
        .args(["-o", "command=", "-p", &pid.to_string()])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default()
}

/// Read a process record (`run/<name>.json`) and report (pid, alive).
pub fn recorded(path: &Path) -> Option<(u32, Value)> {
    let v = crate::cli::paths::read_record(path)?;
    let pid = v.get("pid").and_then(Value::as_u64)? as u32;
    Some((pid, v))
}

pub fn line(name: &str, state: &str, pid: u32, extra: Value) -> String {
    let mut parts = vec![format!("{name:<9} {state:<16} pid {pid}")];
    if let Some(o) = extra.as_object() {
        for (k, v) in o {
            parts.push(format!("{k} {}", match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            }));
        }
    }
    parts.join("  ")
}

pub fn listener_summary(port: u16) -> Option<Value> {
    listener_on(port).map(|(p, c)| json!({"port": port, "pid": p, "command": c}))
}

#[cfg(test)]
pub(crate) mod sweep_checks {
    use super::*;
    use std::sync::OnceLock;

    pub(crate) struct Waiting {
        stdin: Option<std::process::ChildStdin>,
        pub(crate) pid: u32,
    }

    impl Waiting {
        pub(crate) fn spawn(mut cmd: std::process::Command) -> Self {
            cmd.args(["-c", "read the_release"]);
            Self::start(cmd)
        }

        pub(crate) fn start(mut cmd: std::process::Command) -> Self {
            cmd.stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            let mut child = cmd.spawn().expect("the scratch child starts");
            let stdin = child.stdin.take();
            let pid = child.id();
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            Self { stdin, pid }
        }

        pub(crate) fn release(&mut self) {
            self.stdin.take();
        }
    }

    impl Drop for Waiting {
        fn drop(&mut self) {
            self.release();
        }
    }

    pub(crate) const APPEARS_WITHIN: Duration = Duration::from_secs(60);

    pub(crate) fn poll_for<T>(budget: Duration, mut probe: impl FnMut() -> Option<T>) -> Option<T> {
        let t0 = Instant::now();
        loop {
            if let Some(found) = probe() {
                return Some(found);
            }
            if t0.elapsed() >= budget {
                return None;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub(crate) fn wait_until(what: &str, budget: Duration, mut cond: impl FnMut() -> bool) {
        poll_for(budget, || cond().then_some(())).unwrap_or_else(|| panic!("timed out after {budget:?} waiting for {what}"));
    }

    pub(crate) fn wait_listed_under(dirs: &[&Path], pid: u32) {
        wait_until(&format!("pid {pid} to be listed under {}", dirs[0].display()), APPEARS_WITHIN, || processes_under(dirs).iter().any(|r| r["pid"] == json!(pid)));
    }

    pub(crate) fn close_inherited_files() {
        let open: Vec<i32> = std::fs::read_dir("/dev/fd")
            .map(|open| open.flatten().filter_map(|e| e.file_name().to_string_lossy().parse::<i32>().ok()).filter(|fd| *fd > 2).collect())
            .unwrap_or_default();
        for fd in open {
            unsafe {
                libc::close(fd);
            }
        }
    }

    pub(crate) fn signals_reach_a_child() -> bool {
        static ALLOWED: OnceLock<bool> = OnceLock::new();
        *ALLOWED.get_or_init(|| {
            let mut child = std::process::Command::new("sleep").arg("1").spawn().expect("a probe child starts");
            let allowed = unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) } == 0;
            let _ = child.wait();
            allowed
        })
    }

    pub(crate) fn assert_stopped(rec: &Value, pid: u32, what: &str) {
        if signals_reach_a_child() {
            assert_eq!(rec["stopped"], json!(true), "the sweep reports {what} stopped: {rec}");
            assert!(!alive(pid), "{what} is gone");
        } else {
            eprintln!("note: this environment refuses to signal {what}; the sweep found it and recorded the attempt: {rec}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::sweep_checks::*;

    #[test]
    fn command_name_alone_does_not_make_a_process_ours() {
        let home = Path::new("/tmp/sandbar-home");
        let our_env = "PATH=/usr/bin SANDBAR_HOME=/tmp/sandbar-home LANG=C";
        let other_env = "PATH=/usr/bin SANDBAR_HOME=/tmp/other-sandbar-home LANG=C";

        assert!(is_ours_process("temporal server start-dev --port 7234", our_env, home), "same data directory in the environment");
        assert!(!is_ours_process("temporal server start-dev --port 7234", other_env, home), "another installation's Temporal is not ours");
        assert!(!is_ours_process("temporal server start-dev --port 7234", "PATH=/usr/bin LANG=C", home), "no SANDBAR_HOME is not ours");
        assert!(!is_ours_process("python3 -m http.server 8790", our_env, home), "an unrelated process is not ours");
        assert!(is_ours("sandbar serve --api-port 8790", our_env, home));
        assert!(!is_ours("sandbar-gateway serve --proxy-port 8793", other_env, home));
    }

    #[test]
    fn a_home_with_whitespace_in_it_is_read_as_one_value_across_the_words_of_the_environment() {
        let spaced = Path::new("/Users/someone/Library/Application Support/sandbar");
        let serve = "/Users/someone/Library/Application Support/sandbar/releases/0.4.2/bin/sandbar serve --api-port 8790 HOME=/Users/someone PATH=/usr/bin:/bin SANDBAR_HOME=/Users/someone/Library/Application Support/sandbar SANDBAR_LINE_ROUND_RUNNER=/Users/someone/.sandbar";

        assert!(env_has_home(serve, spaced), "ps prints the strings of a process with a space where each one ended, so the home is two words");
        assert!(env_has_home("SANDBAR_HOME=/Users/someone/Library/Application Support/sandbar", spaced), "the home ends the text");
        assert!(is_ours("sandbar serve --api-port 8790", serve, spaced), "a process sandbar started for this data directory is ours");
        assert!(!is_ours("python3 -m http.server 8790", serve, spaced), "the command still has to be one sandbar starts");

        assert!(!env_has_home(serve, Path::new("/Users/someone/Library/Application Support/sandbar-dev")), "another installation beside it");
        assert!(!env_has_home(serve, Path::new("/Users/someone/Library/Application")), "a directory the value only begins with is not the home");
        assert!(!env_has_home("SANDBAR_HOME=/Users/someone/Library PATH=/bin", spaced), "the value ends where the next name begins");
        assert!(!env_has_home("SANDBAR_HOME= PATH=/bin", spaced), "no home");

        assert!(env_has_home("PATH=/usr/bin SANDBAR_HOME=/tmp/sandbar-home LANG=C", Path::new("/tmp/sandbar-home")), "a home without whitespace, as before");
        assert!(env_has_home("PATH=/usr/bin SANDBAR_HOME=/tmp/other SANDBAR_HOME=/tmp/sandbar-home", Path::new("/tmp/sandbar-home")), "every home the text names is read");
    }

    #[test]
    fn a_child_waiting_on_its_stdin() {
        if std::env::var_os("SANDBAR_WAITING_CHILD").is_none() {
            return;
        }
        close_inherited_files();
        let mut said = String::new();
        let _ = std::io::stdin().read_line(&mut said);
    }

    fn a_process_working_in(dir: &Path, home: Option<&Path>) -> Waiting {
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", "cli::procs::tests::a_child_waiting_on_its_stdin"])
            .env("SANDBAR_WAITING_CHILD", "1")
            .current_dir(dir);
        match home {
            Some(home) => {
                cmd.env("SANDBAR_HOME", home);
            }
            None => {
                cmd.env_remove("SANDBAR_HOME");
            }
        }
        Waiting::start(cmd)
    }

    const WHERE_IT_WORKS_TEST: &str = "cli::procs::tests::a_process_working_inside_the_data_directory_is_ours_by_that_alone";
    const NAMES_THE_HOME_TEST: &str = "cli::procs::tests::a_process_whose_environment_alone_names_the_data_directory_is_ours";

    #[test]
    fn a_process_working_inside_the_data_directory_is_ours_by_that_alone() {
        let d = crate::test_dir("procs-ours-cwd");
        let support = d.join("Application Support");
        let home = support.join("sandbar");
        let elsewhere = d.join("elsewhere");
        for dir in [&support, &home, &support.join("sandbar-dev"), &elsewhere] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let inside = a_process_working_in(&home, None);
        let above = a_process_working_in(&support, None);
        let beside = a_process_working_in(&support.join("sandbar-dev"), None);
        let outside = a_process_working_in(&elsewhere, None);
        let named = [inside.pid, above.pid, beside.pid, outside.pid].map(process_cwd);
        if named.iter().any(Option::is_none) {
            eprintln!("unmeasured on this host: {WHERE_IT_WORKS_TEST}: this host names no working directory of a process, so where a process works cannot be read here ({named:?})");
            drop((inside, above, beside, outside));
            let _ = std::fs::remove_dir_all(&d);
            return;
        }
        assert!(is_ours_pid(inside.pid, &home), "a process `up` started inside the data directory, with no `SANDBAR_HOME` to read: {}", named[0].as_deref().unwrap().display());
        assert!(!is_ours_pid(above.pid, &home), "a process in the directory above the data directory is not ours");
        assert!(!is_ours_pid(beside.pid, &home), "a sibling installation's data directory is not ours");
        assert!(!is_ours_pid(outside.pid, &home), "a process working elsewhere is not ours");
        drop((inside, above, beside, outside));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_process_whose_environment_alone_names_the_data_directory_is_ours() {
        let d = crate::test_dir("procs-ours-env");
        let elsewhere = d.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let home = d.join("Application Support/sandbar");
        let ours = a_process_working_in(&elsewhere, Some(&home));
        let other = a_process_working_in(&elsewhere, Some(&d.join("Application Support/sandbar-dev")));
        let stranger = a_process_working_in(&elsewhere, None);
        let named = [ours.pid, other.pid, stranger.pid].map(readable_env);
        if named.iter().any(Option::is_none) {
            eprintln!("unmeasured on this host: {NAMES_THE_HOME_TEST}: this host reads no environment of another process, neither through `ps` nor from the kernel, so the fallback is not measured here");
            drop((ours, other, stranger));
            let _ = std::fs::remove_dir_all(&d);
            return;
        }
        assert!(is_ours_pid(ours.pid, &home), "a process that has left the data directory and still names it in its environment is ours");
        assert!(!is_ours_pid(other.pid, &home), "a process naming another installation's home is not ours");
        assert!(!is_ours_pid(stranger.pid, &home), "a process naming no home is not ours");
        drop((ours, other, stranger));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_home_under_a_task_directory_matches_by_prefix_not_by_name() {
        let task = Path::new("/tmp/runs/261202-abcd");
        let env = "PATH=/usr/bin SANDBAR_HOME=/tmp/runs/261202-abcd/app-scratch HOME=/tmp";
        assert_eq!(env_has_home_under(env, task).as_deref(), Some("/tmp/runs/261202-abcd/app-scratch"));

        let exact = "SANDBAR_HOME=/tmp/runs/261202-abcd";
        assert_eq!(env_has_home_under(exact, task).as_deref(), Some("/tmp/runs/261202-abcd"), "the task directory itself");

        let sibling = "SANDBAR_HOME=/tmp/runs/261202-abcde/home";
        assert_eq!(env_has_home_under(sibling, task), None, "a sibling whose name starts with the task id is not under it");
        let elsewhere = "SANDBAR_HOME=/tmp/other/home";
        assert_eq!(env_has_home_under(elsewhere, task), None, "another home is left alone");
        assert_eq!(env_has_home_under("PATH=/usr/bin", task), None, "no home is not ours");
    }

    /// A command a round started that became a job names no SANDBAR_HOME: the sweep finds it
    /// by the job table under the task's run directory, stops its process group and marks
    /// the row, and the record says where it was found.
    #[test]
    fn the_sweep_stops_a_job_by_its_table_under_the_task_directory() {
        let d = crate::test_dir("procs-sweep-jobs");
        let task = d.join("runs/261203-j0bs");
        let jobs_dir = task.join("run/state/agent-1-control/jobs");
        std::fs::create_dir_all(&jobs_dir).unwrap();
        let mut dead = std::process::Command::new("sh").args(["-c", "exit 0"]).spawn().unwrap();
        let dead_pid = dead.id();
        dead.wait().unwrap();
        let output = jobs_dir.join("1.log");
        std::fs::write(&output, "partial\n").unwrap();
        sandbar_agent::jobs::write_table(&jobs_dir, &[sandbar_agent::jobs::JobRecord {
            id: 1, pid: dead_pid, command: "cargo test".into(), started_ms: 0, output,
            status: "running".into(), exit_code: None, finished_ms: None, reason: None, turn: "261203-j0bs-agent-1".into(),
        }]);
        let stopped = stop_processes_under(&[task.as_path()], Duration::from_millis(300));
        let rec = stopped.iter().find(|r| r["pid"] == json!(dead_pid)).unwrap_or_else(|| panic!("the job is found by its table: {stopped:?}"));
        assert_eq!((rec["job"].as_u64(), rec["stopped"].as_bool()), (Some(1), Some(true)));
        assert!(rec["home"].as_str().unwrap().ends_with("jobs"), "{}", rec["home"]);
        assert_eq!(rec["command"], "cargo test");
        let table = sandbar_agent::jobs::read_table(&jobs_dir);
        assert_eq!((table[0].status.as_str(), table[0].reason.as_deref()), ("stopped", Some("stopped when its task closed")));
        assert!(stop_processes_under(&[task.as_path()], Duration::from_millis(10)).is_empty(), "a stopped job is not found twice");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_sweep_stops_a_process_with_a_home_under_the_task_and_leaves_another_alone() {
        let d = crate::test_dir("procs-sweep");
        let task = d.join("runs/261202-swp1");
        let ours_home = task.join("scratch-home");
        let other_home = d.join("elsewhere/home");
        std::fs::create_dir_all(&task).unwrap();
        std::fs::create_dir_all(&other_home).unwrap();
        use std::os::unix::process::CommandExt as _;
        // The environment is the signal the sweep uses; argv0 repeats the same assignment so
        // the test still exercises a real process where the runner denies reading a child's
        // environment (the `ps` binary is setuid and some sandboxes refuse it).
        let mut ours = std::process::Command::new("sh");
        ours.env("SANDBAR_HOME", &ours_home).arg0(format!("SANDBAR_HOME={} sleep", ours_home.display()));
        let mut other = std::process::Command::new("sh");
        other.env("SANDBAR_HOME", &other_home).arg0(format!("SANDBAR_HOME={} sleep", other_home.display()));
        let ours = Waiting::spawn(ours);
        let other = Waiting::spawn(other);
        wait_listed_under(&[task.as_path()], ours.pid);
        let stopped = stop_processes_under(&[task.as_path()], SWEEP_BUDGET);
        let rec = stopped.iter().find(|r| r["pid"] == json!(ours.pid)).unwrap_or_else(|| panic!("the task's scratch process was found: {stopped:?}"));
        assert_stopped(rec, ours.pid, "the process with the task's home");
        assert!(alive(other.pid), "a process with another home is left alone");
        let _ = std::fs::remove_dir_all(d);
    }

    fn wait_for_pid(path: &Path) -> u32 {
        for _ in 0..200 {
            if let Ok(text) = std::fs::read_to_string(path) {
                if let Ok(pid) = text.trim().parse::<u32>() {
                    return pid;
                }
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("no pid appeared in {}", path.display());
    }

    fn kill_and_wait(pid: u32) {
        let _ = stop(pid, Duration::from_millis(100));
    }

    fn find_yes_under(task: &Path) -> Option<u32> {
        all_processes().into_iter().find(|p| {
            let word = p.command.split_whitespace().next().unwrap_or("");
            (word == "yes" || word.ends_with("/yes")) && process_cwd(p.pid).is_some_and(|cwd| path_under(&cwd, task))
        }).map(|p| p.pid)
    }

    /// A `yes` a scratch script under a task directory started, reparented to 1 after the
    /// script exited: no environment names the task, but its cwd does. The yes is piped to a
    /// consumer that closes the pipe after a few seconds, so a sandbox that refuses to signal
    /// a process the sweep found (the note below) does not leave a core burning either.
    #[test]
    fn the_sweep_stops_an_orphaned_yes_child_of_a_scratch_script() {
        let d = crate::test_dir("procs-orphan-yes");
        let task = d.join("runs/261204-yes1");
        std::fs::create_dir_all(&task).unwrap();
        let script = task.join("spawn-yes.sh");
        let release = task.join("release-the-yes");
        std::fs::write(&script, "#!/bin/sh\ncd \"$1\" || exit 1\nenv -i /usr/bin/yes | (i=0; while [ ! -e \"$2\" ] && [ \"$i\" -lt 3000 ]; do sleep 0.1; i=$((i + 1)); done; head -c 1000 >/dev/null) &\n").unwrap();
        let status = std::process::Command::new("sh").arg(&script).arg(&task).arg(&release).env_remove("SANDBAR_HOME").status().unwrap();
        assert!(status.success(), "the scratch script ran");
        let pid = poll_for(APPEARS_WITHIN, || find_yes_under(&task)).unwrap_or_else(|| panic!("the yes under {} is running", task.display()));
        // Let the shell go; the child is reparented and must still be found by its cwd.
        wait_until("the yes to be reparented to 1", APPEARS_WITHIN, || process_ppid(pid) == Some(1));
        assert_eq!(process_ppid(pid), Some(1), "the yes is an orphan, not a child of the test");
        assert!(alive(pid), "the yes is running before the sweep");
        let stopped = stop_processes_under(&[task.as_path()], SWEEP_BUDGET);
        let rec = stopped.iter().find(|r| r["pid"] == json!(pid)).unwrap_or_else(|| panic!("the orphaned yes was found by its cwd: {stopped:?}"));
        assert_eq!(rec["via"], "cwd", "the orphan is matched by its cwd: {rec}");
        assert_stopped(rec, pid, "the orphaned yes");
        std::fs::write(&release, "").unwrap();
        wait_until("the yes to be gone", APPEARS_WITHIN, || !alive(pid));
        let _ = std::fs::remove_dir_all(d);
    }

    /// A command line that names a path under the task's worktree (a stale test binary under
    /// `target/`), from a cwd and environment that name nothing of the task.
    #[test]
    fn the_sweep_stops_a_process_whose_command_line_names_the_worktree() {
        let d = crate::test_dir("procs-command");
        let task = d.join("runs/261204-cmd1");
        let worktree = task.join("261204-cmd1-app");
        let deps = worktree.join("target/debug/deps");
        std::fs::create_dir_all(&deps).unwrap();
        let binary = deps.join("leftover-test-binary");
        // A script, not a copied `/bin/sleep`: macOS refuses to run a copy of the signed
        // system binary. The interpreter's argv names the path under target/.
        std::fs::write(&binary, "#!/bin/sh\n/bin/sleep 5\n:\n").unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = std::process::Command::new(&binary).current_dir(&d).env_remove("SANDBAR_HOME").spawn().unwrap();
        let pid = child.id();
        std::thread::sleep(Duration::from_millis(200));
        let stopped = stop_processes_under(&[task.as_path()], Duration::from_secs(1));
        let rec = stopped.iter().find(|r| r["pid"] == json!(pid)).unwrap_or_else(|| panic!("the test binary under target/ was found by its command line: {stopped:?}"));
        assert_eq!(rec["via"], "command", "the process is matched by its command line: {rec}");
        if rec["stopped"] == json!(true) {
            assert!(!alive(pid), "the stale test binary is gone");
        } else {
            eprintln!("note: this environment refuses to signal the test binary; the sweep found it by its command line");
        }
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(d);
    }

    /// A child that dropped its environment matches through its parent's command line.
    #[test]
    fn the_sweep_stops_a_child_through_its_parent_chain() {
        let d = crate::test_dir("procs-parent");
        let task = d.join("runs/261204-par1");
        std::fs::create_dir_all(&task).unwrap();
        // The parent shell keeps the task's path on its command line; the child sleeps from
        // `/` with an empty environment, so only the parent chain can connect it to the task.
        let script = "cd /; env -i /bin/sleep 5 & echo $! > \"$1/child.pid\"; wait";
        let mut parent = std::process::Command::new("sh").arg("-c").arg(script).arg("sh").arg(&task).current_dir(&d).env_remove("SANDBAR_HOME").spawn().unwrap();
        let parent_pid = parent.id();
        let child_pid = wait_for_pid(&task.join("child.pid"));
        std::thread::sleep(Duration::from_millis(100));
        assert!(alive(parent_pid) && alive(child_pid), "both the parent and the child are running");
        let stopped = stop_processes_under(&[task.as_path()], Duration::from_secs(1));
        for (pid, via) in [(parent_pid, "command"), (child_pid, "parent")] {
            let rec = stopped.iter().find(|r| r["pid"] == json!(pid)).unwrap_or_else(|| panic!("pid {pid} was found: {stopped:?}"));
            assert_eq!(rec["via"], via, "pid {pid}: {rec}");
        }
        let _ = parent.wait();
        kill_and_wait(child_pid);
        let _ = std::fs::remove_dir_all(d);
    }

    /// A process under the release data directory is never touched, even when a task
    /// directory argument would otherwise match it.
    #[test]
    fn the_sweep_leaves_a_process_under_the_release_home_alone() {
        let d = crate::test_dir("procs-release");
        let release = d.join("release-home");
        let task_dir = release.join("runs/261204-rel1");
        std::fs::create_dir_all(&task_dir).unwrap();
        let mut child = std::process::Command::new("/bin/sleep").arg("30").current_dir(&release).env_remove("SANDBAR_HOME").spawn().unwrap();
        let pid = child.id();
        std::thread::sleep(Duration::from_millis(200));
        let scopes = vec![TaskScope { task: "261204-rel1".into(), dirs: vec![release.clone(), task_dir], running: false }];
        let protected = vec![release.clone()];
        assert!(owned_processes(&scopes, &protected).is_empty(), "the release-home process does not belong to the task");
        let stopped = stop_owned(&scopes, &protected, Duration::from_millis(300));
        assert!(stopped.is_empty(), "nothing under the release home is stopped: {stopped:?}");
        assert!(alive(pid), "the process under the release home is left alone");
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(d);
    }

    /// The reconcile sweep stops a closed task's process and leaves a running task's alone.
    #[test]
    fn the_reconcile_sweep_spares_a_running_task_and_stops_a_closed_one() {
        let d = crate::test_dir("procs-reconcile");
        let closed = d.join("runs/261204-old1");
        let open = d.join("runs/261204-run1");
        std::fs::create_dir_all(&closed).unwrap();
        std::fs::create_dir_all(&open).unwrap();
        let scopes = vec![
            TaskScope { task: "261204-old1".into(), dirs: vec![closed.clone()], running: false },
            TaskScope { task: "261204-run1".into(), dirs: vec![open.clone()], running: true },
        ];
        let mut old = std::process::Command::new("sh");
        old.current_dir(&closed).env_remove("SANDBAR_HOME");
        let mut live = std::process::Command::new("sh");
        live.current_dir(&open).env_remove("SANDBAR_HOME");
        let old = Waiting::spawn(old);
        let live = Waiting::spawn(live);
        let (old_pid, live_pid) = (old.pid, live.pid);
        wait_until("the closed task's process to be listed by the reconcile sweep", APPEARS_WITHIN, || owned_processes(&scopes, &[]).iter().any(|o| o.pid == old_pid));
        let stopped = stop_owned(&scopes, &[], SWEEP_BUDGET);
        let rec = stopped.iter().find(|r| r["pid"] == json!(old_pid)).unwrap_or_else(|| panic!("the closed task's process is found: {stopped:?}"));
        assert_eq!(rec["task"], "261204-old1", "the closed task's process is found: {rec}");
        assert_stopped(rec, old_pid, "the closed task's process");
        assert!(!stopped.iter().any(|r| r["pid"] == json!(live_pid)), "the running task's process is left alone: {stopped:?}");
        assert!(alive(live_pid), "the running task's process is still there");
        let _ = std::fs::remove_dir_all(d);
    }

    /// `sandbar status` names the hottest process under a task's directories.
    #[test]
    fn the_status_line_names_a_leftover_under_a_task_directory() {
        let d = crate::test_dir("procs-status");
        let task = d.join("runs/261204-stat");
        std::fs::create_dir_all(&task).unwrap();
        let mut child = std::process::Command::new("/bin/sleep").arg("30").current_dir(&task).env_remove("SANDBAR_HOME").spawn().unwrap();
        let pid = child.id();
        std::thread::sleep(Duration::from_millis(200));
        let scope = TaskScope { task: "261204-stat".into(), dirs: vec![task.clone()], running: false };
        let top = top_process_of(&[scope]).unwrap_or_else(|| panic!("the sleep under {} is seen", task.display()));
        assert_eq!(top["pid"], json!(pid));
        let line = load_line(Some((4.00, 3.00, 2.00)), Some(&top));
        assert!(line.starts_with("load average   4.00 3.00 2.00"), "{line}");
        assert!(line.contains(&format!("pid {pid}")), "{line}");
        assert!(line.contains("sleep"), "{line}");
        assert!(line.contains("261204-stat"), "{line}");
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(d);
    }
}
