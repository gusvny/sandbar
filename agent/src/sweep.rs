#![allow(unreachable_pub)]
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

pub const TURN_VAR: &str = "SANDBAR_TURN";
pub const SWEEP_GRACE: Duration = Duration::from_secs(2);
pub const SWEEP_PASSES: usize = 3;
const COMMAND_CHARS: usize = 400;
const EARLY_MS: u64 = 2_000;

pub fn now_ms() -> u64 {
    crate::transcript::now_ms().max(0) as u64
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    pub ppid: u32,
    pub pgid: u32,
    pub sid: Option<u32>,
    pub command: String,
    pub cwd: Option<PathBuf>,
    pub env: String,
    pub started_ms: Option<u64>,
    pub zombie: bool,
}

pub fn processes() -> Vec<Process> {
    platform::list().or_else(ps_list).unwrap_or_default()
}

fn ps_list() -> Option<Vec<Process>> {
    let out = std::process::Command::new("ps").args(["-A", "-ww", "-o", "pid=,ppid=,pgid=,command="]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut found = Vec::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let (Some(pid), Some(ppid), Some(pgid)) = (fields.next(), fields.next(), fields.next()) else { continue };
        let (Ok(pid), Ok(ppid), Ok(pgid)) = (pid.parse::<u32>(), ppid.parse::<u32>(), pgid.parse::<u32>()) else { continue };
        found.push(Process { pid, ppid, pgid, command: fields.collect::<Vec<_>>().join(" "), ..Default::default() });
    }
    (!found.is_empty()).then_some(found)
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;

    const PROC_ALL_PIDS: u32 = 1;

    fn bsdinfo(pid: u32) -> Option<libc::proc_bsdinfo> {
        let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        let n = unsafe { libc::proc_pidinfo(pid as libc::c_int, libc::PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), size) };
        (n == size).then(|| unsafe { info.assume_init() })
    }

    fn comm(info: &libc::proc_bsdinfo) -> String {
        let bytes = unsafe { std::slice::from_raw_parts(info.pbi_comm.as_ptr().cast::<u8>(), info.pbi_comm.len()) };
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        String::from_utf8_lossy(&bytes[..end]).into_owned()
    }

    fn args_env(pid: u32) -> Option<(String, String)> {
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::c_int];
        let mut size: libc::size_t = 0;
        let r = unsafe { libc::sysctl(mib.as_mut_ptr(), 3, std::ptr::null_mut(), &mut size, std::ptr::null_mut(), 0) };
        if r != 0 || size == 0 {
            return None;
        }
        let mut buf = vec![0u8; size];
        let r = unsafe { libc::sysctl(mib.as_mut_ptr(), 3, buf.as_mut_ptr().cast(), &mut size, std::ptr::null_mut(), 0) };
        if r != 0 || size < 4 {
            return None;
        }
        buf.truncate(size);
        let argc = i32::from_ne_bytes(buf[0..4].try_into().ok()?) as usize;
        let mut i = 4;
        while i < buf.len() && buf[i] != 0 {
            i += 1;
        }
        while i < buf.len() && buf[i] == 0 {
            i += 1;
        }
        let args_start = i;
        let mut args: Vec<String> = Vec::new();
        for _ in 0..argc {
            let start = i;
            while i < buf.len() && buf[i] != 0 {
                i += 1;
            }
            if i > start {
                args.push(String::from_utf8_lossy(&buf[start..i]).into_owned());
            }
            i += 1;
        }
        let env = String::from_utf8_lossy(&buf[i.min(buf.len())..]).replace('\0', " ");
        let command = if args.is_empty() { String::from_utf8_lossy(&buf[args_start..i.min(buf.len())]).replace('\0', " ") } else { args.join(" ") };
        Some((command.trim().to_owned(), env))
    }

    fn cwd(pid: u32) -> Option<PathBuf> {
        let mut info = std::mem::MaybeUninit::<libc::proc_vnodepathinfo>::zeroed();
        let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
        let n = unsafe { libc::proc_pidinfo(pid as libc::c_int, libc::PROC_PIDVNODEPATHINFO, 0, info.as_mut_ptr().cast(), size) };
        if n != size {
            return None;
        }
        let info = unsafe { info.assume_init() };
        let bytes = unsafe { std::slice::from_raw_parts(info.pvi_cdir.vip_path.as_ptr().cast::<u8>(), std::mem::size_of_val(&info.pvi_cdir.vip_path)) };
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        (end > 0).then(|| PathBuf::from(String::from_utf8_lossy(&bytes[..end]).into_owned()))
    }

    fn sid(pid: u32) -> Option<u32> {
        let id = unsafe { libc::getsid(pid as libc::pid_t) };
        (id > 0).then_some(id as u32)
    }

    fn started(info: &libc::proc_bsdinfo) -> u64 {
        info.pbi_start_tvsec.saturating_mul(1000).saturating_add(info.pbi_start_tvusec / 1000)
    }

    pub fn started_ms(pid: u32) -> Option<u64> {
        bsdinfo(pid).map(|info| started(&info))
    }

    pub fn list() -> Option<Vec<Process>> {
        let bytes = unsafe { libc::proc_listpids(PROC_ALL_PIDS, 0, std::ptr::null_mut(), 0) };
        if bytes <= 0 {
            return None;
        }
        let slots = bytes as usize / std::mem::size_of::<libc::pid_t>() + 64;
        let mut pids = vec![0 as libc::pid_t; slots];
        let bytes = unsafe { libc::proc_listpids(PROC_ALL_PIDS, 0, pids.as_mut_ptr().cast(), (slots * std::mem::size_of::<libc::pid_t>()) as libc::c_int) };
        if bytes <= 0 {
            return None;
        }
        let count = (bytes as usize / std::mem::size_of::<libc::pid_t>()).min(slots);
        let mut out = Vec::new();
        for pid in pids[..count].iter().copied() {
            let pid = pid as u32;
            let Some(info) = bsdinfo(pid) else { continue };
            let (command, env) = args_env(pid).unwrap_or_else(|| (comm(&info), String::new()));
            out.push(Process {
                pid,
                ppid: info.pbi_ppid,
                pgid: info.pbi_pgid,
                sid: sid(pid),
                command,
                cwd: cwd(pid),
                env,
                started_ms: Some(started(&info)),
                zombie: info.pbi_status == libc::SZOMB,
            });
        }
        (!out.is_empty()).then_some(out)
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;

    fn ticks_hz() -> f64 {
        unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as f64
    }

    fn uptime_s() -> Option<f64> {
        fs::read_to_string("/proc/uptime").ok()?.split_whitespace().next()?.parse().ok()
    }

    struct Stat {
        state: String,
        ppid: u32,
        pgid: u32,
        sid: u32,
        ticks: Option<f64>,
    }

    fn stat_fields(pid: u32) -> Option<Stat> {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let (_, rest) = stat.rsplit_once(')')?;
        let mut fields = rest.split_whitespace();
        let state = fields.next()?.to_owned();
        let ppid = fields.next()?.parse().ok()?;
        let pgid = fields.next()?.parse().ok()?;
        let sid = fields.next()?.parse().ok()?;
        let ticks = fields.nth(15).and_then(|v| v.parse::<f64>().ok());
        Some(Stat { state, ppid, pgid, sid, ticks })
    }

    fn started_at(ticks: Option<f64>, uptime: f64, now: u64) -> Option<u64> {
        ticks.map(|t| now.saturating_sub(((uptime - t / ticks_hz()).max(0.0) * 1000.0) as u64))
    }

    pub fn started_ms(pid: u32) -> Option<u64> {
        let uptime = uptime_s()?;
        started_at(stat_fields(pid)?.ticks, uptime, now_ms())
    }

    pub fn list() -> Option<Vec<Process>> {
        let uptime = uptime_s()?;
        let now = now_ms();
        let mut out = Vec::new();
        for entry in fs::read_dir("/proc").ok()?.flatten() {
            let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse::<u32>().ok()) else { continue };
            let Some(stat) = stat_fields(pid) else { continue };
            let command = fs::read(format!("/proc/{pid}/cmdline")).map(|bytes| String::from_utf8_lossy(&bytes).replace('\0', " ").trim().to_owned()).unwrap_or_default();
            let env = fs::read(format!("/proc/{pid}/environ")).map(|bytes| String::from_utf8_lossy(&bytes).replace('\0', " ")).unwrap_or_default();
            out.push(Process {
                pid,
                ppid: stat.ppid,
                pgid: stat.pgid,
                sid: Some(stat.sid),
                command,
                cwd: fs::read_link(format!("/proc/{pid}/cwd")).ok(),
                env,
                started_ms: started_at(stat.ticks, uptime, now),
                zombie: stat.state == "Z",
            });
        }
        (!out.is_empty()).then_some(out)
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod platform {
    use super::*;

    pub fn started_ms(_pid: u32) -> Option<u64> {
        None
    }

    pub fn list() -> Option<Vec<Process>> {
        None
    }
}

pub fn under(path: &Path, dir: &Path) -> bool {
    if path.starts_with(dir) {
        return true;
    }
    match (path.canonicalize(), dir.canonicalize()) {
        (Ok(path), Ok(dir)) => path.starts_with(dir),
        _ => false,
    }
}

pub fn env_names(env: &str, marker: &str) -> bool {
    env.split_whitespace().any(|word| word == marker)
}

pub fn leftovers_under(dir: &Path) -> Vec<Process> {
    let table = processes();
    let probe = TurnSweep::new("sandbar-leftovers");
    let theirs = probe.started_by_another_live_turn(&table);
    std::mem::drop(probe);
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    table
        .into_iter()
        .filter(|p| p.pid > 1 && p.pid != std::process::id() && !p.zombie && !theirs.contains(&p.pid) && p.cwd.as_deref().is_some_and(|cwd| cwd.starts_with(&dir)))
        .collect()
}

fn clip(text: &str) -> String {
    text.chars().take(COMMAND_CHARS).collect()
}

fn kill(pid: libc::pid_t) -> Option<i32> {
    if unsafe { libc::kill(pid, libc::SIGKILL) } == 0 {
        None
    } else {
        std::io::Error::last_os_error().raw_os_error()
    }
}

fn signal(pid: u32) -> Option<i32> {
    if pid == 0 { return Some(libc::EINVAL); }
    kill(pid as libc::pid_t)
}

fn signal_group(id: u32) -> Option<i32> {
    if id == 0 { return Some(libc::EINVAL); }
    kill(-(id as libc::pid_t))
}

fn wait_gone(pids: &[u32], deadline: Instant, alive: &dyn Fn(u32) -> bool) {
    loop {
        if pids.iter().all(|pid| !alive(*pid)) || Instant::now() >= deadline {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub fn summary(records: &[Value]) -> Value {
    let stopped: Vec<&Value> = records.iter().filter(|record| record.get("stopped") == Some(&json!(true))).collect();
    let commands: Vec<Value> = stopped.iter().filter_map(|record| record.get("command").cloned()).collect();
    json!({ "count": stopped.len(), "commands": commands, "found": records.len(), "processes": records })
}

pub fn sentence(summary: &Value) -> String {
    let stopped = summary.get("count").and_then(Value::as_u64).unwrap_or(0);
    let found = summary.get("found").and_then(Value::as_u64).unwrap_or(stopped);
    let commands: Vec<&str> = summary.get("commands").and_then(Value::as_array).map(|c| c.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    if stopped == 0 && found == 0 {
        return String::new();
    }
    if stopped == 0 {
        let left: Vec<&str> = summary
            .get("processes")
            .and_then(Value::as_array)
            .map(|p| p.iter().filter_map(|record| record.get("command").and_then(Value::as_str)).collect())
            .unwrap_or_default();
        return format!("; the sweep found {found} process(es) the turn left and could not stop them: {}", left.join(" | "));
    }
    format!("; the sweep stopped {stopped} process(es) the turn left: {}", commands.join(" | "))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kill {
    None,
    Sent,
    Refused(i32),
}

impl Kill {
    fn word(self) -> &'static str {
        match self {
            Kill::None => "none",
            Kill::Sent => "sent",
            Kill::Refused(_) => "refused",
        }
    }

    fn upgrade(self, attempt: Option<i32>) -> Kill {
        match (self, attempt) {
            (Kill::Sent, _) | (_, None) => Kill::Sent,
            (Kill::None, Some(errno)) => Kill::Refused(errno),
            (Kill::Refused(first), Some(_)) => Kill::Refused(first),
        }
    }
}

struct Found {
    command: String,
    via: &'static str,
    kill: Kill,
}

#[derive(Clone, Copy, Debug)]
struct Leader {
    started_ms: Option<u64>,
    ended_ms: Option<u64>,
}

struct Inner {
    turn: String,
    begun_ms: u64,
    dirs: Mutex<Vec<PathBuf>>,
    leaders: Mutex<BTreeMap<u32, Leader>>,
    done: AtomicBool,
    record: Mutex<Vec<Value>>,
    record_path: OnceLock<PathBuf>,
}

#[derive(Clone)]
pub struct TurnSweep {
    inner: Arc<Inner>,
}

fn live_sweeps() -> &'static Mutex<Vec<Weak<Inner>>> {
    static LIVE: OnceLock<Mutex<Vec<Weak<Inner>>>> = OnceLock::new();
    LIVE.get_or_init(|| Mutex::new(Vec::new()))
}

impl TurnSweep {
    pub fn new(turn: &str) -> Self {
        let inner = Arc::new(Inner {
            turn: turn.to_owned(),
            begun_ms: now_ms(),
            dirs: Mutex::new(Vec::new()),
            leaders: Mutex::new(BTreeMap::new()),
            done: AtomicBool::new(false),
            record: Mutex::new(Vec::new()),
            record_path: OnceLock::new(),
        });
        let mut live = live_sweeps().lock().unwrap_or_else(|e| e.into_inner());
        live.retain(|held: &Weak<Inner>| held.strong_count() > 0);
        live.push(Arc::downgrade(&inner));
        Self { inner }
    }

    pub fn record_at(self, path: impl Into<PathBuf>) -> Self {
        let _ = self.inner.record_path.set(path.into());
        self
    }

    pub fn turn(&self) -> &str {
        &self.inner.turn
    }

    pub fn marker(&self) -> String {
        format!("{TURN_VAR}={}", self.inner.turn)
    }

    pub fn dir(&self, path: impl Into<PathBuf>) {
        let path = path.into();
        let mut dirs = self.inner.dirs.lock().unwrap_or_else(|e| e.into_inner());
        if !dirs.contains(&path) {
            dirs.push(path);
        }
    }

    pub fn started(&self, pid: u32) {
        let started_ms = platform::started_ms(pid);
        self.inner.leaders.lock().unwrap_or_else(|e| e.into_inner()).insert(pid, Leader { started_ms, ended_ms: None });
    }

    pub fn ended(&self, pid: u32) {
        if let Some(leader) = self.inner.leaders.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&pid) {
            leader.ended_ms = Some(now_ms());
        }
    }

    pub fn guard(&self) -> SweepGuard {
        SweepGuard(self.clone())
    }

    pub fn finish(&self) -> Vec<Value> {
        self.finish_with(&processes, &signal, &signal_group, &crate::procs::alive)
    }

    fn finish_with(&self, table: &dyn Fn() -> Vec<Process>, kill: &dyn Fn(u32) -> Option<i32>, kill_group: &dyn Fn(u32) -> Option<i32>, alive: &dyn Fn(u32) -> bool) -> Vec<Value> {
        if self.inner.done.swap(true, Ordering::SeqCst) {
            return self.inner.record.lock().unwrap_or_else(|e| e.into_inner()).clone();
        }
        let mut found: BTreeMap<u32, Found> = BTreeMap::new();
        let deadline = Instant::now() + SWEEP_GRACE;
        for _ in 0..SWEEP_PASSES {
            let rows = table();
            let hits = self.select(&rows);
            if hits.is_empty() {
                break;
            }
            for (process, via) in &hits {
                let attempt = kill(process.pid);
                let entry = found.entry(process.pid).or_insert_with(|| Found { command: clip(&process.command), via: *via, kill: Kill::None });
                entry.kill = entry.kill.upgrade(attempt);
            }
            for id in self.killable_groups(&rows) {
                let attempt = kill_group(id);
                for member in rows.iter().filter(|p| p.pgid == id) {
                    if let Some(entry) = found.get_mut(&member.pid) {
                        entry.kill = entry.kill.upgrade(attempt);
                    }
                }
            }
            wait_gone(&found.keys().copied().collect::<Vec<_>>(), deadline, alive);
        }
        let left = table();
        let records: Vec<Value> = found
            .into_iter()
            .map(|(pid, entry)| {
                let stopped = !left.iter().any(|p| p.pid == pid && !p.zombie);
                let mut record = json!({ "pid": pid, "command": entry.command, "via": entry.via, "kill": entry.kill.word(), "stopped": stopped });
                if let Kill::Refused(errno) = entry.kill {
                    record["errno"] = json!(errno);
                }
                record
            })
            .collect();
        *self.inner.record.lock().unwrap_or_else(|e| e.into_inner()) = records.clone();
        if let Some(path) = self.inner.record_path.get() {
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::write(path, summary(&records).to_string());
        }
        records
    }

    pub fn stopped(&self) -> Value {
        summary(&self.finish())
    }

    fn dirs(&self) -> Vec<PathBuf> {
        self.inner.dirs.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn early(&self) -> u64 {
        self.inner.begun_ms.saturating_sub(EARLY_MS)
    }

    fn eligible(&self, p: &Process) -> bool {
        !p.zombie && p.pid > 1 && !p.started_ms.is_some_and(|started| started < self.early())
    }

    fn claimed_groups(&self, table: &[Process]) -> BTreeSet<u32> {
        let leaders = self.inner.leaders.lock().unwrap_or_else(|e| e.into_inner());
        let mut ours = BTreeSet::new();
        for (id, leader) in leaders.iter() {
            let members: Vec<&Process> = table.iter().filter(|p| p.pgid == *id && !p.zombie).collect();
            if members.is_empty() {
                continue;
            }
            let kept = match members.iter().find(|p| p.pid == *id) {
                Some(current) => match (leader.started_ms, current.started_ms) {
                    (Some(then), Some(now)) => then == now,
                    _ => true,
                },
                None => match leader.ended_ms {
                    Some(ended) => members.iter().any(|member| member.started_ms.is_some_and(|started| started <= ended.saturating_add(EARLY_MS))),
                    None => true,
                },
            };
            if kept {
                ours.insert(*id);
            }
        }
        ours
    }

    fn killable_groups(&self, table: &[Process]) -> BTreeSet<u32> {
        self.claimed_groups(table)
            .into_iter()
            .filter(|id| table.iter().filter(|p| p.pgid == *id).all(|p| self.eligible(p)))
            .collect()
    }

    fn live_groups(&self, table: &[Process]) -> BTreeSet<u32> {
        let leaders = self.inner.leaders.lock().unwrap_or_else(|e| e.into_inner());
        leaders
            .iter()
            .filter(|(id, leader)| table.iter().any(|p| p.pid == **id && !p.zombie && leader.started_ms.map_or(true, |then| p.started_ms == Some(then))))
            .map(|(id, _)| *id)
            .collect()
    }

    fn started_by_another_live_turn(&self, table: &[Process]) -> BTreeSet<u32> {
        let others: Vec<TurnSweep> = live_sweeps()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter_map(Weak::upgrade)
            .filter(|inner| inner.turn != self.inner.turn && !inner.done.load(Ordering::SeqCst))
            .map(|inner| Self { inner })
            .collect();
        let mut theirs = BTreeSet::new();
        for other in others {
            let marker = other.marker();
            let groups = other.live_groups(table);
            let started = |p: &Process| groups.contains(&p.pgid) || env_names(&p.env, &marker);
            loop {
                let mut grew = false;
                for p in table {
                    if theirs.contains(&p.pid) || !(started(p) || theirs.contains(&p.ppid)) {
                        continue;
                    }
                    theirs.insert(p.pid);
                    grew = true;
                }
                if !grew {
                    break;
                }
            }
        }
        theirs
    }

    fn safe_pids(&self, table: &[Process]) -> BTreeSet<u32> {
        let me = std::process::id();
        let mut safe = BTreeSet::from([me]);
        let mut cursor = me;
        loop {
            let parent = table
                .iter()
                .find(|p| p.pid == cursor)
                .map(|p| p.ppid)
                .or_else(|| (cursor == me).then(|| unsafe { libc::getppid() } as u32))
                .unwrap_or(0);
            if parent <= 1 || parent == cursor || !safe.insert(parent) {
                break;
            }
            cursor = parent;
        }
        safe
    }

    fn select(&self, table: &[Process]) -> Vec<(Process, &'static str)> {
        let safe = self.safe_pids(table);
        let safe_sids: BTreeSet<u32> = safe
            .iter()
            .filter_map(|pid| table.iter().find(|p| p.pid == *pid).and_then(|p| p.sid))
            .chain(std::iter::once(unsafe { libc::getsid(0) } as u32))
            .filter(|sid| *sid > 0)
            .collect();
        let marker = self.marker();
        let dirs = self.dirs();
        let groups = self.claimed_groups(table);
        let theirs = self.started_by_another_live_turn(table);
        let mut matched: BTreeMap<u32, &'static str> = BTreeMap::new();
        for p in table {
            if !self.eligible(p) || safe.contains(&p.pid) || theirs.contains(&p.pid) {
                continue;
            }
            let via = if groups.contains(&p.pgid) {
                "process-group"
            } else if env_names(&p.env, &marker) {
                "turn"
            } else if p.cwd.as_deref().is_some_and(|cwd| dirs.iter().any(|dir| under(cwd, dir))) {
                "cwd"
            } else {
                continue;
            };
            matched.insert(p.pid, via);
        }
        let sessions: BTreeSet<u32> = matched
            .keys()
            .filter_map(|pid| table.iter().find(|p| p.pid == *pid).and_then(|p| p.sid))
            .filter(|sid| *sid > 0 && !safe_sids.contains(sid))
            .collect();
        for p in table {
            if !matched.contains_key(&p.pid) && self.eligible(p) && !safe.contains(&p.pid) && !theirs.contains(&p.pid) && p.sid.is_some_and(|sid| sessions.contains(&sid)) {
                matched.insert(p.pid, "session");
            }
        }
        loop {
            let mut grew = false;
            for p in table {
                if matched.contains_key(&p.pid) || !self.eligible(p) || safe.contains(&p.pid) || theirs.contains(&p.pid) {
                    continue;
                }
                if matched.contains_key(&p.ppid) {
                    matched.insert(p.pid, "parent");
                    grew = true;
                }
            }
            if !grew {
                break;
            }
        }
        let mut found: Vec<(Process, &'static str)> = Vec::new();
        for p in table {
            let Some(via) = matched.get(&p.pid) else { continue };
            if found.iter().any(|(seen, _)| seen.pid == p.pid) {
                continue;
            }
            found.push((p.clone(), *via));
        }
        found
    }
}

pub struct SweepGuard(TurnSweep);

impl Drop for SweepGuard {
    fn drop(&mut self) {
        let _ = self.0.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: u32, ppid: u32, pgid: u32) -> Process {
        Process { pid, ppid, pgid, started_ms: Some(now_ms()), ..Default::default() }
    }

    fn hits(records: &[(Process, &'static str)]) -> Vec<(u32, &'static str)> {
        records.iter().map(|(p, via)| (p.pid, *via)).collect()
    }

    #[test]
    fn a_path_is_under_a_directory_by_component_not_by_name() {
        assert!(under(Path::new("/a/b/c"), Path::new("/a/b")));
        assert!(under(Path::new("/a/b"), Path::new("/a/b")));
        assert!(!under(Path::new("/a/bc"), Path::new("/a/b")));
        assert!(!under(Path::new("/a"), Path::new("/a/b")));
    }

    #[test]
    fn the_marker_is_one_word_of_the_environment() {
        assert!(env_names("PATH=/bin SANDBAR_TURN=t-1 HOME=/x", "SANDBAR_TURN=t-1"));
        assert!(!env_names("PATH=/bin SANDBAR_TURN=t-10", "SANDBAR_TURN=t-1"));
        assert!(!env_names("PATH=/bin", "SANDBAR_TURN=t-1"));
        assert_eq!(TurnSweep::new("t-1").marker(), "SANDBAR_TURN=t-1");
    }

    #[test]
    fn the_summary_counts_what_was_stopped_and_names_its_command_lines() {
        let records = vec![
            json!({"pid": 7, "command": "sh -c while :; do :; done", "via": "process-group", "kill": "sent", "stopped": true}),
            json!({"pid": 8, "command": "sh -c sleep 600", "via": "turn", "kill": "refused", "errno": 1, "stopped": false}),
        ];
        let stopped = summary(&records);
        assert_eq!(stopped["count"], json!(1), "a process the sweep could not stop is not counted as stopped: {stopped}");
        assert_eq!(stopped["commands"], json!(["sh -c while :; do :; done"]), "the command lines are the ones that were stopped: {stopped}");
        assert_eq!(stopped["found"], json!(2), "every process the sweep found stays in the record: {stopped}");
        assert_eq!(stopped["processes"], json!(records));
        assert_eq!(sentence(&stopped), "; the sweep stopped 1 process(es) the turn left: sh -c while :; do :; done");
        let refused = summary(&records[1..]);
        assert_eq!((refused["count"].clone(), refused["found"].clone()), (json!(0), json!(1)), "{refused}");
        assert!(sentence(&refused).contains("found 1 process(es)") && sentence(&refused).contains("could not stop them") && sentence(&refused).contains("sleep 600"), "{}", sentence(&refused));
        let nothing = summary(&[]);
        assert_eq!((nothing["count"].clone(), nothing["found"].clone(), nothing["commands"].clone()), (json!(0), json!(0), json!([])));
        assert_eq!(sentence(&nothing), "");
    }

    #[test]
    fn the_sweep_signals_every_process_it_selected_and_counts_what_it_stopped() {
        let sweep = TurnSweep::new("t-kill");
        let began = sweep.inner.begun_ms;
        sweep.started(900);
        sweep.ended(900);
        let table = Mutex::new(vec![
            Process { pid: 901, ppid: 1, pgid: 900, command: "sh -c while :; do :; done".into(), started_ms: Some(began + 500), ..Default::default() },
            Process { pid: 902, ppid: 1, pgid: 902, env: "SANDBAR_TURN=t-kill".into(), command: "sleep 600".into(), started_ms: Some(began + 600), ..Default::default() },
            Process { pid: 950, ppid: 1, pgid: 950, command: "someone else's job".into(), started_ms: Some(began + 700), ..Default::default() },
        ]);
        let signalled: Mutex<Vec<i64>> = Mutex::new(Vec::new());
        let rows = || table.lock().unwrap().clone();
        let kill = |pid: u32| {
            signalled.lock().unwrap().push(pid as i64);
            table.lock().unwrap().retain(|p| p.pid != pid);
            None
        };
        let kill_group = |id: u32| {
            signalled.lock().unwrap().push(-(id as i64));
            table.lock().unwrap().retain(|p| p.pgid != id);
            None
        };
        let alive = |pid: u32| table.lock().unwrap().iter().any(|p| p.pid == pid && !p.zombie);
        let records = sweep.finish_with(&rows, &kill, &kill_group, &alive);
        let signalled = signalled.lock().unwrap().clone();
        assert!(signalled.contains(&901) && signalled.contains(&902), "every process the sweep selected is signalled: {signalled:?}");
        assert!(signalled.contains(&-900), "the process group the turn started is signalled as a group: {signalled:?}");
        assert!(!signalled.contains(&950) && !signalled.contains(&-950), "a process that is not the turn's is never signalled: {signalled:?}");
        let orphan = records.iter().find(|r| r["pid"] == json!(901)).unwrap_or_else(|| panic!("the orphan init adopted is in the record: {records:?}"));
        assert_eq!((orphan["via"].clone(), orphan["kill"].clone(), orphan["stopped"].clone()), (json!("process-group"), json!("sent"), json!(true)), "{records:?}");
        let marked = records.iter().find(|r| r["pid"] == json!(902)).unwrap_or_else(|| panic!("the process that carries the turn's marker is in the record: {records:?}"));
        assert_eq!((marked["via"].clone(), marked["kill"].clone(), marked["stopped"].clone()), (json!("turn"), json!("sent"), json!(true)), "{records:?}");
        let stopped = summary(&records);
        assert_eq!((stopped["count"].clone(), stopped["found"].clone()), (json!(2), json!(2)), "{stopped}");
        assert!(!table.lock().unwrap().iter().any(|p| p.pid == 901 || p.pid == 902), "nothing the turn started is left in the table");
    }

    #[test]
    fn a_kill_the_kernel_refuses_is_recorded_and_never_counted_as_stopped() {
        let sweep = TurnSweep::new("t-refused");
        let began = sweep.inner.begun_ms;
        sweep.started(900);
        sweep.ended(900);
        let table = vec![Process { pid: 901, ppid: 1, pgid: 900, command: "sh -c while :; do :; done".into(), started_ms: Some(began + 500), ..Default::default() }];
        let signalled: Mutex<Vec<i64>> = Mutex::new(Vec::new());
        let rows = || table.clone();
        let kill = |pid: u32| {
            signalled.lock().unwrap().push(pid as i64);
            Some(libc::EPERM)
        };
        let kill_group = |id: u32| {
            signalled.lock().unwrap().push(-(id as i64));
            Some(libc::EPERM)
        };
        let alive = |_pid: u32| true;
        let records = sweep.finish_with(&rows, &kill, &kill_group, &alive);
        let signalled = signalled.lock().unwrap().clone();
        assert!(signalled.contains(&901) && signalled.contains(&-900) && signalled.iter().all(|pid| *pid == 901 || *pid == -900), "the sweep signals only what it found, again on every pass: {signalled:?}");
        assert_eq!((records[0]["kill"].clone(), records[0]["errno"].clone(), records[0]["stopped"].clone()), (json!("refused"), json!(libc::EPERM), json!(false)), "{records:?}");
        let stopped = summary(&records);
        assert_eq!((stopped["count"].clone(), stopped["found"].clone(), stopped["commands"].clone()), (json!(0), json!(1), json!([])), "a refused kill is found, not stopped: {stopped}");
        assert!(sentence(&stopped).contains("could not stop them"), "{}", sentence(&stopped));
    }

    #[test]
    fn an_orphan_in_a_group_the_turn_started_is_found_whatever_its_parent() {
        let sweep = TurnSweep::new("t-1");
        let began = sweep.inner.begun_ms;
        sweep.started(900);
        sweep.ended(900);
        let table = vec![
            Process { pid: 901, ppid: 1, pgid: 900, command: "sh -c spinner".into(), started_ms: Some(began + 500), ..Default::default() },
            Process { pid: 902, ppid: 1, pgid: 900, command: "sh -c other".into(), started_ms: Some(began + 900), ..Default::default() },
        ];
        assert_eq!(sweep.claimed_groups(&table), BTreeSet::from([900]), "a member that started before the leader ended keeps the group the turn's");
        assert_eq!(hits(&sweep.select(&table)), vec![(901, "process-group"), (902, "process-group")]);
    }

    #[test]
    fn a_group_whose_number_was_reused_after_it_ended_is_left_alone() {
        let sweep = TurnSweep::new("t-1");
        let began = sweep.inner.begun_ms;
        sweep.inner.leaders.lock().unwrap().insert(900, Leader { started_ms: Some(began), ended_ms: Some(began + 1_000) });
        let reused = vec![Process { pid: 950, ppid: 4242, pgid: 900, command: "someone else's job".into(), started_ms: Some(began + 60_000), ..Default::default() }];
        assert!(sweep.claimed_groups(&reused).is_empty(), "every member of the group started after the turn's leader ended: the number is another's now");
        assert!(sweep.select(&reused).is_empty());
        let alive = vec![Process { pid: 900, ppid: 1, pgid: 900, command: "sh -c still ours".into(), started_ms: Some(began), ..Default::default() }];
        assert_eq!(sweep.claimed_groups(&alive), BTreeSet::from([900]), "the leader itself is still the process the turn started");
        let other = vec![Process { pid: 900, ppid: 1, pgid: 900, command: "reused".into(), started_ms: Some(began + 60_000), ..Default::default() }];
        assert!(sweep.claimed_groups(&other).is_empty(), "a process that carries the number but started at another time is not the turn's leader");
    }

    #[test]
    fn a_group_with_a_member_older_than_the_turn_is_signalled_process_by_process() {
        let sweep = TurnSweep::new("t-1");
        let began = sweep.inner.begun_ms;
        sweep.started(900);
        let table = vec![
            process(901, 1, 900),
            Process { pid: 902, ppid: 1, pgid: 900, started_ms: Some(began - 600_000), ..Default::default() },
        ];
        assert_eq!(sweep.claimed_groups(&table), BTreeSet::from([900]));
        assert!(sweep.killable_groups(&table).is_empty(), "the whole group is not signalled when one of its members is older than the turn");
        assert_eq!(hits(&sweep.select(&table)), vec![(901, "process-group")], "the turn's own member is still found");
    }

    #[test]
    fn the_marker_the_directories_and_the_parent_chain_are_the_turns_identity() {
        let sweep = TurnSweep::new("t-1");
        sweep.dir("/work/task-1");
        let began = sweep.inner.begun_ms;
        let table = vec![
            Process { pid: 100, ppid: 1, pgid: 100, env: "PATH=/bin SANDBAR_TURN=t-1".into(), started_ms: Some(began + 10), ..Default::default() },
            Process { pid: 101, ppid: 1, pgid: 101, cwd: Some(PathBuf::from("/work/task-1/run")), started_ms: Some(began + 10), ..Default::default() },
            Process { pid: 103, ppid: 100, pgid: 103, started_ms: Some(began + 20), ..Default::default() },
            Process { pid: 104, ppid: 1, pgid: 104, env: "SANDBAR_TURN=another-turn".into(), cwd: Some(PathBuf::from("/elsewhere")), started_ms: Some(began + 10), ..Default::default() },
            Process { pid: 105, ppid: 1, pgid: 105, cwd: Some(PathBuf::from("/work/task-10")), started_ms: Some(began + 10), ..Default::default() },
            Process { pid: 106, ppid: 1, pgid: 106, cwd: Some(PathBuf::from("/work/task-1")), started_ms: Some(began - 60_000), ..Default::default() },
            Process { pid: 107, ppid: 1, pgid: 107, cwd: Some(PathBuf::from("/work/task-1")), started_ms: Some(began + 10), zombie: true, ..Default::default() },
            Process { pid: 108, ppid: 1, pgid: 108, command: "sh /work/task-1/scripts/spin.sh".into(), started_ms: Some(began + 10), ..Default::default() },
        ];
        assert_eq!(
            hits(&sweep.select(&table)),
            vec![(100, "turn"), (101, "cwd"), (103, "parent")],
            "another turn's marker, a sibling directory, a process older than the turn, a zombie and a command line that merely names a path are not the turn's"
        );
    }

    #[test]
    fn a_session_the_turn_started_is_its_own_and_a_session_of_ours_is_not() {
        let sweep = TurnSweep::new("t-1");
        let began = sweep.inner.begun_ms;
        let mine = unsafe { libc::getsid(0) } as u32;
        let table = vec![
            Process { pid: 300, ppid: 1, pgid: 300, sid: Some(77_000), env: "SANDBAR_TURN=t-1".into(), started_ms: Some(began + 10), ..Default::default() },
            Process { pid: 301, ppid: 1, pgid: 301, sid: Some(77_000), started_ms: Some(began + 20), ..Default::default() },
            Process { pid: 302, ppid: 1, pgid: 302, sid: Some(mine), env: "SANDBAR_TURN=t-1".into(), started_ms: Some(began + 10), ..Default::default() },
            Process { pid: 303, ppid: 1, pgid: 303, sid: Some(mine), started_ms: Some(began + 20), ..Default::default() },
        ];
        assert_eq!(
            hits(&sweep.select(&table)),
            vec![(300, "turn"), (301, "session"), (302, "turn")],
            "a process of the session the turn created is the turn's; one of our own session is found only by its own identity"
        );
    }

    #[test]
    fn a_sweep_leaves_alone_what_another_living_turn_owns_even_under_its_own_directory() {
        let mine = TurnSweep::new("t-owner");
        mine.dir("/work/task-1");
        let theirs = TurnSweep::new("t-other-owner");
        let began = mine.inner.begun_ms;
        let leader = began + 500;
        theirs.inner.leaders.lock().unwrap_or_else(|e| e.into_inner()).insert(8_000_000, Leader { started_ms: Some(leader), ended_ms: None });
        let marker = theirs.marker();
        assert_eq!(marker, "SANDBAR_TURN=t-other-owner");
        assert_eq!(platform::started_ms(8_000_010), None, "no process holds the second leader's number, so its start time could not be read when it was registered");
        theirs.started(8_000_010);
        let table = vec![
            Process { pid: 8_000_010, ppid: 1, pgid: 8_000_010, command: "a leader whose start time was not read".into(), cwd: Some(PathBuf::from("/work/task-1")), started_ms: Some(began + 850), ..Default::default() },
            Process { pid: 8_000_011, ppid: 8_000_010, pgid: 8_000_010, command: "its child".into(), cwd: Some(PathBuf::from("/work/task-1")), started_ms: Some(began + 850), ..Default::default() },
            Process { pid: 8_000_000, ppid: 1, pgid: 8_000_000, command: "sh -c sh verify.sh --process-table".into(), cwd: Some(PathBuf::from("/work/task-1")), env: marker.clone(), started_ms: Some(leader), ..Default::default() },
            Process { pid: 8_000_001, ppid: 8_000_000, pgid: 8_000_000, command: "cargo test".into(), cwd: Some(PathBuf::from("/work/task-1")), env: marker.clone(), started_ms: Some(began + 600), ..Default::default() },
            Process { pid: 8_000_002, ppid: 1, pgid: 8_000_002, command: "a command that left its group".into(), cwd: Some(PathBuf::from("/work/task-1")), env: marker.clone(), started_ms: Some(began + 700), ..Default::default() },
            Process { pid: 8_000_003, ppid: 8_000_002, pgid: 8_000_002, command: "its child, elsewhere".into(), cwd: Some(PathBuf::from("/elsewhere")), started_ms: Some(began + 800), ..Default::default() },
            Process { pid: 8_000_006, ppid: 1, pgid: 8_000_000, command: "in the other turn's group, its environment unreadable".into(), cwd: Some(PathBuf::from("/elsewhere")), started_ms: Some(began + 800), ..Default::default() },
            Process { pid: 8_000_004, ppid: 1, pgid: 8_000_004, command: "the sweep's own".into(), cwd: Some(PathBuf::from("/work/task-1")), env: mine.marker(), started_ms: Some(began + 900), ..Default::default() },
            Process { pid: 8_000_005, ppid: 1, pgid: 8_000_005, command: "nobody's, under the directory".into(), cwd: Some(PathBuf::from("/work/task-1")), started_ms: Some(began + 900), ..Default::default() },
        ];
        assert_eq!(
            hits(&mine.select(&table)),
            vec![(8_000_004, "turn"), (8_000_005, "cwd")],
            "a process the other living turn started, by its group, its marker or its parent chain is left alone even under the sweep's own directory; the sweep's own and nobody's are still found"
        );
        let _ = theirs.finish_with(&|| Vec::new(), &|_| None, &|_| None, &|_| true);
        assert_eq!(
            hits(&mine.select(&table)),
            vec![(8_000_010, "cwd"), (8_000_011, "cwd"), (8_000_000, "cwd"), (8_000_001, "cwd"), (8_000_002, "cwd"), (8_000_003, "parent"), (8_000_004, "turn"), (8_000_005, "cwd")],
            "once the other turn has swept, what it left under the directory is the next sweep's to stop"
        );
    }

    #[test]
    fn the_sweep_never_picks_itself_or_what_started_it() {
        let sweep = TurnSweep::new("t-1");
        sweep.dir("/work/task-1");
        let me = std::process::id();
        let parent = unsafe { libc::getppid() } as u32;
        let began = sweep.inner.begun_ms;
        let table = vec![
            Process { pid: me, ppid: parent, pgid: me, sid: Some(unsafe { libc::getsid(0) } as u32), cwd: Some(PathBuf::from("/work/task-1")), env: "SANDBAR_TURN=t-1".into(), started_ms: Some(began + 10), ..Default::default() },
            Process { pid: parent, ppid: 1, pgid: parent, cwd: Some(PathBuf::from("/work/task-1")), env: "SANDBAR_TURN=t-1".into(), started_ms: Some(began + 10), ..Default::default() },
            process(200, 1, 200),
            Process { pid: 200, ppid: 1, pgid: 200, cwd: Some(PathBuf::from("/work/task-1")), started_ms: Some(began + 10), ..Default::default() },
        ];
        let found: Vec<u32> = sweep.select(&table).into_iter().map(|(p, _)| p.pid).collect();
        assert_eq!(found.iter().filter(|pid| **pid == 200).count(), 1, "the task's own process is found once: {found:?}");
        assert!(!found.contains(&me) && !found.contains(&parent), "the sweep and what started it are never picked: {found:?}");
    }

    #[test]
    fn the_process_table_names_every_process_with_its_group_and_its_start() {
        let table = processes();
        assert!(!table.is_empty(), "the process table is readable on this host");
        let me = std::process::id();
        let own = table.iter().find(|p| p.pid == me).unwrap_or_else(|| panic!("the sweep's own process is in the table of {} processes", table.len()));
        assert_eq!(own.pgid, unsafe { libc::getpgid(0) } as u32, "{own:?}");
        assert!(own.started_ms.is_some_and(|started| started > 0 && started <= now_ms()), "{own:?}");
        let exe = std::env::current_exe().expect("the test binary has a path");
        let name = exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        assert!(own.command.contains(&name), "the command line is read: {own:?}");
        assert!(table.iter().all(|p| p.pid > 0), "every row names a pid");
    }

    struct Orphan(u32);

    impl Drop for Orphan {
        fn drop(&mut self) {
            let _ = signal(self.0);
            let _ = signal_group(self.0);
        }
    }

    fn signal_answer() -> Option<i32> {
        use std::os::unix::process::CommandExt as _;
        static ANSWER: std::sync::OnceLock<Option<i32>> = std::sync::OnceLock::new();
        *ANSWER.get_or_init(|| {
            let mut child = std::process::Command::new("/bin/bash").args(["-c", "sleep 5"]).process_group(0).spawn().expect("bash runs");
            let group = signal_group(child.id());
            let direct = signal(child.id());
            let answer = if group.is_none() || direct.is_none() { None } else { direct };
            if answer.is_none() {
                let _ = child.wait();
            }
            answer
        })
    }

    fn gone(pid: u32) -> bool {
        for _ in 0..200 {
            if processes().iter().all(|p| p.pid != pid || p.zombie) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        false
    }

    #[test]
    fn a_detached_process_whose_parent_died_is_stopped_and_recorded() {
        use std::os::unix::process::CommandExt as _;
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("spinner.pid");
        let record = dir.path().join("processes-stopped.json");
        let turn = format!("t-orphan-{}", std::process::id());
        let sweep = TurnSweep::new(&turn).record_at(&record);
        sweep.dir(dir.path().to_path_buf());
        let mut child = std::process::Command::new("/bin/bash")
            .arg("-c")
            .arg(format!("set -m; (i=0; while [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done) & echo $! > '{}'", pid_file.display()))
            .env(TURN_VAR, &turn)
            .current_dir(dir.path())
            .process_group(0)
            .spawn()
            .expect("bash runs");
        let leader = child.id();
        sweep.started(leader);
        let _ = child.wait();
        sweep.ended(leader);
        let spinner: u32 = fs::read_to_string(&pid_file).expect("the command wrote its spinner's pid").trim().parse().expect("a pid");
        let _orphan = Orphan(spinner);
        let mut outlived = false;
        for _ in 0..250 {
            if processes().iter().any(|p| p.pid == spinner && p.ppid != leader) {
                outlived = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(outlived, "the spinner outlived the command that started it");
        let records = sweep.finish();
        let spinner_record = records.iter().find(|r| r["pid"].as_u64() == Some(spinner as u64)).unwrap_or_else(|| panic!("the sweep found the spinner the turn started: {records:?}"));
        assert_ne!(spinner_record["kill"], json!("none"), "the sweep sent SIGKILL to the spinner it found: {records:?}");
        let written: Value = serde_json::from_str(&fs::read_to_string(&record).unwrap()).unwrap();
        assert!(written["found"].as_u64().is_some_and(|found| found >= 1), "{written}");
        if signal_answer().is_none() || spinner_record["stopped"] == json!(true) {
            assert_eq!(spinner_record["stopped"], json!(true), "the record says the spinner was stopped: {records:?}");
            assert!(written["count"].as_u64().is_some_and(|count| count >= 1), "{written}");
            assert!(written["commands"].as_array().is_some_and(|c| c.iter().any(|c| c.as_str().is_some_and(|s| s.contains("while")))), "{written}");
            assert!(gone(spinner), "the spinner is gone: {records:?}");
        } else {
            assert_eq!(spinner_record["kill"], json!("refused"), "the environment refused the sweep's kill; the sweep did not skip it: {records:?}");
            assert_eq!(spinner_record["errno"], json!(signal_answer().expect("the probe was refused")), "the refusal is the one this environment gives every signal: {records:?}");
            assert!(processes().iter().any(|p| p.pid == spinner && !p.zombie), "the record is honest: a process the environment would not let the sweep signal is still running");
            eprintln!("note: this environment refuses to signal its children (errno {:?}); the sweep sent SIGKILL to the spinner and the kernel refused it, so the spinner could not be gone here", signal_answer());
        }
    }

    #[test]
    fn a_sweep_leaves_the_command_of_a_later_living_turn_in_the_same_directory_alone() {
        use std::os::unix::process::CommandExt as _;
        let dir = tempfile::tempdir().unwrap();
        let first = TurnSweep::new(&format!("t-first-{}", std::process::id()));
        first.dir(dir.path().to_path_buf());
        let _first = first.guard();
        let second = TurnSweep::new(&format!("t-second-{}", std::process::id()));
        let _second = second.guard();
        let command = std::process::Command::new("/bin/bash")
            .args(["-c", "i=0; while [ $i -lt 200 ]; do sleep 0.1; i=$((i+1)); done"])
            .current_dir(dir.path())
            .env(TURN_VAR, second.turn())
            .process_group(0)
            .spawn()
            .expect("bash runs");
        let pid = command.id();
        second.started(pid);
        let records = first.finish();
        assert!(records.is_empty(), "the first sweep claims nothing of a turn that is still running in the same directory: {records:?}");
        assert!(processes().iter().any(|p| p.pid == pid && !p.zombie), "the later turn's command is still running");
        let records = second.finish();
        let own = records.iter().find(|r| r["pid"].as_u64() == Some(pid as u64)).unwrap_or_else(|| panic!("the turn that started the command is the one that stops it: {records:?}"));
        assert_ne!(own["kill"], json!("none"), "the second sweep signalled its own command: {records:?}");
        if signal_answer().is_none() || own["stopped"] == json!(true) {
            assert_eq!(own["stopped"], json!(true), "the record says the command was stopped: {records:?}");
            assert!(gone(pid), "the command is gone: {records:?}");
        } else {
            eprintln!("note: this environment refuses to signal its children (errno {:?}); the second sweep sent SIGKILL to its own command and the kernel refused it", signal_answer());
        }
    }

    #[test]
    fn a_finished_sweep_records_nothing_twice_and_writes_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("processes-stopped.json");
        let sweep = TurnSweep::new("t-none").record_at(&path);
        let first = sweep.finish();
        assert!(first.is_empty(), "a turn that started nothing stops nothing: {first:?}");
        assert_eq!(sweep.finish(), first, "a second finish reports what the first stopped");
        assert_eq!(sweep.stopped()["count"], json!(0));
        let written: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(written["count"], json!(0));
        assert_eq!(written["found"], json!(0));
        assert_eq!(written["commands"], json!([]));
    }

    #[test]
    fn a_guard_sweeps_when_its_scope_ends() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("processes-stopped.json");
        let sweep = TurnSweep::new("t-guard").record_at(&path);
        {
            let _guard = sweep.guard();
        }
        assert!(path.is_file(), "the guard swept when the scope ended");
        assert_eq!(sweep.stopped()["count"], json!(0));
    }
}
