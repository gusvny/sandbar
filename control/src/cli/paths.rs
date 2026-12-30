//! Where sandbar keeps what: one data directory per build kind. A release build uses the
//! platform's data directory (`~/Library/Application Support/sandbar` on macOS,
//! `$XDG_DATA_HOME/sandbar` or `~/.local/share/sandbar` elsewhere); a development build uses
//! the same directory with the suffix `-dev`. `SANDBAR_HOME` overrides both. Logs stay under
//! the data directory (`<home>/log`): one place to back up or delete, no second lookup rule.
//!
//!   <home>/sandbar.db                      task database (serve)
//!   <home>/temporal.db                     Temporal dev server database
//!   <home>/secrets/model-gateway.toml      the gateway's configuration with the provider key (600)
//!   <home>/gateway/                        the gateway's own state (tokens, usage)
//!   <home>/run/*.json                      one record per process `up` started (pid, port)
//!   <home>/log/*.log                       their stdout and stderr
//!   <home>/ports.json                      the five ports (optional; defaults below)
//!   <home>/releases/<version>/             an immutable release (`up` starts its binaries)
//!   <home>/releases/current                the version the user selected
//!
//! `ports.json` may set any of `api_port`, `gateway_proxy_port`, `gateway_admin_port`,
//! `temporal_port`, `temporal_ui_port`; a missing file or key falls back to the defaults.
//!
//! `~/.sandbar` is the OLD system's directory (another product keeps about 14 GB there under
//! projects/, test-stages/, watchdog/...). sandbar no longer defaults to it; when
//! `SANDBAR_HOME` points inside it and it holds anything sandbar did not create, `setup` and
//! `up` refuse rather than share the tree (see `foreign_entries`).
#![allow(unreachable_pub)]
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail};
use serde_json::{Value, json};

pub const DEFAULT_API_PORT: u16 = 8790;
pub const DEFAULT_TEMPORAL_PORT: u16 = 7234;
pub const DEFAULT_TEMPORAL_UI_PORT: u16 = 8234;
pub const DEFAULT_GATEWAY_PROXY_PORT: u16 = 8793;
pub const DEFAULT_GATEWAY_ADMIN_PORT: u16 = 8794;

/// The build kind embedded by `build.rs`: `dev` unless a release cut set SANDBAR_BUILD.
pub const BUILD: &str = env!("SANDBAR_BUILD");

/// The five ports one sandbar instance uses. There is one resolution for all of them:
/// `ports.json` in the data directory, then (for compatibility) the named environment
/// variables, then today's defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ports {
    pub api_port: u16,
    pub gateway_proxy_port: u16,
    pub gateway_admin_port: u16,
    pub temporal_port: u16,
    pub temporal_ui_port: u16,
}

impl Default for Ports {
    fn default() -> Self {
        Self {
            api_port: DEFAULT_API_PORT,
            gateway_proxy_port: DEFAULT_GATEWAY_PROXY_PORT,
            gateway_admin_port: DEFAULT_GATEWAY_ADMIN_PORT,
            temporal_port: DEFAULT_TEMPORAL_PORT,
            temporal_ui_port: DEFAULT_TEMPORAL_UI_PORT,
        }
    }
}

impl Ports {
    /// The ports a migrated development instance uses: disjoint from the release defaults.
    pub fn dev_instance() -> Self {
        Self { api_port: 8890, gateway_proxy_port: 8893, gateway_admin_port: 8894, temporal_port: 7334, temporal_ui_port: 8334 }
    }

    /// Resolve ports from `<home>/ports.json` and the defaults only. There is no second rule
    /// (an old environment variable cannot make two commands disagree about a port).
    pub fn from_file(home: &Path) -> anyhow::Result<Self> {
        Self::resolve(home, |_| None)
    }

    /// The same resolution plus the old environment variables for callers outside `up`/`down`/
    /// `status`; the command lifecycle uses `from_file` so `ports.json` is the single source.
    pub fn load(home: &Path) -> anyhow::Result<Self> {
        Self::resolve(home, |name| std::env::var(name).ok().filter(|v| !v.trim().is_empty()))
    }

    fn resolve(home: &Path, env: impl Fn(&str) -> Option<String>) -> anyhow::Result<Self> {
        let path = home.join("ports.json");
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => Some(t),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
        };
        let v: Value = match text {
            Some(t) => serde_json::from_str(&t).with_context(|| format!("ports-invalid: cannot parse {}", path.display()))?,
            None => json!({}),
        };
        if !v.is_object() {
            bail!("ports-invalid: {} must hold a JSON object", path.display());
        }
        let get = |key: &str, env_name: &str, default: u16| -> anyhow::Result<u16> {
            if let Some(n) = v.get(key) {
                let n = n.as_u64().with_context(|| format!("ports-invalid: {key} in {} must be a port number", path.display()))?;
                return u16::try_from(n).with_context(|| format!("ports-invalid: {key} in {} is not a port", path.display()));
            }
            if let Some(value) = env(env_name) {
                return value.trim().parse::<u16>().with_context(|| format!("{env_name} must be a port"));
            }
            Ok(default)
        };
        Ok(Self {
            api_port: get("api_port", "SANDBAR_API_PORT", DEFAULT_API_PORT)?,
            gateway_proxy_port: get("gateway_proxy_port", "SANDBAR_GATEWAY_PROXY_PORT", DEFAULT_GATEWAY_PROXY_PORT)?,
            gateway_admin_port: get("gateway_admin_port", "SANDBAR_GATEWAY_ADMIN_PORT", DEFAULT_GATEWAY_ADMIN_PORT)?,
            temporal_port: get("temporal_port", "SANDBAR_TEMPORAL_PORT", DEFAULT_TEMPORAL_PORT)?,
            temporal_ui_port: get("temporal_ui_port", "SANDBAR_TEMPORAL_UI_PORT", DEFAULT_TEMPORAL_UI_PORT)?,
        })
    }
}

#[derive(Debug, Clone)]
pub struct Paths {
    pub home: PathBuf,
}

/// The entries under a data directory that sandbar itself creates.
pub const OURS: &[&str] = &["sandbar.db", "sandbar.db-shm", "sandbar.db-wal", "temporal.db", "gateway", "secrets", "run", "log", "releases", "ports.json", "signing"];

impl Paths {
    pub fn detect() -> PathBuf {
        Self::detect_for(BUILD)
    }

    /// The data directory for a build kind, with `SANDBAR_HOME` still overriding.
    pub fn detect_for(build: &str) -> PathBuf {
        if let Some(h) = std::env::var_os("SANDBAR_HOME") {
            return PathBuf::from(h);
        }
        Self::default_home_for(build)
    }

    /// The platform data directory for sandbar, as the `dirs` crate's `data_dir` resolves
    /// it: `$XDG_DATA_HOME` or `~/.local/share` on Linux and others; `~/Library/Application
    /// Support` on macOS.
    fn platform_default_home() -> PathBuf {
        let home = std::env::var("HOME").unwrap_or_default();
        #[cfg(target_os = "macos")]
        {
            return PathBuf::from(format!("{home}/Library/Application Support/sandbar"));
        }
        #[cfg(not(target_os = "macos"))]
        match std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            Some(x) => PathBuf::from(x).join("sandbar"),
            None => PathBuf::from(format!("{home}/.local/share/sandbar")),
        }
    }

    /// A release build keeps the plain platform directory; a development build gets `-dev`.
    pub fn default_home_for(build: &str) -> PathBuf {
        let plain = Self::platform_default_home();
        if build == "release" {
            return plain;
        }
        let mut name = plain.into_os_string();
        name.push("-dev");
        PathBuf::from(name)
    }

    pub fn default_home() -> PathBuf {
        Self::default_home_for(BUILD)
    }

    pub fn plain_home() -> PathBuf {
        Self::default_home_for("release")
    }

    pub fn dev_home() -> PathBuf {
        Self::default_home_for("dev")
    }

    /// The plain and -dev directories `migrate-dev` works on. `SANDBAR_HOME`, when set, names
    /// the plain side (and its sibling `<...>-dev`), which keeps the command usable with a
    /// scratch directory; a normal run uses the platform defaults.
    pub fn migration_dirs() -> (PathBuf, PathBuf) {
        if let Some(h) = std::env::var_os("SANDBAR_HOME").filter(|v| !v.is_empty()) {
            let plain = PathBuf::from(h);
            let mut name = plain.as_os_str().to_os_string();
            name.push("-dev");
            return (plain, PathBuf::from(name));
        }
        (Self::plain_home(), Self::dev_home())
    }

    /// Refuse a data directory that is sandbar's old location shared with things sandbar
    /// did not create. Only `~/.sandbar` (or a path inside it) is checked: that tree belongs
    /// to the old system. Returns the names of the foreign entries.
    pub fn foreign_entries(home: &Path) -> Vec<String> {
        let legacy = PathBuf::from(format!("{}/.sandbar", std::env::var("HOME").unwrap_or_default()));
        let inside = home == legacy || home.starts_with(&legacy);
        if !inside {
            return Vec::new();
        }
        let mut canon = legacy.clone();
        if let Ok(c) = std::fs::canonicalize(&legacy) {
            canon = c;
        }
        let _ = &canon;
        let Ok(rd) = std::fs::read_dir(&legacy) else { return Vec::new() };
        let mut foreign: Vec<String> = rd
            .flatten()
            .filter(|e| !OURS.contains(&e.file_name().to_string_lossy().as_ref()))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        foreign.sort();
        foreign
    }

    /// The named refusal `setup` and `up` give for a shared legacy directory.
    pub fn refuse_shared_legacy(home: &Path) -> anyhow::Result<()> {
        let foreign = Self::foreign_entries(home);
        if foreign.is_empty() {
            return Ok(());
        }
        let n = foreign.len();
        bail!("data-directory-shared: SANDBAR_HOME={} is inside ~/.sandbar, which holds {n} entries sandbar did not create ({}); that tree belongs to the old system. Unset SANDBAR_HOME to use the default ({}), or point SANDBAR_HOME at a directory of sandbar's own", home.display(), foreign.iter().take(6).cloned().collect::<Vec<_>>().join(", "), Self::default_home().display())
    }

    /// The data directory, created when missing (mode 700 for a fresh one).
    pub fn new() -> anyhow::Result<Paths> {
        let home = Self::detect();
        if !home.exists() {
            std::fs::create_dir_all(&home).with_context(|| format!("cannot create {}", home.display()))?;
            let _ = std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700));
        }
        for d in ["secrets", "gateway", "run", "log", "releases"] {
            let p = home.join(d);
            if !p.exists() {
                std::fs::create_dir_all(&p).with_context(|| format!("cannot create {}", p.display()))?;
                let mode = if d == "secrets" { 0o700 } else { 0o755 };
                let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode));
            }
        }
        Ok(Paths { home })
    }

    pub fn secrets(&self) -> PathBuf {
        self.home.join("secrets")
    }
    /// The gateway's configuration: the only file holding the provider key.
    pub fn gateway_config(&self) -> PathBuf {
        self.secrets().join("model-gateway.toml")
    }
    /// The gateway's state directory (its SQLite: tokens and usage).
    pub fn gateway_state(&self) -> PathBuf {
        self.home.join("gateway")
    }
    pub fn temporal_db(&self) -> PathBuf {
        self.home.join("temporal.db")
    }
    pub fn run(&self) -> PathBuf {
        self.home.join("run")
    }
    /// Installed releases, and the mutable file naming the selected one.
    pub fn releases(&self) -> PathBuf {
        self.home.join("releases")
    }
    pub fn releases_current(&self) -> PathBuf {
        self.releases().join("current")
    }
    pub fn log(&self) -> PathBuf {
        self.home.join("log")
    }
    pub fn record(&self, name: &str) -> PathBuf {
        self.run().join(format!("{name}.json"))
    }

    pub fn try_ports(&self) -> anyhow::Result<Ports> {
        Ports::from_file(&self.home)
    }

    /// The five ports, with a malformed file falling back to the defaults for callers that
    /// cannot return an error. Commands that can report it use `try_ports`.
    pub fn ports(&self) -> Ports {
        self.try_ports().unwrap_or_default()
    }

    pub fn api_port(&self) -> u16 {
        self.ports().api_port
    }

    pub fn gateway_proxy_port(&self) -> u16 {
        self.ports().gateway_proxy_port
    }

    pub fn gateway_admin_port(&self) -> u16 {
        self.ports().gateway_admin_port
    }

    pub fn temporal_port(&self) -> u16 {
        self.ports().temporal_port
    }

    pub fn temporal_ui_port(&self) -> u16 {
        self.ports().temporal_ui_port
    }

    /// Rewrite the gateway configuration's listen lines to the resolved ports. This keeps the
    /// gateway on the same one resolution as everything else even when ports.json was added
    /// after `setup` (the migration case); the key and every other line stay untouched.
    pub fn sync_gateway_ports(&self, ports: &Ports) -> anyhow::Result<()> {
        let path = self.gateway_config();
        let text = std::fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;
        let proxy = format!("127.0.0.1:{}", ports.gateway_proxy_port);
        let admin = format!("127.0.0.1:{}", ports.gateway_admin_port);
        let (text, a) = replace_listen(&text, "listen_proxy", &proxy);
        let (text, b) = replace_listen(&text, "listen_admin", &admin);
        if !a && !b {
            return Ok(());
        }
        write_private(&path, text.as_bytes())
    }
}

/// Replace `key = "..."` with `key = "value"`, preserving the rest of the file. Returns
/// whether the key was present (and therefore changed).
fn replace_listen(text: &str, key: &str, value: &str) -> (String, bool) {
    let mut out = String::with_capacity(text.len());
    let mut found = false;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start();
        let is_key = trimmed.strip_prefix(key).is_some_and(|rest| rest.trim_start().starts_with('='));
        if is_key {
            let indent = &line[..line.len() - trimmed.len()];
            let ending = if line.ends_with("\r\n") { "\r\n" } else if line.ends_with('\n') { "\n" } else { "" };
            out.push_str(indent);
            out.push_str(&format!("{key} = \"{value}\"{ending}"));
            found = true;
        } else {
            out.push_str(line);
        }
    }
    (out, found)
}

/// Write a file that may hold the provider key: mode 600, created atomically.
pub fn write_private(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let dir = path.parent().context("no parent")?;
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    let tmp = dir.join(format!(".{}.tmp-{}", path.file_name().unwrap().to_string_lossy(), std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp).with_context(|| format!("cannot write {}", tmp.display()))?;
        f.write_all(bytes)?;
    }
    std::fs::rename(&tmp, path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(())
}

/// Write the five resolved ports. This is the file `migrate-dev` leaves behind, and the file
/// `setup` writes so custom gateway ports survive later `up` calls.
pub fn write_ports(home: &Path, ports: &Ports) -> anyhow::Result<()> {
    std::fs::create_dir_all(home).with_context(|| format!("cannot create {}", home.display()))?;
    let path = home.join("ports.json");
    let tmp = home.join(format!(".ports.json.tmp-{}", std::process::id()));
    let v = json!({
        "api_port": ports.api_port,
        "gateway_proxy_port": ports.gateway_proxy_port,
        "gateway_admin_port": ports.gateway_admin_port,
        "temporal_port": ports.temporal_port,
        "temporal_ui_port": ports.temporal_ui_port,
    });
    std::fs::write(&tmp, serde_json::to_vec_pretty(&v)?).with_context(|| format!("cannot write {}", tmp.display()))?;
    std::fs::rename(&tmp, &path).with_context(|| format!("cannot write {}", path.display()))?;
    Ok(())
}

pub fn env_port(name: &str) -> Option<u16> {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok())
}

/// The listener ports written into the gateway's configuration. Kept for callers that inspect
/// an existing configuration; `up` now resolves both ports through `Paths::try_ports`.
pub fn gateway_ports(config: &Path) -> anyhow::Result<(String, String)> {
    let text = std::fs::read_to_string(config).with_context(|| format!("cannot read {}", config.display()))?;
    let v: toml::Value = toml::from_str(&text).with_context(|| format!("cannot parse {}", config.display()))?;
    let proxy = v.get("listen_proxy").and_then(toml::Value::as_str).unwrap_or("127.0.0.1:8793").to_owned();
    let admin = v.get("listen_admin").and_then(toml::Value::as_str).unwrap_or("127.0.0.1:8794").to_owned();
    Ok((proxy, admin))
}

/// A process record written by `up`: `{"pid", "command", "port", "started_at", ...}`.
pub fn read_record(path: &Path) -> Option<Value> {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok())
}

pub fn write_record(path: &Path, v: &Value) -> anyhow::Result<()> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    std::fs::write(path, serde_json::to_vec_pretty(v)?)?;
    Ok(())
}

pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

pub fn record_for(pid: u32, command: &str, port: u16, extra: Value) -> Value {
    let mut v = json!({ "pid": pid, "command": command, "port": port, "started_at": now() });
    if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
        for (k, val) in e {
            o.insert(k.clone(), val.clone());
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_is_the_platform_data_directory() {
        let h = Paths::default_home();
        let suffix = if BUILD == "release" { "sandbar" } else { "sandbar-dev" };
        if cfg!(target_os = "macos") {
            assert!(h.ends_with(&format!("Library/Application Support/{suffix}")), "{}", h.display());
        } else {
            assert!(h.ends_with(&format!("share/{suffix}")) || h.ends_with(suffix), "{}", h.display());
        }
    }

    #[test]
    fn a_release_default_keeps_the_plain_directory_and_a_dev_default_gets_the_suffix() {
        let dev = Paths::default_home_for("dev");
        let release = Paths::default_home_for("release");
        assert_ne!(dev, release);
        assert_eq!(dev, Paths::default_home_for("anything-else"), "only release is special");
        assert!(dev.to_string_lossy().ends_with("sandbar-dev"), "{}", dev.display());
        assert!(release.to_string_lossy().ends_with("sandbar"), "{}", release.display());
        assert_eq!(PathBuf::from(format!("{}-dev", release.display())), dev);
    }

    #[test]
    fn ports_come_from_the_file_with_the_defaults_for_missing_keys() {
        let d = crate::test_dir("paths-ports-default");
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(Ports::from_file(&d).unwrap(), Ports::default());
        std::fs::write(d.join("ports.json"), r#"{"api_port": 9000}"#).unwrap();
        let p = Ports::from_file(&d).unwrap();
        assert_eq!(p, Ports { api_port: 9000, ..Ports::default() });
        std::fs::write(
            d.join("ports.json"),
            r#"{"api_port": 9000, "gateway_proxy_port": 9003, "gateway_admin_port": 9004, "temporal_port": 7334, "temporal_ui_port": 8334}"#,
        )
        .unwrap();
        let p = Ports::from_file(&d).unwrap();
        assert_eq!(Ports { api_port: 9000, gateway_proxy_port: 9003, gateway_admin_port: 9004, temporal_port: 7334, temporal_ui_port: 8334 }, p);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_migrated_development_instance_has_its_own_ports() {
        let p = Ports::dev_instance();
        assert_eq!((p.api_port, p.gateway_proxy_port, p.gateway_admin_port, p.temporal_port, p.temporal_ui_port), (8890, 8893, 8894, 7334, 8334));
        assert_ne!(p, Ports::default());
    }

    #[test]
    fn only_entries_inside_the_legacy_directory_are_checked() {
        let d = crate::test_dir("paths-test");
        assert!(Paths::foreign_entries(&d).is_empty(), "a directory of our own is never checked against the legacy tree");
        // The legacy tree of this machine: whatever is there that is not ours is foreign.
        let legacy = PathBuf::from(format!("{}/.sandbar", std::env::var("HOME").unwrap_or_default()));
        if legacy.is_dir() {
            for f in Paths::foreign_entries(&legacy) {
                assert!(!OURS.contains(&f.as_str()), "{f}");
            }
        }
    }
}
