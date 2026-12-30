#![allow(unreachable_pub)]
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

pub const CACHE_SIZE_CAP: &str = "30G";

pub const IDLE_TIMEOUT_S: u64 = 900;
pub const START_TIMEOUT_S: u64 = 5;

pub const WRAPPER: &str = "sccache";
pub const WRAPPER_ENV: &str = "SANDBAR_SCCACHE";

pub const DIR_ENV: &str = "SANDBAR_SCCACHE_DIR";
pub const SERVER_STATE: &str = "server.state";

pub const SERVER_LOG: &str = "server.log";
pub const ATTACHED_DIR: &str = "attached";

pub const LEASE_MAX_AGE_S: u64 = 24 * 60 * 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildCache {
    pub dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrapper: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub basedir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl BuildCache {
    pub fn dir_for(data_dir: &Path) -> PathBuf {
        data_dir.join("cache").join("sccache")
    }

    pub fn configured(data_dir: &Path) -> Self {
        let dir = match std::env::var_os(DIR_ENV).filter(|v| !v.is_empty()) {
            Some(d) => PathBuf::from(d),
            None => Self::dir_for(data_dir),
        };
        Self { dir: dir.to_string_lossy().into_owned(), wrapper: None, basedir: None, note: None }
    }

    pub fn basedirs(mut self, dirs: Option<String>) -> Self {
        self.basedir = dirs;
        self
    }

    pub fn dir(&self) -> PathBuf {
        PathBuf::from(&self.dir)
    }

    pub fn wrapped(&self) -> bool {
        self.wrapper.is_some()
    }

    pub fn env(&self) -> Vec<(String, String)> {
        let Some(wrapper) = &self.wrapper else { return Vec::new() };
        let mut env = vec![
            ("RUSTC_WRAPPER".into(), wrapper.clone()),
            ("SCCACHE_DIR".into(), self.dir.clone()),
            ("SCCACHE_CACHE_SIZE".into(), CACHE_SIZE_CAP.into()),
            ("SCCACHE_IDLE_TIMEOUT".into(), IDLE_TIMEOUT_S.to_string()),
            ("SCCACHE_SERVER_UDS".into(), self.socket().to_string_lossy().into_owned()),
            ("SCCACHE_IGNORE_SERVER_IO_ERROR".into(), "1".into()),
            ("CARGO_INCREMENTAL".into(), "0".into()),
        ];
        if let Some(base) = &self.basedir {
            env.push(("SCCACHE_BASEDIRS".into(), base.clone()));
        }
        env
    }

    pub fn socket(&self) -> PathBuf {
        self.dir().join("server.sock")
    }

    pub fn tmp(&self) -> PathBuf {
        self.dir().join("tmp")
    }

    pub fn describe(&self) -> String {
        match &self.wrapper {
            Some(wrapper) => {
                let mut parts = vec![format!("cache {}", self.dir)];
                match &self.note {
                    Some(note) => parts.push(note.clone()),
                    None => parts.push(format!("server {}", self.socket().display())),
                }
                if let Some(base) = &self.basedir {
                    parts.push(format!("base {base}"));
                }
                parts.push(format!("{CACHE_SIZE_CAP} cap"));
                parts.push(format!("{IDLE_TIMEOUT_S} s idle"));
                parts.push("CARGO_INCREMENTAL=0".to_owned());
                format!("sccache {wrapper} ({})", parts.join(", "))
            }
            None => self.note.clone().unwrap_or_else(|| format!("sccache unavailable; built with plain rustc (cache {})", self.dir)),
        }
    }
}

pub fn target_basedirs(worktrees: &[PathBuf]) -> Option<String> {
    let mut dirs: Vec<String> = Vec::new();
    for worktree in worktrees {
        for dir in [worktree.join("target"), worktree.join("ui/target")] {
            let dir = dir.to_string_lossy().into_owned();
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
    }
    (!dirs.is_empty()).then(|| dirs.join(":"))
}

fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    path.is_file() && std::fs::metadata(path).map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

pub fn find_wrapper_in(explicit: Option<&Path>, exe_dir: Option<&Path>, path: Option<&OsString>) -> Option<PathBuf> {
    if let Some(p) = explicit.filter(|p| executable(p)) {
        return Some(p.to_path_buf());
    }
    if let Some(dir) = exe_dir {
        let beside = dir.join(WRAPPER);
        if executable(&beside) {
            return Some(beside);
        }
    }
    let path = path?;
    std::env::split_paths(path).map(|dir| dir.join(WRAPPER)).find(|p| executable(p))
}

pub fn find_wrapper() -> Option<PathBuf> {
    let explicit = std::env::var_os(WRAPPER_ENV).filter(|v| !v.is_empty()).map(PathBuf::from);
    let exe_dir = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf));
    find_wrapper_in(explicit.as_deref(), exe_dir.as_deref(), std::env::var_os("PATH").as_ref())
}

fn clip(text: &str) -> String {
    let line = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    line.chars().take(300).collect()
}

fn server_reachable(cache: &BuildCache) -> bool {
    std::os::unix::net::UnixStream::connect(cache.socket()).is_ok()
}

#[derive(Debug, Default, Clone)]
struct ServerRecord {
    socket: String,
    inode: u64,
    tmpdir: String,
    home: String,
    pinned: String,
}

fn environment(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| "unset".to_owned())
}

fn record_path(cache: &BuildCache) -> PathBuf {
    cache.dir().join(SERVER_STATE)
}

fn socket_inode(socket: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::metadata(socket).ok().map(|m| m.ino())
}

fn recorded_field<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let prefix = format!("{name}=");
    text.lines().find_map(|line| line.strip_prefix(prefix.as_str()))
}

fn server_record(cache: &BuildCache) -> Option<ServerRecord> {
    let text = std::fs::read_to_string(record_path(cache)).ok()?;
    Some(ServerRecord {
        socket: recorded_field(&text, "socket")?.to_owned(),
        inode: recorded_field(&text, "inode")?.parse().ok()?,
        tmpdir: recorded_field(&text, "tmpdir")?.to_owned(),
        home: recorded_field(&text, "home")?.to_owned(),
        pinned: recorded_field(&text, "pinned")?.to_owned(),
    })
}

fn server_is_ours(cache: &BuildCache) -> bool {
    let Some(record) = server_record(cache) else { return false };
    record.socket == cache.socket().to_string_lossy()
        && Some(record.inode) == socket_inode(&cache.socket())
        && record.home == environment("HOME")
        && record.pinned == cache.tmp().to_string_lossy()
}

fn record_server(cache: &BuildCache) -> Result<(), String> {
    record_server_pinned(cache, &cache.tmp())
}

fn record_server_pinned(cache: &BuildCache, pinned: &Path) -> Result<(), String> {
    let socket = cache.socket();
    let Some(inode) = socket_inode(&socket) else {
        return Err(format!("{} answers but no socket is there to record", socket.display()));
    };
    let text = format!(
        "socket={}\ninode={inode}\ntmpdir={}\nhome={}\npinned={}\n",
        socket.display(),
        environment("TMPDIR"),
        environment("HOME"),
        pinned.display()
    );
    std::fs::create_dir_all(cache.dir()).map_err(|e| format!("cannot create the cache directory {}: {e}", cache.dir))?;
    let path = record_path(cache);
    let staging = path.with_extension(format!("state.{}", std::process::id()));
    std::fs::write(&staging, text).map_err(|e| format!("cannot write {}: {e}", staging.display()))?;
    std::fs::rename(&staging, &path).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn start_server_within(wrapper: &Path, cache: &BuildCache, within: Duration) -> Result<(), String> {
    if server_reachable(cache) {
        return Ok(());
    }
    std::fs::create_dir_all(cache.dir()).map_err(|e| format!("cannot create the cache directory {}: {e}", cache.dir))?;
    let log = cache.dir().join(format!(".server-start-{}.log", std::process::id()));
    let out = std::fs::File::create(&log).map_err(|e| format!("cannot create {}: {e}", log.display()))?;
    let err = out.try_clone().map_err(|e| format!("cannot create the server log: {e}"))?;
    let mut command = Command::new(wrapper);
    command.arg("--start-server").stdin(Stdio::null()).stdout(Stdio::from(out)).stderr(Stdio::from(err));
    for (k, v) in cache.env() {
        if k != "RUSTC_WRAPPER" && k != "CARGO_INCREMENTAL" {
            command.env(k, v);
        }
    }
    command.env("TMPDIR", cache.tmp());
    let own_log = cache.dir().join(SERVER_LOG);
    let _ = std::fs::write(&own_log, b"");
    command.env("SCCACHE_ERROR_LOG", &own_log).env("SCCACHE_LOG", "info");
    let mut child = command.spawn().map_err(|e| format!("cannot run {} --start-server: {e}", wrapper.display()))?;
    let deadline = Instant::now() + within;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let said = std::fs::read_to_string(&log).unwrap_or_default();
                let _ = std::fs::remove_file(&log);
                if status.success() || server_reachable(cache) {
                    return Ok(());
                }
                let said = said.trim();
                if said.is_empty() {
                    return Err(format!("`{} --start-server` exited {}", wrapper.display(), status.code().unwrap_or(-1)));
                }
                return Err(format!("`{} --start-server` exited {}: {}", wrapper.display(), status.code().unwrap_or(-1), clip(said)));
            }
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let gone_by = Instant::now() + Duration::from_secs(2);
                while child.try_wait().ok().flatten().is_none() && Instant::now() < gone_by {
                    std::thread::sleep(Duration::from_millis(50));
                }
                let said = std::fs::read_to_string(&log).unwrap_or_default();
                let _ = std::fs::remove_file(&log);
                if server_reachable(cache) {
                    return Ok(());
                }
                let said = said.trim();
                return Err(match said.is_empty() {
                    true => format!("`{} --start-server` did not answer within {} s", wrapper.display(), within.as_secs()),
                    false => format!("`{} --start-server` did not answer within {} s: {}", wrapper.display(), within.as_secs(), clip(said)),
                });
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                let _ = std::fs::remove_file(&log);
                return Err(format!("cannot watch `{} --start-server`: {e}", wrapper.display()));
            }
        }
    }
}

pub fn detect(data_dir: &Path, basedirs: Option<String>) -> BuildCache {
    detect_dir(BuildCache::configured(data_dir).basedirs(basedirs), find_wrapper())
}

/// The cache as a sandboxed client may use it, without starting anything: the wrapper and the
/// directory, when a wrapper exists and the daemon's socket is there to reach. It never starts
/// or replaces a server — a caller that must not own the cache uses this. A client that finds
/// no daemon builds plain, which is the fallback, not a failure.
pub fn client_only(data_dir: &Path) -> Option<BuildCache> {
    let wrapper = find_wrapper()?;
    let cache = BuildCache::configured(data_dir);
    cache.socket().exists().then(|| BuildCache { dir: cache.dir.clone(), wrapper: Some(wrapper.to_string_lossy().into_owned()), basedir: None, note: None })
}

pub fn detect_with(data_dir: &Path, wrapper: Option<PathBuf>, basedirs: Option<String>) -> BuildCache {
    detect_dir(BuildCache { dir: BuildCache::dir_for(data_dir).to_string_lossy().into_owned(), wrapper: None, basedir: None, note: None }.basedirs(basedirs), wrapper)
}

pub fn with_sharing(mut cache: BuildCache) -> BuildCache {
    let shared = if cache.wrapped() { sharing(&cache) } else { String::new() };
    if !shared.is_empty() {
        cache.note = Some(format!("{}{shared}", cache.note.clone().unwrap_or_default()));
    }
    cache
}

pub fn attach(data_dir: &Path, basedirs: Option<String>) -> BuildCache {
    attach_dir(BuildCache::configured(data_dir).basedirs(basedirs), find_wrapper())
}

fn attach_dir(mut cache: BuildCache, wrapper: Option<PathBuf>) -> BuildCache {
    let Some(wrapper) = wrapper else {
        cache.note = Some(format!(
            "sccache is not on this host (no ${WRAPPER_ENV}, no {WRAPPER} beside the control plane, none on PATH); the cache was skipped and the build uses plain rustc (cache would be {}, server socket {})",
            cache.dir,
            cache.socket().display()
        ));
        return cache;
    };
    if server_reachable(&cache) {
        cache.wrapper = Some(wrapper.to_string_lossy().into_owned());
        cache.note = Some(format!("attached to the daemon the control plane owns on {}; this run starts none", cache.socket().display()));
    } else {
        cache.note = Some(format!(
            "the control plane's daemon does not answer on {}; the cache was skipped and the build uses plain rustc (cache {})",
            cache.socket().display(),
            cache.dir
        ));
    }
    cache
}

pub fn sharing(cache: &BuildCache) -> String {
    let attached = attached_runs(cache).len();
    if attached > 1 { format!("; {attached} measurings share it") } else { String::new() }
}

fn ensure_server_within(wrapper: &Path, cache: &BuildCache, within: Duration) -> Result<String, String> {
    let socket = cache.socket().display().to_string();
    let pinned = cache.tmp().display().to_string();
    let record = server_record(cache);
    let shared = sharing(cache);
    if server_reachable(cache) {
        if let Some(r) = record.as_ref().filter(|r| !Path::new(&r.pinned).is_dir()) {
            let gone = Path::new(&r.pinned);
            if !gone.as_os_str().is_empty() {
                std::fs::create_dir_all(gone).map_err(|e| format!("cannot re-create the recorded temporary directory {}: {e}", gone.display()))?;
            }
            std::fs::create_dir_all(cache.tmp()).map_err(|e| format!("cannot re-create the cache's temporary directory {pinned}: {e}"))?;
            let pin = if gone.as_os_str().is_empty() { cache.tmp() } else { gone.to_path_buf() };
            let recorded = recorded_pinned(cache, &pin);
            return Ok(format!(
                "kept the answering server on {socket} whose recorded temporary directory {} was gone; re-created it and kept it as the recorded pin rather than stopping a server builds may be attached to{shared}{recorded}",
                gone.display()
            ));
        }
        if server_is_ours(cache) {
            return Ok(format!("reused the server this environment started on {socket}, with its TMPDIR pinned to {pinned}{shared}"));
        }
        let recorded_pin = record.as_ref().map(|r| r.pinned.as_str()).unwrap_or("");
        let kept = match &record {
            Some(record) => format!(
                "kept the answering server on {socket} another process attested (its record names TMPDIR {} and HOME {}; this process runs with TMPDIR {} and HOME {})",
                record.tmpdir,
                record.home,
                environment("TMPDIR"),
                environment("HOME")
            ),
            None => format!("kept the answering server on {socket}, which had no record (this process runs with TMPDIR {} and HOME {})", environment("TMPDIR"), environment("HOME")),
        };
        if record.is_none() || recorded_pin == pinned.as_str() {
            return Ok(format!("{kept} and attested it to this cache's TMPDIR pin {pinned}{shared}{}", recorded(cache)));
        }
        return Ok(format!("{kept}; its daemon keeps the TMPDIR it was started with ({recorded_pin}){shared}"));
    }
    let socket_there = cache.socket().exists();
    if socket_there {
        let _ = std::fs::remove_file(cache.socket());
    }
    start_server_within(wrapper, cache, within)?;
    let fresh = match (record, socket_there) {
        (Some(record), true) => format!(
            "replaced a server this cache did not start (its record names TMPDIR {} and HOME {}; this process runs with TMPDIR {} and HOME {}); a server this cache starts has its TMPDIR pinned to {pinned}",
            record.tmpdir,
            record.home,
            environment("TMPDIR"),
            environment("HOME")
        ),
        (None, true) => format!(
            "replaced the socket on {socket} that nothing answered on (this cache has no record of a live server there); this process runs with TMPDIR {} and HOME {}; a server this cache starts has its TMPDIR pinned to {pinned}",
            environment("TMPDIR"),
            environment("HOME")
        ),
        (_, false) => format!("started a fresh server on {socket} with its TMPDIR pinned to {pinned}"),
    };
    Ok(format!("{fresh}{}", recorded(cache)))
}

pub struct Attachment {
    file: PathBuf,
}

impl Drop for Attachment {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
    }
}

fn attached_dir(cache: &BuildCache) -> PathBuf {
    cache.dir().join(ATTACHED_DIR)
}

fn attached_runs(cache: &BuildCache) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(attached_dir(cache)).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "attached")).collect::<Vec<_>>();
    entries.into_iter().filter(|p| lease_alive(p)).collect()
}

fn lease_alive(path: &Path) -> bool {
    let Some(pid) = path.file_stem().and_then(|s| s.to_str()).and_then(|s| s.split('-').next()).and_then(|s| s.parse::<u32>().ok()) else { return false };
    let Ok(modified) = std::fs::metadata(path).and_then(|m| m.modified()) else { return false };
    let fresh = modified.elapsed().map(|age| age < Duration::from_secs(LEASE_MAX_AGE_S)).unwrap_or(true);
    fresh && crate::procs::alive(pid)
}

pub fn attach_lease(cache: &BuildCache) -> Option<Attachment> {
    static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = attached_dir(cache);
    std::fs::create_dir_all(&dir).ok()?;
    let file = dir.join(format!("{}-{serial}.attached", std::process::id()));
    std::fs::write(&file, b"").ok()?;
    Some(Attachment { file })
}

fn recorded(cache: &BuildCache) -> String {
    match record_server(cache) {
        Ok(()) => String::new(),
        Err(e) => format!("; the server itself is in use but the record of it could not be written ({e}), so the next probe will not recognise it and will start another"),
    }
}

fn recorded_pinned(cache: &BuildCache, pin: &Path) -> String {
    match record_server_pinned(cache, pin) {
        Ok(()) => String::new(),
        Err(e) => format!("; the server itself is in use but the record of it could not be written ({e}), so the next probe will not recognise it and will start another"),
    }
}

fn detect_dir(cache: BuildCache, wrapper: Option<PathBuf>) -> BuildCache {
    detect_dir_within(cache, wrapper, Duration::from_secs(START_TIMEOUT_S))
}

fn detect_dir_within(mut cache: BuildCache, wrapper: Option<PathBuf>, within: Duration) -> BuildCache {
    let Some(wrapper) = wrapper else {
        cache.note = Some(format!(
            "sccache is not on this host (no ${WRAPPER_ENV}, no {WRAPPER} beside the control plane, none on PATH); the cache was skipped and the build uses plain rustc (cache would be {}, server socket {})",
            cache.dir,
            cache.socket().display()
        ));
        return cache;
    };
    if let Err(e) = std::fs::create_dir_all(cache.tmp()) {
        cache.note = Some(format!(
            "cannot create the cache's temporary directory {} ({e}); the cache was skipped: the build uses plain rustc and no shared cache (cache {}, server socket {})",
            cache.tmp().display(),
            cache.dir,
            cache.socket().display()
        ));
        return cache;
    }
    cache.wrapper = Some(wrapper.to_string_lossy().into_owned());
    match ensure_server_within(&wrapper, &cache, within) {
        Ok(reason) => {
            cache.note = Some(format!("server {}: {reason}", cache.socket().display()));
        }
        Err(why) => {
            cache.wrapper = None;
            cache.note = Some(format!("{why}; the cache was skipped: the build uses plain rustc and no shared cache (cache {}, server socket {})", cache.dir, cache.socket().display()));
        }
    }
    cache
}

#[cfg(test)]
mod tests {
    /// The tests here start and stop one shared sccache server — a port, a socket, a record file —
    /// so two at once step on each other (261209: five of them failed in a parallel run and passed
    /// one at a time). They take this in turn.
    fn serial() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sandbar-build-cache-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let p = dir.join(name);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&p, body).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    fn logging_wrapper(d: &Path, log: &Path) -> PathBuf {
        script(d, "sccache", &format!("#!/bin/sh\nprintf '%s TMPDIR=%s UDS=%s DIR=%s\\n' \"$*\" \"$TMPDIR\" \"$SCCACHE_SERVER_UDS\" \"$SCCACHE_DIR\" >> '{}'\nexit 0\n", log.display()))
    }

    fn short(tag: &str) -> PathBuf {
        let dir = PathBuf::from("target").join(format!("sc-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    const PROMPT_WITHIN: Duration = Duration::from_secs(60);

    fn detect_in(dir: &Path, wrapper: PathBuf) -> BuildCache {
        detect_dir_within(BuildCache { dir: dir.to_string_lossy().into_owned(), wrapper: None, basedir: None, note: None }, Some(wrapper), PROMPT_WITHIN)
    }

    fn detect_promptly(data_dir: &Path, wrapper: PathBuf) -> BuildCache {
        detect_dir_within(BuildCache { dir: BuildCache::dir_for(data_dir).to_string_lossy().into_owned(), wrapper: None, basedir: None, note: None }, Some(wrapper), PROMPT_WITHIN)
    }

    fn write_record(cache: &BuildCache, tmpdir: &str, home: &str) {
        let inode = socket_inode(&cache.socket()).unwrap();
        let text = format!("socket={}\ninode={inode}\ntmpdir={tmpdir}\nhome={home}\npinned={}\n", cache.socket().display(), cache.tmp().display());
        std::fs::write(record_path(cache), text).unwrap();
    }

    #[test]
    fn the_cache_lives_under_the_data_directory_and_is_bounded() {
        let _serial = serial();
        let home = Path::new("/data/sandbar");
        assert_eq!(BuildCache::dir_for(home), Path::new("/data/sandbar/cache/sccache"));
        let cache = BuildCache { dir: "/data/sandbar/cache/sccache".into(), wrapper: Some("/opt/sccache".into()), basedir: Some("/data/sandbar/target:/data/sandbar/ui/target".into()), note: None };
        assert_eq!(cache.socket(), Path::new("/data/sandbar/cache/sccache/server.sock"));
        let env: std::collections::BTreeMap<String, String> = cache.env().into_iter().collect();
        assert_eq!(env["RUSTC_WRAPPER"], "/opt/sccache");
        assert_eq!(env["SCCACHE_DIR"], "/data/sandbar/cache/sccache");
        assert_eq!(env["SCCACHE_CACHE_SIZE"], CACHE_SIZE_CAP);
        assert_eq!(env["SCCACHE_IDLE_TIMEOUT"], IDLE_TIMEOUT_S.to_string());
        assert_eq!(env["SCCACHE_SERVER_UDS"], "/data/sandbar/cache/sccache/server.sock");
        assert_eq!(env["SCCACHE_BASEDIRS"], "/data/sandbar/target:/data/sandbar/ui/target");
        assert_eq!(env["SCCACHE_IGNORE_SERVER_IO_ERROR"], "1");
        assert_eq!(env["CARGO_INCREMENTAL"], "0");
        assert!(!env.contains_key("TMPDIR"), "the build keeps its own temporary directory; only the daemon a cache starts is pinned to one that outlives it");
        assert_eq!(cache.tmp(), Path::new("/data/sandbar/cache/sccache/tmp"));
        assert!(cache.describe().contains("sccache /opt/sccache"), "{}", cache.describe());
    }

    #[test]
    fn a_build_without_a_wrapper_gets_no_cache_variables_and_says_why() {
        let _serial = serial();
        let cache = BuildCache { dir: "/data/cache".into(), wrapper: None, basedir: None, note: Some("no sccache here".into()) };
        assert!(cache.env().is_empty());
        assert!(!cache.wrapped());
        assert_eq!(cache.describe(), "no sccache here");
        assert!(!cache.describe().contains("RUSTC_WRAPPER"));
    }

    #[test]
    fn the_basedirs_are_the_worktrees_target_directories() {
        let _serial = serial();
        assert_eq!(target_basedirs(&[PathBuf::from("/w/t1/app")]), Some("/w/t1/app/target:/w/t1/app/ui/target".to_owned()));
        assert_eq!(target_basedirs(&[PathBuf::from("/w/t1/app"), PathBuf::from("/w/t1/lib")]), Some("/w/t1/app/target:/w/t1/app/ui/target:/w/t1/lib/target:/w/t1/lib/ui/target".to_owned()));
        assert_eq!(target_basedirs(&[]), None);
    }

    #[test]
    fn the_wrapper_is_found_explicitly_beside_the_binary_or_on_path() {
        let _serial = serial();
        let d = scratch("find");
        let explicit = script(&d, "mine", "#!/bin/sh\nexit 0\n");
        let beside = script(&d, "bin/sccache", "#!/bin/sh\nexit 0\n");
        let onpath = script(&d, "path/sccache", "#!/bin/sh\nexit 0\n");
        std::fs::create_dir_all(d.join("elsewhere")).unwrap();
        assert_eq!(find_wrapper_in(Some(&explicit), None, None), Some(explicit.clone()));
        assert_eq!(find_wrapper_in(None, Some(&d.join("bin")), None), Some(beside.clone()));
        let path = std::env::join_paths([d.join("elsewhere"), d.join("path")]).unwrap();
        assert_eq!(find_wrapper_in(None, None, Some(&path)), Some(onpath.clone()));
        assert_eq!(find_wrapper_in(Some(&d.join("missing")), Some(&d.join("empty")), Some(&path)), Some(onpath));
        assert_eq!(find_wrapper_in(Some(&d.join("missing")), Some(&d.join("empty")), Some(&OsString::from(d.join("empty")))), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_server_that_answers_makes_the_cache_usable_and_one_that_hangs_does_not() {
        let _serial = serial();
        let d = scratch("server");
        let good = script(&d, "good-sccache", &format!("#!/bin/sh\n[ \"$1\" = --start-server ] && {{ env > '{}/started-with'; exit 0; }}\nexit 9\n", d.display()));
        let cache = BuildCache { dir: d.join("cache").to_string_lossy().into_owned(), wrapper: Some(good.to_string_lossy().into_owned()), basedir: None, note: None };
        assert_eq!(start_server_within(&good, &cache, PROMPT_WITHIN), Ok(()));
        assert_eq!(std::fs::read_dir(d.join("cache")).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().starts_with(".server-start")).count(), 0, "the probe's log is removed");
        let started_with = std::fs::read_to_string(d.join("started-with")).unwrap();
        assert!(started_with.contains(&format!("SCCACHE_ERROR_LOG={}", d.join("cache").join(SERVER_LOG).display())) && started_with.contains("SCCACHE_LOG=info"), "the daemon is started keeping its own log, which says why it stops: {started_with}");
        assert!(!cache.env().iter().any(|(k, _)| k == "SCCACHE_LOG" || k == "SCCACHE_ERROR_LOG"), "a client's environment carries no log setting: its stderr is the compiler's");
        assert!(d.join("cache").join(SERVER_LOG).is_file(), "the log is there, empty, for the daemon to append to");

        let hung = script(&d, "hung-sccache", "#!/bin/sh\nexec sleep 60\n");
        let cache = BuildCache { dir: d.join("cache").to_string_lossy().into_owned(), wrapper: Some(hung.to_string_lossy().into_owned()), basedir: None, note: None };
        let t0 = Instant::now();
        let why = start_server_within(&hung, &cache, Duration::from_secs(START_TIMEOUT_S)).unwrap_err();
        assert!(why.contains("did not answer within"), "{why}");
        assert!(t0.elapsed() < Duration::from_secs(START_TIMEOUT_S + 5), "the probe is bounded: {:?}", t0.elapsed());

        let failing = script(&d, "failing-sccache", "#!/bin/sh\necho 'no cache volume' >&2\nexit 3\n");
        let cache = BuildCache { dir: d.join("cache").to_string_lossy().into_owned(), wrapper: Some(failing.to_string_lossy().into_owned()), basedir: None, note: None };
        let why = start_server_within(&failing, &cache, PROMPT_WITHIN).unwrap_err();
        assert!(why.contains("exited 3") && why.contains("no cache volume"), "{why}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_already_running_server_answers_without_starting_another() {
        let _serial = serial();
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let d = repo.join("target").join(format!("p{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let failing = script(&d, "failing-sccache", "#!/bin/sh\nexit 9\n");
        let cache = BuildCache { dir: d.to_string_lossy().into_owned(), wrapper: Some(failing.to_string_lossy().into_owned()), basedir: None, note: None };
        let Ok(listener) = std::os::unix::net::UnixListener::bind(cache.socket()) else {
            let _ = std::fs::remove_dir_all(&d);
            return;
        };
        assert_eq!(start_server_within(&failing, &cache, PROMPT_WITHIN), Ok(()));
        drop(listener);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn detect_steps_back_when_the_wrapper_is_missing_and_names_it() {
        let _serial = serial();
        let d = scratch("detect-missing");
        let cache = detect_with(&d.join("home"), None, None);
        assert!(!cache.wrapped(), "{cache:?}");
        let note = cache.note.as_deref().unwrap_or("");
        assert!(note.contains("plain rustc") && note.contains("cache was skipped"), "{cache:?}");
        assert!(cache.env().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_wrapper_that_cannot_start_a_server_leaves_the_build_plain_and_says_the_cache_was_skipped() {
        let _serial = serial();
        let d = scratch("detect-refused");
        let failing = script(&d, "sccache", "#!/bin/sh\necho 'no cache volume' >&2\nexit 3\n");
        let cache = detect_promptly(&d.join("home"), failing);
        assert!(!cache.wrapped(), "{cache:?}");
        assert!(cache.env().is_empty(), "a build that cannot reach the cache gets no wrapper variables: {cache:?}");
        let note = cache.note.clone().unwrap_or_default();
        assert!(note.contains("cache was skipped") && note.contains("plain rustc"), "{note}");
        assert!(note.contains("no cache volume"), "{note}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn detect_uses_a_wrapper_whose_server_starts() {
        let _serial = serial();
        let d = scratch("detect-good");
        let wrapper = script(&d, "sccache", "#!/bin/sh\nexit 0\n");
        let cache = detect_promptly(&d.join("home"), wrapper.clone());
        assert!(cache.wrapped(), "{cache:?}");
        assert_eq!(cache.dir(), d.join("home/cache/sccache"));
        assert!(cache.env().iter().any(|(k, v)| k == "RUSTC_WRAPPER" && v == &wrapper.to_string_lossy()));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn detect_steps_back_when_the_server_hangs() {
        let _serial = serial();
        let d = scratch("detect-hang");
        let hung = script(&d, "sccache", "#!/bin/sh\nexec sleep 60\n");
        let t0 = Instant::now();
        let cache = detect_with(&d.join("home"), Some(hung), None);
        assert!(!cache.wrapped(), "{cache:?}");
        assert!(cache.note.as_deref().unwrap_or("").contains("did not answer within"), "{cache:?}");
        assert!(t0.elapsed() < Duration::from_secs(START_TIMEOUT_S + 5), "the round is never left waiting: {:?}", t0.elapsed());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn detect_keeps_an_answering_server_another_environment_attested_and_never_stops_it() {
        let _serial = serial();
        let d = short("foreign");
        let log = d.join("wrapper.log");
        let wrapper = logging_wrapper(&d, &log);
        let listener = std::os::unix::net::UnixListener::bind(d.join("server.sock")).unwrap();
        let cache = BuildCache { dir: d.to_string_lossy().into_owned(), wrapper: None, basedir: None, note: None };
        write_record(&cache, "/runs/some-round/state/agent-1/tmp", "/runs/some-round/state/agent-1/home");
        let found = detect_in(&d, wrapper);
        drop(listener);
        assert!(found.wrapped(), "{found:?}");
        assert!(!log.exists(), "a server that answers is never stopped under the builds attached to it (261214-3Fdy): {}", std::fs::read_to_string(&log).unwrap_or_default());
        let note = found.note.clone().unwrap_or_default();
        assert!(note.contains("kept the answering server"), "{note}");
        assert!(note.contains("/runs/some-round/state/agent-1/tmp"), "the answer says what the record named: {note}");
        assert!(note.contains(&format!("TMPDIR pin {}", d.join("tmp").display())), "the answer names the pin it attested the server to: {note}");
        assert!(note.starts_with(&format!("server {}: ", found.socket().display())), "the answer names the server it will use: {note}");
        assert!(server_is_ours(&cache), "the record now attests the kept server, so the next detect reuses it as this environment's own");
        assert!(found.describe().contains(&note), "{note} / {}", found.describe());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn detect_keeps_and_repins_an_answering_server_whose_pinned_temporary_directory_is_gone() {
        let _serial = serial();
        let d = short("pin-gone");
        let log = d.join("wrapper.log");
        let wrapper = logging_wrapper(&d, &log);
        let listener = std::os::unix::net::UnixListener::bind(d.join("server.sock")).unwrap();
        let cache = BuildCache { dir: d.to_string_lossy().into_owned(), wrapper: None, basedir: None, note: None };
        let gone = d.join("a-round-since-swept");
        write_record_pinned(&cache, "/runs/some-round/state/agent-1/tmp", &gone);
        let found = detect_in(&d, wrapper);
        let still_answering = server_reachable(&cache);
        drop(listener);
        assert!(found.wrapped(), "{found:?}");
        assert!(!log.exists(), "a reachable daemon is never stopped or restarted under its builds, even with no lease attached and its recorded pin gone: {}", std::fs::read_to_string(&log).unwrap_or_default());
        let note = found.note.clone().unwrap_or_default();
        assert!(note.contains("kept the answering server") && note.contains(gone.to_string_lossy().as_ref()), "{note}");
        assert!(cache.tmp().is_dir(), "the cache's temporary directory exists: {}", cache.tmp().display());
        assert!(gone.is_dir(), "the recorded pinned directory that was gone is created again: {}", gone.display());
        let rec = server_record(&cache).unwrap();
        assert_eq!(rec.pinned, gone.to_string_lossy(), "the record keeps the daemon's own re-created pin rather than claiming cache.tmp()");
        assert!(!server_is_ours(&cache), "a daemon whose TMPDIR is another directory is not attested as pinned to cache.tmp()");
        assert!(still_answering, "the daemon that answered before is the one still on the socket");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn detect_reuses_the_server_this_environment_started_without_touching_it() {
        let _serial = serial();
        let d = short("ours");
        let log = d.join("wrapper.log");
        let wrapper = logging_wrapper(&d, &log);
        let listener = std::os::unix::net::UnixListener::bind(d.join("server.sock")).unwrap();
        let cache = BuildCache { dir: d.to_string_lossy().into_owned(), wrapper: None, basedir: None, note: None };
        record_server(&cache).unwrap();
        assert!(server_is_ours(&cache), "the record and the socket agree");
        let found = detect_in(&d, wrapper);
        drop(listener);
        assert!(found.wrapped(), "{found:?}");
        assert!(!log.exists(), "a server this cache started is reused, not restarted: {}", std::fs::read_to_string(&log).unwrap_or_default());
        let note = found.note.clone().unwrap_or_default();
        assert!(note.contains("reused the server this environment started"), "{note}");
        assert!(note.contains(&format!("TMPDIR pinned to {}", d.join("tmp").display())), "{note}");
        assert!(note.starts_with(&format!("server {}: ", found.socket().display())), "{note}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_record_with_another_starters_tmpdir_is_still_ours_because_the_daemon_tmpdir_is_the_pin() {
        let _serial = serial();
        let d = short("starter-tmp");
        let log = d.join("wrapper.log");
        let wrapper = logging_wrapper(&d, &log);
        let listener = std::os::unix::net::UnixListener::bind(d.join("server.sock")).unwrap();
        let cache = BuildCache { dir: d.to_string_lossy().into_owned(), wrapper: None, basedir: None, note: None };
        record_server(&cache).unwrap();
        write_record(&cache, "/runs/another-caller/tmp", &environment("HOME"));
        assert!(server_is_ours(&cache), "the daemon's TMPDIR is the pin, so the starter's own TMPDIR is not what attests it");
        let found = detect_in(&d, wrapper);
        drop(listener);
        assert!(found.wrapped(), "{found:?}");
        assert!(!log.exists(), "the record's HOME and pin agree, so the server is reused: {}", std::fs::read_to_string(&log).unwrap_or_default());
        assert!(found.note.clone().unwrap_or_default().contains("reused the server this environment started"), "{found:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_record_pinned_to_another_temporary_directory_is_not_this_caches_server() {
        let _serial = serial();
        let d = short("other-pin");
        let listener = std::os::unix::net::UnixListener::bind(d.join("server.sock")).unwrap();
        let cache = BuildCache { dir: d.to_string_lossy().into_owned(), wrapper: None, basedir: None, note: None };
        let inode = socket_inode(&cache.socket()).unwrap();
        let text = format!(
            "socket={}\ninode={inode}\ntmpdir={}\nhome={}\npinned={}\n",
            cache.socket().display(),
            environment("TMPDIR"),
            environment("HOME"),
            d.join("another-tmp").display()
        );
        std::fs::write(record_path(&cache), text).unwrap();
        assert!(!server_is_ours(&cache), "a server whose daemon has another temporary directory is not reused");
        drop(listener);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn detect_replaces_a_stale_socket_with_a_fresh_server() {
        let _serial = serial();
        let d = short("stale");
        let log = d.join("wrapper.log");
        let wrapper = logging_wrapper(&d, &log);
        drop(std::os::unix::net::UnixListener::bind(d.join("server.sock")).unwrap());
        let found = detect_in(&d, wrapper);
        assert!(found.wrapped(), "{found:?}");
        let said = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(said.contains("--start-server"), "a socket nothing answers on is replaced: {said}");
        if let (Some(stopped), Some(started)) = (said.find("--stop-server"), said.find("--start-server")) {
            assert!(stopped < started, "a server that does answer is stopped before another starts: {said}");
        }
        let note = found.note.clone().unwrap_or_default();
        assert!(note.contains("that nothing answered on"), "{note}");
        assert!(note.contains(&format!("TMPDIR pinned to {}", d.join("tmp").display())), "{note}");
        let _ = std::fs::remove_dir_all(&d);
    }

    fn write_record_pinned(cache: &BuildCache, tmpdir: &str, pinned: &Path) {
        let inode = socket_inode(&cache.socket()).unwrap();
        let text = format!("socket={}\ninode={inode}\ntmpdir={tmpdir}\nhome={}\npinned={}\n", cache.socket().display(), environment("HOME"), pinned.display());
        std::fs::write(record_path(cache), text).unwrap();
    }

    #[test]
    fn three_concurrent_clients_of_one_daemon_none_of_which_stops_it_and_each_says_how_many_share_it() {
        let _serial = serial();
        let d = short("three-clients");
        let log = d.join("wrapper.log");
        let wrapper = logging_wrapper(&d, &log);
        let listener = std::os::unix::net::UnixListener::bind(d.join("server.sock")).unwrap();
        std::fs::create_dir_all(d.join("tmp")).unwrap();
        let cache = BuildCache { dir: d.to_string_lossy().into_owned(), wrapper: None, basedir: None, note: None };
        write_record(&cache, &environment("TMPDIR"), &environment("HOME"));
        let first = attach_lease(&cache).unwrap();
        let second = attach_lease(&cache).unwrap();
        assert_eq!(attached_runs(&cache).len(), 2, "two leases held by this one process both count");
        let found = detect_in(&d, wrapper);
        drop(listener);
        assert!(found.wrapped(), "{found:?}");
        assert!(!log.exists(), "three clients share one daemon and none of them is told to stop it: {}", std::fs::read_to_string(&log).unwrap_or_default());
        let note = found.note.clone().unwrap_or_default();
        assert!(note.contains("reused the server this environment started"), "a server the record attests is reused as this environment's own: {note}");
        assert!(note.contains("2 measurings share it"), "the receipt says when several measurings shared the daemon: {note}");
        drop(first);
        assert_eq!(attached_runs(&cache).len(), 1, "a lease ends when the measuring that held it ends");
        drop(second);
        assert_eq!(attached_runs(&cache).len(), 0);
        let stale = attached_dir(&cache).join("999999999-0.attached");
        std::fs::write(&stale, b"").unwrap();
        assert_eq!(attached_runs(&cache).len(), 0, "a lease left by a process that is gone is no lease");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_record_names_the_server_the_inode_and_the_pinned_temporary_directory() {
        let _serial = serial();
        let d = short("record");
        let cache = BuildCache { dir: d.to_string_lossy().into_owned(), wrapper: Some("/opt/sccache".into()), basedir: None, note: None };
        let listener = std::os::unix::net::UnixListener::bind(cache.socket()).unwrap();
        record_server(&cache).unwrap();
        let text = std::fs::read_to_string(record_path(&cache)).unwrap();
        assert!(text.contains(&format!("socket={}", cache.socket().display())), "{text}");
        assert!(text.contains(&format!("inode={}", socket_inode(&cache.socket()).unwrap())), "{text}");
        assert!(text.contains(&format!("tmpdir={}", environment("TMPDIR"))), "{text}");
        assert!(text.contains(&format!("home={}", environment("HOME"))), "{text}");
        assert!(text.contains(&format!("pinned={}", cache.tmp().display())), "{text}");
        assert!(server_is_ours(&cache));
        drop(listener);
        std::fs::remove_file(cache.socket()).unwrap();
        std::os::unix::net::UnixListener::bind(cache.socket()).unwrap();
        assert!(!server_is_ours(&cache), "a socket replaced since the record was written is not the recorded server");
        std::fs::remove_file(cache.socket()).unwrap();
        std::os::unix::net::UnixListener::bind(cache.socket()).unwrap();
        write_record(&cache, &environment("TMPDIR"), "/another/home");
        assert!(!server_is_ours(&cache), "a record written by another environment's HOME is not this environment's server");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn attach_uses_a_daemon_that_answers_and_never_starts_or_stops_one() {
        let _serial = serial();
        let d = short("attach");
        let log = d.join("wrapper.log");
        let wrapper = logging_wrapper(&d, &log);
        let cache = BuildCache { dir: d.to_string_lossy().into_owned(), wrapper: None, basedir: None, note: None };
        let found = attach_dir(cache.clone(), Some(wrapper.clone()));
        assert!(!found.wrapped(), "nothing answers on the socket: {found:?}");
        assert!(found.env().is_empty(), "{found:?}");
        assert!(found.note.clone().unwrap_or_default().contains("does not answer"), "{found:?}");
        assert!(!log.exists(), "the wrapper was never run: {}", std::fs::read_to_string(&log).unwrap_or_default());

        let listener = std::os::unix::net::UnixListener::bind(cache.socket()).unwrap();
        let found = attach_dir(cache, Some(wrapper.clone()));
        drop(listener);
        assert!(found.wrapped(), "{found:?}");
        assert_eq!(found.env().iter().find(|(k, _)| k == "RUSTC_WRAPPER").map(|(_, v)| v.clone()), Some(wrapper.to_string_lossy().into_owned()));
        assert!(found.note.clone().unwrap_or_default().contains("attached to the daemon the control plane owns"), "{found:?}");
        assert!(!log.exists(), "a daemon that answers is used, never replaced: {}", std::fs::read_to_string(&log).unwrap_or_default());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_measuring_that_holds_a_lease_is_told_in_its_attach_note_how_many_share_the_daemon() {
        let _serial = serial();
        let d = short("attach-shared");
        let cache = BuildCache { dir: d.to_string_lossy().into_owned(), wrapper: None, basedir: None, note: None };
        let _listener = std::os::unix::net::UnixListener::bind(cache.socket()).unwrap();
        let found = attach_dir(cache.clone(), Some(d.join("none")));
        let found = with_sharing(found);
        assert!(!found.note.clone().unwrap_or_default().contains("share it"), "no lease, no sharing said: {found:?}");
        let first = attach_lease(&cache).unwrap();
        let found = with_sharing(attach_dir(cache.clone(), Some(d.join("none"))));
        assert!(!found.note.clone().unwrap_or_default().contains("share it"), "one lease is this measuring alone: {found:?}");
        let second = attach_lease(&cache).unwrap();
        let note = with_sharing(attach_dir(cache.clone(), Some(d.join("none")))).note.clone().unwrap_or_default();
        assert!(note.contains("attached to the daemon the control plane owns") && note.contains("2 measurings share it"), "the note a receipt is built from says how many shared the daemon: {note}");
        let unattached = with_sharing(BuildCache { note: Some("the control plane's daemon does not answer".to_owned()), ..cache.clone() });
        assert!(!unattached.note.unwrap_or_default().contains("share it"), "a run that was handed no daemon did not share one");
        drop(first);
        drop(second);
        let note = with_sharing(attach_dir(cache, Some(d.join("none")))).note.unwrap_or_default();
        assert!(!note.contains("share it"), "the leases ended: {note}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn attach_steps_back_when_the_wrapper_is_missing_and_names_it() {
        let _serial = serial();
        let d = scratch("attach-missing");
        let cache = attach_dir(BuildCache { dir: d.join("cache").to_string_lossy().into_owned(), wrapper: None, basedir: None, note: None }, None);
        assert!(!cache.wrapped(), "{cache:?}");
        assert!(cache.note.as_deref().unwrap_or("").contains("plain rustc"), "{cache:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_server_starts_with_its_tmpdir_pinned_to_the_cache_and_the_build_keeps_its_own() {
        let _serial = serial();
        let d = short("pin");
        let log = d.join("wrapper.log");
        let wrapper = logging_wrapper(&d, &log);
        let cache = BuildCache { dir: d.to_string_lossy().into_owned(), wrapper: Some(wrapper.to_string_lossy().into_owned()), basedir: None, note: None };
        let env: std::collections::BTreeMap<String, String> = cache.env().into_iter().collect();
        assert!(!env.contains_key("TMPDIR"), "only the daemon is pinned; the build keeps the temporary directory its caller gave it");
        let recorded = detect_in(&d, wrapper);
        assert!(recorded.wrapped(), "{recorded:?}");
        let said = std::fs::read_to_string(&log).unwrap_or_default();
        let start = said.lines().find(|line| line.contains("--start-server")).unwrap_or_default();
        assert!(start.contains(&format!("TMPDIR={}", d.join("tmp").display())), "the server is started with the pinned TMPDIR, whatever the caller's environment is: {said}");
        assert!(start.contains(&format!("UDS={}", d.join("server.sock").display())), "the server is started on the cache's own socket, not sccache's default one: {said}");
        assert!(start.contains(&format!("DIR={}", d.display())), "the server is started on the cache's own directory: {said}");
        assert!(d.join("tmp").is_dir(), "the pinned directory exists before any client uses it");
        assert!(recorded.note.clone().unwrap_or_default().contains(&format!("TMPDIR pinned to {}", d.join("tmp").display())), "{recorded:?}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
