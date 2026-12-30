//! The macOS Seatbelt sandbox a command runs under, and the environment it is given.
//!
//! A seatbelt policy is pure text: the same permission, roots, state directory and writable
//! files give the same policy. Read-only allows reads, processes and network and no write at
//! all; workspace-write and extended allow writes only under the named roots and the turn's
//! state directory, so `(deny default)` denies the user's home and the system everywhere else.
//! The environment keeps the toolchain and the proxy and moves HOME, TMPDIR and the caches
//! into the turn's state directory, so scratch files stay inside the sandbox. A session's
//! environment also moves its `~/Library` there (`CFFIXED_USER_HOME`), so WebKit and similar
//! frameworks find their cache and storage directories writable as far as the sandbox allows.
//!
//! Moved here from `control::sessions` unchanged; `control::sessions` re-exports it.
#![allow(unreachable_pub)]
use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

/// What a sandboxed command may do with the shared build cache: reach the daemon's socket as a
/// client, and nothing else. The cache directory itself stays outside every writable root, so
/// a sandbox cannot write the server's state, cannot start a daemon of its own and cannot
/// leave one behind (constitution decision 5: one shared build cache, owned once).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheClient {
    /// The daemon's unix socket.
    pub socket: PathBuf,
    /// The variables a client needs to reach that daemon: the wrapper, the cache directory,
    /// the socket and the switch that makes a client compile plainly when the daemon cannot
    /// be reached. It carries nothing that starts a server.
    pub env: Vec<(String, String)>,
}

impl CacheClient {
    /// The client half of a detected cache. `None` when there is no wrapper: then a sandboxed
    /// command gets no cache variables at all and builds with plain rustc.
    pub fn of(cache: &crate::build_cache::BuildCache) -> Option<Self> {
        let wrapper = cache.wrapper.as_ref()?;
        let socket = cache.socket();
        let env = vec![
            ("RUSTC_WRAPPER".to_owned(), wrapper.clone()),
            ("SCCACHE_DIR".to_owned(), cache.dir.clone()),
            ("SCCACHE_SERVER_UDS".to_owned(), socket.to_string_lossy().into_owned()),
            ("SCCACHE_IGNORE_SERVER_IO_ERROR".to_owned(), "1".to_owned()),
            ("CARGO_INCREMENTAL".to_owned(), "0".to_owned()),
        ];
        Some(Self { socket, env })
    }
}


/// The per-session directory under the data directory. It holds the sandbox's state (the
/// only other writable place besides the project root) and the small control files that
/// carry the profile and the shell shim.
pub fn session_root(data_dir: &Path, session_id: &str) -> PathBuf {
    data_dir.join("sessions").join(session_id)
}

/// The directory a session's commands may write, besides the project root. It is also the
/// command's HOME and TMPDIR, so caches and scratch files stay inside the sandbox. The TMPDIR
/// (`state/tmp`) is recreated before each turn and removed when the turn ends.
pub fn session_state_dir(data_dir: &Path, session_id: &str) -> PathBuf {
    session_root(data_dir, session_id).join("state")
}

/// The session's control directory: the profile, the shell shim and the job table
/// (`sandbar_agent::jobs`). It is NOT writable by the session's commands, so a command can
/// neither replace the policy it runs under nor name a process for the control plane to stop.
pub fn session_control_dir(data_dir: &Path, session_id: &str) -> PathBuf {
    session_root(data_dir, session_id).join("control")
}

/// Remove everything kept for a session, including any old per-session Pi state directory.
/// Idempotent: a session with no directory left still succeeds.
pub fn remove_session_state(data_dir: &Path, session_id: &str) -> anyhow::Result<()> {
    let root = session_root(data_dir, session_id);
    match fs::remove_dir_all(&root) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(anyhow::anyhow!("cannot remove {}: {e}", root.display())),
    }
}

/// The path of the macOS sandbox launcher. It is the only way a session command may run.
pub const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// Whether `sandbox-exec` can actually run on this host. Probed once; a failure means a
/// workspace-write turn refuses instead of running unsandboxed.
pub fn sandbox_exec_available() -> bool {
    static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let path = Path::new(SANDBOX_EXEC);
        path.is_file()
            && std::process::Command::new(path)
                .args(["-p", "(version 1)(allow default)", "/usr/bin/true"])
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
    })
}

fn seatbelt_path(path: &Path) -> String {
    // Seatbelt matches the real path: a path through a symlink (/var -> /private/var, /tmp ->
    // /private/tmp) would never match its own subpath, so resolve it when it exists.
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    real.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"")
}

/// The Seatbelt policy for a permission. Pure: the same paths and permission give the same
/// text. Read-only allows reads, processes and network, and no write at all. Workspace-write
/// and extended allow writes only under the project root and the session state directory;
/// `(deny default)` denies the user's home and the system everywhere else. `/dev/null` is
/// the only writable device, so ordinary shell redirections (`2>/dev/null`) work.
pub fn sandbox_profile(permission: &str, project_root: &Path, state_dir: &Path) -> Result<String, String> {
    sandbox_profile_for(permission, &[project_root.to_path_buf()], state_dir, &[])
}

/// The common part of every Seatbelt policy: no capability by default, then reads,
/// processes, network and the services ordinary commands need. A policy adds its own
/// write scope (or none at all).
fn sandbox_base() -> String {
    String::from(
        "(version 1)\n\
         (deny default)\n\
         (allow process*)\n\
         (allow signal (target self))\n\
         (allow sysctl-read)\n\
         (allow file-read*)\n\
         (allow mach-lookup)\n\
         (allow network*)\n\
         (allow ipc-posix*)\n\
         (allow system-socket)\n",
    ) + &secrets_deny_rules(&default_secrets_dir())
}

pub fn default_secrets_dir() -> PathBuf {
    std::env::var_os("SANDBAR_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/nonexistent-sandbar-home")).join("secrets")
}

fn collect_secret_denies(dir: &Path, depth: usize, out: &mut Vec<(PathBuf, bool)>) {
    if depth == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.file_name().and_then(|n| n.to_str()) == Some("github-token") {
            continue;
        }
        let is_dir = path.is_dir();
        out.push((path.clone(), is_dir));
        if is_dir {
            collect_secret_denies(&path, depth - 1, out);
        }
    }
}

pub fn secrets_deny_rules(secrets_dir: &Path) -> String {
    let base = std::fs::canonicalize(secrets_dir).unwrap_or_else(|_| secrets_dir.to_path_buf());
    let mut rules = String::new();
    let mgw = base.join("model-gateway.toml");
    rules.push_str(&format!("(deny file-read* (literal \"{}\"))\n", seatbelt_path(&mgw)));
    let mut found = Vec::new();
    collect_secret_denies(&base, 4, &mut found);
    for (path, is_dir) in found {
        if is_dir {
            rules.push_str(&format!("(deny file-read* (subpath \"{}\"))\n", seatbelt_path(&path)));
        } else {
            rules.push_str(&format!("(deny file-read* (literal \"{}\"))\n", seatbelt_path(&path)));
        }
    }
    rules
}

pub fn github_credential_env(token: &str, host: &str) -> Vec<(String, String)> {
    vec![
        ("GH_TOKEN".to_owned(), token.to_owned()),
        ("GH_HOST".to_owned(), host.to_owned()),
        ("GIT_CONFIG_COUNT".to_owned(), "1".to_owned()),
        ("GIT_CONFIG_KEY_0".to_owned(), "credential.helper".to_owned()),
        ("GIT_CONFIG_VALUE_0".to_owned(), "!gh auth git-credential".to_owned()),
    ]
}

pub fn read_github_token_file(path: &Path) -> anyhow::Result<String> {
    let raw = std::fs::read_to_string(path).map_err(|e| anyhow::anyhow!("cannot read GitHub token file {}: {e}", path.display()))?;
    let token = raw.trim();
    if token.is_empty() {
        anyhow::bail!("GitHub token file {} is empty", path.display());
    }
    Ok(token.to_owned())
}

/// The Seatbelt policy for a permission and several writable roots. A task's agent writes in
/// every one of its worktrees; a session writes in the project root. `writable_files` names
/// single files that must be writable too (a task round's transcript).
pub fn sandbox_profile_for(permission: &str, roots: &[PathBuf], state_dir: &Path, writable_files: &[PathBuf]) -> Result<String, String> {
    sandbox_profile_with_cache(permission, roots, state_dir, writable_files, None)
}

const GIT_DIR_STILL_WRITABLE: &[&str] = &["objects", "worktrees", "refs/heads/bot", "logs/refs/heads/bot"];

/// [`sandbox_profile_for`] with the shared build cache's socket, which a sandboxed command may
/// write data to — the one thing connecting to the daemon needs. The cache directory is not a
/// root and never can be: a sandbox reaches the daemon, it does not own the cache.
pub fn sandbox_profile_with_cache(permission: &str, roots: &[PathBuf], state_dir: &Path, writable_files: &[PathBuf], cache: Option<&CacheClient>) -> Result<String, String> {
    if !crate::types::PERMISSIONS.contains(&permission) {
        return Err(format!("permission {permission:?} is not one of {}", crate::types::PERMISSIONS.join(" | ")));
    }
    let mut p = sandbox_base();
    if permission != "read-only" {
        p.push_str("(allow file-write*\n");
        for root in roots {
            p.push_str(&format!("  (subpath \"{}\")\n", seatbelt_path(root)));
        }
        p.push_str(&format!("  (subpath \"{}\")\n", seatbelt_path(state_dir)));
        for file in writable_files {
            p.push_str(&format!("  (literal \"{}\")\n", seatbelt_path(file)));
        }
        p.push_str("  (literal \"/dev/null\")\n");
        p.push_str(")\n");
        if let Some(cache) = cache {
            p.push_str(&format!("(allow file-write-data (literal \"{}\"))\n", seatbelt_path(&cache.socket)));
        }
    }
    Ok(p)
}

pub fn sandbox_profile_for_git(permission: &str, roots: &[PathBuf], state_dir: &Path, writable_files: &[PathBuf], readonly_git: &[PathBuf], cache: Option<&CacheClient>) -> Result<String, String> {
    let mut p = sandbox_profile_with_cache(permission, roots, state_dir, writable_files, cache)?;
    if permission == "read-only" {
        return Ok(p);
    }
    for git in readonly_git {
        p.push_str(&format!("(deny file-write* (subpath \"{}\"))\n", seatbelt_path(git)));
        for part in GIT_DIR_STILL_WRITABLE {
            p.push_str(&format!("(allow file-write* (subpath \"{}\"))\n", seatbelt_path(&git.join(part))));
        }
    }
    p.push_str(&secrets_deny_rules(&default_secrets_dir()));
    Ok(p)
}

/// The Seatbelt policy for a review round: reads everywhere, no write in any worktree or
/// anywhere else. The one exception is the review's own state directory, which holds TMPDIR
/// (and HOME/caches), so a command can use scratch files without touching the code. The
/// transcript is written by the control plane outside the sandbox, never by the reviewer's
/// commands.
pub fn review_sandbox_profile(state_dir: &Path) -> String {
    review_sandbox_profile_with_cache(state_dir, None)
}

/// [`review_sandbox_profile`] with the shared build cache's socket, which a reviewer's command
/// may write data to. The review's own state directory stays its only writable root.
pub fn review_sandbox_profile_with_cache(state_dir: &Path, cache: Option<&CacheClient>) -> String {
    let mut p = sandbox_base();
    p.push_str("(allow file-write*\n");
    p.push_str(&format!("  (subpath \"{}\")\n", seatbelt_path(state_dir)));
    p.push_str("  (literal \"/dev/null\")\n");
    p.push_str(")\n");
    if let Some(cache) = cache {
        p.push_str(&format!("(allow file-write-data (literal \"{}\"))\n", seatbelt_path(&cache.socket)));
    }
    p.push_str(&secrets_deny_rules(&default_secrets_dir()));
    p
}

/// The control files and directories of one sandboxed turn.
#[derive(Debug, Clone)]
pub struct SandboxRuntime {
    pub shell: PathBuf,
    pub profile: PathBuf,
    pub state_dir: PathBuf,
    pub tmp_dir: PathBuf,
    /// The shared build cache this turn may use as a client, when the control plane's daemon
    /// is reachable. The profile allows its socket; the variables below reach it.
    pub cache: Option<CacheClient>,
}

impl Drop for SandboxRuntime {
    /// The turn's temporary directory lives only for the turn. Removing it here covers every
    /// way a turn ends (done, error, stopped), so scratch files do not accumulate.
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.tmp_dir);
    }
}

/// Write the profile and the shell shim for a session's commands and return their paths.
/// Refuses by name when `sandbox-exec` cannot run. A session's home gets the Library
/// directories WebKit and similar frameworks write to (see [`session_shell_env`]).
pub fn prepare_sandbox(data_dir: &Path, session_id: &str, permission: &str, project_root: &Path) -> anyhow::Result<SandboxRuntime> {
    prepare_session_sandbox_with_cache(data_dir, session_id, permission, project_root, &[], None)
}

/// [`prepare_sandbox`] for a session whose commands may use the shared build cache as a client.
/// The session never starts or owns the daemon: it reaches the socket the control plane's
/// daemon listens on, and builds plain when nothing answers there.
pub fn prepare_session_sandbox_with_cache(data_dir: &Path, session_id: &str, permission: &str, project_root: &Path, readonly_git: &[PathBuf], cache: Option<&CacheClient>) -> anyhow::Result<SandboxRuntime> {
    let project_root = fs::canonicalize(project_root).unwrap_or_else(|_| project_root.to_path_buf());
    let readonly_git: Vec<PathBuf> = readonly_git.iter().map(|git| fs::canonicalize(git).unwrap_or_else(|_| git.clone())).collect();
    let runtime = prepare_sandbox_with_profile_and_cache(
        &session_state_dir(data_dir, session_id),
        &session_control_dir(data_dir, session_id),
        |state_dir| sandbox_profile_for_git(permission, &[project_root.clone()], state_dir, &[], &readonly_git, cache),
        cache,
    )?;
    create_session_library(&runtime.state_dir)?;
    Ok(runtime)
}

/// The directories under a session's home that macOS frameworks write to: `~/Library/Caches`
/// and `~/Library/WebKit` (WebKit's storage, and the CacheStorage a WKWebView tool could not
/// create under the real home: 261203). They exist before the first command runs, under the
/// state directory the profile already allows writes to.
pub fn create_session_library(state_dir: &Path) -> anyhow::Result<()> {
    for d in ["Caches", "WebKit"] {
        let dir = state_dir.join("home").join("Library").join(d);
        fs::create_dir_all(&dir).map_err(|e| anyhow::anyhow!("cannot create {}: {e}", dir.display()))?;
    }
    Ok(())
}

/// Prepare the profile, state and shell shim for one sandboxed turn whose commands may write
/// only under `roots` and `state_dir` (plus `writable_files`). The control directory holds
/// the policy, the shim and the job table, and is deliberately outside the writable set.
/// `cache` is the shared build cache the turn may use as a client.
fn prepare_sandbox_with_profile_and_cache(
    state_dir: &Path,
    control: &Path,
    profile_for: impl FnOnce(&Path) -> Result<String, String>,
    cache: Option<&CacheClient>,
) -> anyhow::Result<SandboxRuntime> {
    if !sandbox_exec_available() {
        anyhow::bail!("sandbox-exec is not available on this host; the turn was refused instead of running commands unsandboxed");
    }
    fs::create_dir_all(state_dir).map_err(|e| anyhow::anyhow!("cannot create {}: {e}", state_dir.display()))?;
    let state_dir = fs::canonicalize(state_dir).unwrap_or_else(|_| state_dir.to_path_buf());
    let tmp_dir = state_dir.join("tmp");
    // A stale directory from a process that died mid-turn must not leak into this one.
    let _ = fs::remove_dir_all(&tmp_dir);
    for d in ["home", "tmp", "cache", "config"] {
        fs::create_dir_all(state_dir.join(d)).map_err(|e| anyhow::anyhow!("cannot create {}: {e}", state_dir.join(d).display()))?;
    }
    fs::create_dir_all(control).map_err(|e| anyhow::anyhow!("cannot create {}: {e}", control.display()))?;
    let profile = control.join("sandbox.sb");
    let text = profile_for(&state_dir).map_err(anyhow::Error::msg)?;
    fs::write(&profile, text).map_err(|e| anyhow::anyhow!("cannot write {}: {e}", profile.display()))?;
    fs::set_permissions(&profile, fs::Permissions::from_mode(0o600)).map_err(|e| anyhow::anyhow!("cannot set the mode of {}: {e}", profile.display()))?;
    let shell = control.join("sandbox-shell");
    let shim = "#!/bin/sh\nexec /usr/bin/sandbox-exec -f \"$(dirname \"$0\")/sandbox.sb\" /bin/bash \"$@\"\n";
    fs::write(&shell, shim).map_err(|e| anyhow::anyhow!("cannot write {}: {e}", shell.display()))?;
    fs::set_permissions(&shell, fs::Permissions::from_mode(0o700)).map_err(|e| anyhow::anyhow!("cannot set the mode of {}: {e}", shell.display()))?;
    Ok(SandboxRuntime { shell, profile, state_dir, tmp_dir, cache: cache.cloned() })
}

pub fn prepare_sandbox_for(permission: &str, roots: &[PathBuf], state_dir: &Path, control: &Path, writable_files: &[PathBuf]) -> anyhow::Result<SandboxRuntime> {
    prepare_sandbox_with_cache(permission, roots, state_dir, control, writable_files, None)
}

/// [`prepare_sandbox_for`] for a turn that may use the shared build cache as a client. The
/// cache directory is not among the writable roots, so the turn's commands can reach the
/// daemon's socket and cannot write the server's state.
pub fn prepare_sandbox_with_cache(permission: &str, roots: &[PathBuf], state_dir: &Path, control: &Path, writable_files: &[PathBuf], cache: Option<&CacheClient>) -> anyhow::Result<SandboxRuntime> {
    let roots: Vec<PathBuf> = roots.iter().map(|root| fs::canonicalize(root).unwrap_or_else(|_| root.clone())).collect();
    prepare_sandbox_with_profile_and_cache(state_dir, control, |state_dir| {
        sandbox_profile_with_cache(permission, &roots, state_dir, writable_files, cache)
    }, cache)
}

/// Prepare the profile, state and shell shim for one review round. Its commands may write
/// only in the review's state directory (TMPDIR, HOME and caches); every worktree is read-only.
pub fn prepare_review_sandbox(state_dir: &Path, control: &Path) -> anyhow::Result<SandboxRuntime> {
    prepare_review_sandbox_with_cache(state_dir, control, None)
}

/// [`prepare_review_sandbox`] for a review that may use the shared build cache as a client.
pub fn prepare_review_sandbox_with_cache(state_dir: &Path, control: &Path, cache: Option<&CacheClient>) -> anyhow::Result<SandboxRuntime> {
    prepare_sandbox_with_profile_and_cache(state_dir, control, |state_dir| Ok(review_sandbox_profile_with_cache(state_dir, cache)), cache)
}

/// The serve process's variables a sandboxed command inherits: enough for the toolchain and
/// the proxy, nothing that carries a credential.
const SANDBOX_ENV_PASSTHROUGH: &[&str] = &[
    "PATH",
    "RUSTUP_HOME",
    "CARGO_HOME",
    "CARGO_TARGET_DIR",
    "CARGO_INCREMENTAL",
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "NO_PROXY",
    "https_proxy",
    "http_proxy",
    "no_proxy",
    "LANG",
    "LC_ALL",
];

/// Assemble a sandboxed command's environment from the serve process's environment and the
/// session's state directory. Pure: it reads neither the process environment nor the file
/// system. HOME stays inside the session; TMPDIR is the session's temporary directory. The
/// toolchain homes are passed through, or, when the serve process relies on rustup's
/// defaults, derived from the serve process's HOME (never hard-coded) so the PATH's cargo
/// and rustup proxies still find the user's toolchain.
pub fn sandbox_shell_env(serve_env: &HashMap<String, String>, state_dir: &Path) -> HashMap<String, String> {
    sandbox_shell_env_with_cache(serve_env, state_dir, None)
}

/// [`sandbox_shell_env`] for a turn that may use the shared build cache as a client. The
/// client's variables are added; nothing that would let a sandbox start a server is. Without a
/// cache client the command gets no cache variables at all and builds with plain rustc.
pub fn sandbox_shell_env_with_cache(serve_env: &HashMap<String, String>, state_dir: &Path, cache: Option<&CacheClient>) -> HashMap<String, String> {
    let mut env = HashMap::new();
    for k in SANDBOX_ENV_PASSTHROUGH {
        if let Some(v) = serve_env.get(*k).filter(|v| !v.is_empty()) {
            env.insert((*k).to_owned(), v.clone());
        }
    }
    if let Some(home) = serve_env.get("HOME").filter(|v| !v.is_empty()) {
        let home = Path::new(home);
        env.entry("RUSTUP_HOME".into()).or_insert_with(|| home.join(".rustup").to_string_lossy().into_owned());
        env.entry("CARGO_HOME".into()).or_insert_with(|| home.join(".cargo").to_string_lossy().into_owned());
    }
    env.insert("HOME".into(), state_dir.join("home").to_string_lossy().into_owned());
    env.remove("GH_TOKEN");
    env.insert("TMPDIR".into(), state_dir.join("tmp").to_string_lossy().into_owned());
    env.insert("XDG_CACHE_HOME".into(), state_dir.join("cache").to_string_lossy().into_owned());
    env.insert("XDG_CONFIG_HOME".into(), state_dir.join("config").to_string_lossy().into_owned());
    env.insert("TERM".into(), "dumb".into());
    let no_proxy = [env.get("NO_PROXY").map(String::as_str).unwrap_or(""), "127.0.0.1", "localhost"].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(",");
    env.insert("NO_PROXY".into(), no_proxy.clone());
    env.insert("no_proxy".into(), no_proxy);
    if let Some(cache) = cache {
        for (k, v) in &cache.env {
            env.insert(k.clone(), v.clone());
        }
    }
    env
}

/// A sandboxed SESSION command's environment: the sandbox's, plus `CFFIXED_USER_HOME`, so
/// CoreFoundation and Foundation resolve `~` to the session's home too. `HOME` alone does not
/// move them: `NSHomeDirectory()` reads the user database unless `CFFIXED_USER_HOME` is set, so
/// without it a WebKit tool looks for `~/Library/Caches` and `~/Library/WebKit` under the
/// person's real home, which the profile denies (`Operation not permitted`). The directories
/// exist ([`prepare_sandbox`]), under the session's state directory.
pub fn session_shell_env(serve_env: &HashMap<String, String>, state_dir: &Path) -> HashMap<String, String> {
    session_shell_env_with_cache(serve_env, state_dir, None)
}

/// [`session_shell_env`] for a session that may use the shared build cache as a client.
pub fn session_shell_env_with_cache(serve_env: &HashMap<String, String>, state_dir: &Path, cache: Option<&CacheClient>) -> HashMap<String, String> {
    let mut env = sandbox_shell_env_with_cache(serve_env, state_dir, cache);
    env.insert("CFFIXED_USER_HOME".into(), env["HOME"].clone());
    env
}

#[cfg(test)]
mod tests {
    use super::{sandbox_profile_for_git, sandbox_profile_with_cache, sandbox_shell_env, sandbox_shell_env_with_cache, session_shell_env, session_shell_env_with_cache, CacheClient};
    use crate::build_cache::BuildCache;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};

    fn serve_env() -> HashMap<String, String> {
        let mut env = HashMap::new();
        for (k, v) in [
            ("PATH", "/usr/bin:/bin:/opt/homebrew/bin"),
            ("HOME", "/Users/someone"),
            ("RUSTC_WRAPPER", "/opt/homebrew/bin/sccache"),
            ("SCCACHE_DIR", "/Users/someone/Library/Application Support/sandbar/cache/sccache"),
            ("SCCACHE_CACHE_SIZE", "30G"),
            ("SCCACHE_IDLE_TIMEOUT", "900"),
            ("SCCACHE_SERVER_UDS", "/Users/someone/Library/Application Support/sandbar/cache/sccache/server.sock"),
            ("SCCACHE_IGNORE_SERVER_IO_ERROR", "1"),
            ("SCCACHE_BASEDIRS", "/w/target:/w/ui/target"),
            ("CARGO_INCREMENTAL", "0"),
            ("HTTPS_PROXY", "http://127.0.0.1:9"),
        ] {
            env.insert(k.to_owned(), v.to_owned());
        }
        env
    }

    fn cache_variables(env: &HashMap<String, String>) -> Vec<String> {
        let mut names: Vec<String> = env.keys().filter(|k| k.starts_with("SCCACHE_") || *k == "RUSTC_WRAPPER").cloned().collect();
        names.sort();
        names
    }

    fn detected_cache() -> BuildCache {
        BuildCache {
            dir: "/data/sandbar/cache/sccache".into(),
            wrapper: Some("/opt/homebrew/bin/sccache".into()),
            basedir: Some("/w/target".into()),
            note: None,
        }
    }

    #[test]
    fn without_a_cache_client_a_sandboxed_command_gets_no_cache_variables() {
        let state = Path::new("/w/runs/t1/run/state/agent-1");
        let env = sandbox_shell_env(&serve_env(), state);
        assert_eq!(cache_variables(&env), Vec::<String>::new(), "no cache client, no cache variables: {env:?}");
        assert_eq!(env["PATH"], "/usr/bin:/bin:/opt/homebrew/bin");
        assert_eq!(env["HOME"], "/w/runs/t1/run/state/agent-1/home");
        assert_eq!(env["TMPDIR"], "/w/runs/t1/run/state/agent-1/tmp");
        assert_eq!(env["CARGO_HOME"], "/Users/someone/.cargo");
        assert_eq!(env["HTTPS_PROXY"], "http://127.0.0.1:9");
    }

    #[test]
    fn a_cache_client_gives_a_sandboxed_command_the_client_variables_and_nothing_more() {
        let state = Path::new("/w/runs/t1/run/state/agent-1");
        let cache = CacheClient::of(&detected_cache()).expect("a wrapped cache has a client");
        let env = sandbox_shell_env_with_cache(&serve_env(), state, Some(&cache));
        assert_eq!(
            cache_variables(&env),
            vec!["RUSTC_WRAPPER", "SCCACHE_DIR", "SCCACHE_IGNORE_SERVER_IO_ERROR", "SCCACHE_SERVER_UDS"],
            "a client reaches the daemon and starts none: {env:?}"
        );
        assert_eq!(env["RUSTC_WRAPPER"], "/opt/homebrew/bin/sccache");
        assert_eq!(env["SCCACHE_SERVER_UDS"], "/data/sandbar/cache/sccache/server.sock");
        // The server's own settings stay the control plane's: a client carries none of them.
        assert!(!env.contains_key("SCCACHE_CACHE_SIZE"));
        assert!(!env.contains_key("SCCACHE_IDLE_TIMEOUT"));
        assert!(!env.contains_key("SCCACHE_BASEDIRS"));
    }

    #[test]
    fn a_cache_client_never_makes_the_cache_directory_writable() {
        let cache = CacheClient::of(&detected_cache()).expect("a wrapped cache has a client");
        let profile = sandbox_profile_with_cache(
            "workspace-write",
            &[PathBuf::from("/w/runs/t1/t1-sandbar")],
            Path::new("/w/runs/t1/run/state/agent-1"),
            &[],
            Some(&cache),
        )
        .expect("the profile builds");
        assert!(
            profile.contains("(allow file-write-data (literal \"/data/sandbar/cache/sccache/server.sock\"))"),
            "the socket is reachable: {profile}"
        );
        assert!(
            !profile.contains("(subpath \"/data/sandbar/cache/sccache\")"),
            "the cache directory is never a writable root: {profile}"
        );
        assert!(!profile.contains("(subpath \"/data/sandbar/cache\")"));
    }

    #[test]
    fn a_cache_without_a_wrapper_has_no_client_at_all() {
        let mut cache = detected_cache();
        cache.wrapper = None;
        assert_eq!(CacheClient::of(&cache), None);
    }

    #[test]
    fn a_sandboxed_session_command_follows_the_same_rule() {
        let state = Path::new("/w/runs/t1/sessions/s1/state");
        let plain = session_shell_env(&serve_env(), state);
        assert_eq!(cache_variables(&plain), Vec::<String>::new());
        assert_eq!(plain["CFFIXED_USER_HOME"], "/w/runs/t1/sessions/s1/state/home");

        let cache = CacheClient::of(&detected_cache()).expect("a wrapped cache has a client");
        let warm = session_shell_env_with_cache(&serve_env(), state, Some(&cache));
        assert_eq!(
            cache_variables(&warm),
            vec!["RUSTC_WRAPPER", "SCCACHE_DIR", "SCCACHE_IGNORE_SERVER_IO_ERROR", "SCCACHE_SERVER_UDS"]
        );
        assert_eq!(warm["CFFIXED_USER_HOME"], "/w/runs/t1/sessions/s1/state/home");
    }

    #[test]
    fn a_readonly_git_directory_is_denied_after_the_allow_and_the_parts_a_task_worktree_writes_stay_allowed() {
        let git = PathBuf::from("/w/repo/.git");
        let state = Path::new("/w/runs/t1/sessions/s1/state");
        let profile = sandbox_profile_for_git("workspace-write", &[PathBuf::from("/w")], state, &[], &[git.clone()], None).expect("the profile builds");
        let allow = profile.find("(allow file-write*\n  (subpath \"/w\")\n").expect("the root is writable");
        let deny = profile.find("(deny file-write* (subpath \"/w/repo/.git\"))\n").expect("the git directory is denied");
        assert!(allow < deny, "the deny follows the allow: Seatbelt takes the last matching rule: {profile}");
        for part in ["objects", "worktrees", "refs/heads/bot", "logs/refs/heads/bot"] {
            let carved = profile.find(&format!("(allow file-write* (subpath \"/w/repo/.git/{part}\"))\n")).unwrap_or_else(|| panic!("{part} stays writable: {profile}"));
            assert!(carved > deny, "{part} is allowed after the deny: {profile}");
        }
        for part in ["index", "HEAD", "config", "packed-refs", "refs/heads/main", "refs/heads/bot/other/extra"] {
            assert!(!profile.contains(&format!("/w/repo/.git/{part}")), "nothing under {part} is re-allowed: {profile}");
        }
        assert_eq!(profile.matches("(deny file-write*").count(), 1, "one read-only git directory, one deny: {profile}");
        let plain = sandbox_profile_with_cache("workspace-write", &[PathBuf::from("/w")], state, &[], None).expect("the profile builds");
        assert!(!plain.contains("(deny file-write*"), "without a read-only git directory nothing under the root is denied: {plain}");
        let read_only = sandbox_profile_for_git("read-only", &[PathBuf::from("/w")], state, &[], &[git.clone()], None).expect("the profile builds");
        assert!(!read_only.contains("(allow file-write*"), "a read-only turn writes nothing, git or not: {read_only}");
        assert!(sandbox_profile_for_git("no-such-permission", &[PathBuf::from("/w")], state, &[], &[git], None).is_err());
    }

    #[test]
    fn secrets_seatbelt_denies_other_secrets_and_not_github_token() {
        let root = std::fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("sb-seatbelt-secrets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let secrets = root.join("secrets");
        let state = root.join("state");
        let work = root.join("work");
        std::fs::create_dir_all(&secrets).unwrap();
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(secrets.join("github-token"), "tok-body\n").unwrap();
        std::fs::write(secrets.join("model-gateway.toml"), "gateway-secret\n").unwrap();
        std::fs::write(secrets.join("extra.key"), "extra-secret\n").unwrap();

        let base = sandbox_profile_with_cache("workspace-write", &[work.clone()], &state, &[], None).unwrap();
        let profile = format!("{base}{}", super::secrets_deny_rules(&secrets));
        let mgw_lit = format!("(deny file-read* (literal \"{}\"))", secrets.join("model-gateway.toml").to_string_lossy());
        let key_lit = format!("(deny file-read* (literal \"{}\"))", secrets.join("extra.key").to_string_lossy());
        assert!(profile.contains(&mgw_lit), "{profile}");
        assert!(profile.contains(&key_lit), "{profile}");
        assert!(!profile.contains(&format!("(deny file-read* (literal \"{}\"))", secrets.join("github-token").display())));

        if crate::sandbox::sandbox_exec_available() {
            let run_cat = |file: &Path| {
                std::process::Command::new("/usr/bin/sandbox-exec")
                    .arg("-p").arg(&profile)
                    .arg("/bin/cat").arg(file)
                    .output().unwrap()
            };
            let r1 = run_cat(&secrets.join("model-gateway.toml"));
            assert!(!r1.status.success(), "model-gateway.toml read must be denied under Seatbelt");
            let msg1 = String::from_utf8_lossy(&r1.stderr);
            assert!(msg1.contains("Operation not permitted") || msg1.contains("Permission denied"), "unexpected stderr: {msg1}");
            let r2 = run_cat(&secrets.join("extra.key"));
            assert!(!r2.status.success(), "extra secret read must be denied under Seatbelt");
            let r3 = run_cat(&secrets.join("github-token"));
            assert!(r3.status.success(), "github-token itself is not denied by the non-github rule: {}", String::from_utf8_lossy(&r3.stderr));
            assert_eq!(String::from_utf8_lossy(&r3.stdout).trim(), "tok-body");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn github_credential_env_injects_token_host_and_git_helper_for_allowed_round_only() {
        let root = std::fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("sb-gh-cred-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bin = root.join("bin");
        let token_file = root.join("github-token");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(&token_file, "round-pat-abc\n").unwrap();
        let gh = bin.join("gh");
        std::fs::write(&gh, "#!/usr/bin/env bash\nif [ \"$1\" = auth ] && [ \"$2\" = git-credential ]; then cat >/dev/null; printf 'protocol=https\\nhost=%s\\nusername=x-access-token\\npassword=%s\\n' \"$GH_HOST\" \"$GH_TOKEN\"; exit 0; fi\nprintf 'token=%s host=%s\\n' \"$GH_TOKEN\" \"$GH_HOST\"\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();

        let token = super::read_github_token_file(&token_file).unwrap();
        assert_eq!(token, "round-pat-abc");
        let envs = super::github_credential_env(&token, "github.example.com");
        let map: std::collections::HashMap<String, String> = envs.iter().cloned().collect();
        assert_eq!(map.get("GH_TOKEN").map(String::as_str), Some("round-pat-abc"));
        assert_eq!(map.get("GH_HOST").map(String::as_str), Some("github.example.com"));
        assert_eq!(map.get("GIT_CONFIG_VALUE_0").map(String::as_str), Some("!gh auth git-credential"));

        let old_path = std::env::var("PATH").unwrap_or_default();
        let new_path = format!("{}:{old_path}", bin.display());

        let gh_out = std::process::Command::new("gh").arg("api").arg("user").env("PATH", &new_path).envs(envs.clone()).output().unwrap();
        assert!(gh_out.status.success());
        assert_eq!(String::from_utf8_lossy(&gh_out.stdout).trim(), "token=round-pat-abc host=github.example.com");

        let mut child = std::process::Command::new("git")
            .arg("credential").arg("fill")
            .env("PATH", &new_path)
            .envs(envs.clone())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn().unwrap();
        use std::io::Write;
        child.stdin.take().unwrap().write_all(b"protocol=https\nhost=github.example.com\n\n").unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let fill_text = String::from_utf8_lossy(&out.stdout);
        assert!(fill_text.contains("password=round-pat-abc"), "credential helper fed PAT to git: {fill_text}");
        assert!(!envs.iter().any(|(k, v)| k.contains("GIT_CONFIG_VALUE_1") || v.contains("password=")));

        let mut serve_env = std::collections::HashMap::new();
        serve_env.insert("GH_TOKEN".to_owned(), "ambient-host-token".to_owned());
        let clean = sandbox_shell_env(&serve_env, &root);
        assert!(!clean.contains_key("GH_TOKEN"), "non-PR sandbox shell env never inherits ambient GH_TOKEN");
        let _ = std::fs::remove_dir_all(&root);
    }
}
