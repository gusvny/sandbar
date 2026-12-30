//! `sandbar ui`: open the native front-end without knowing where its binary lives.
//!
//! Resolution is one ordered rule: `SANDBAR_UI_BIN`, the directory of the running `sandbar`,
//! the directory recorded for the release the control plane was started from, and, for a
//! development build only, the repository this binary was built from. The front-end itself
//! discovers the control-plane port; this command only starts it detached and forwards the
//! arguments unchanged.
#![allow(unreachable_pub)]
use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail};
use serde_json::{Value, json};

use crate::cli::paths::{self, Paths};
use crate::cli::procs;

const UI_BINARY: &str = "sandbar-ui";
const BUILD_COMMAND: &str = "cd ui && cargo build --release";

/// Which rule supplied the front-end binary (useful in errors and records).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiSource {
    Environment,
    Sibling,
    Release,
    Repository,
}

impl UiSource {
    fn label(self) -> &'static str {
        match self {
            UiSource::Environment => "SANDBAR_UI_BIN",
            UiSource::Sibling => "next to sandbar",
            UiSource::Release => "the running release",
            UiSource::Repository => "the development repository",
        }
    }
}

fn missing(env: Option<&Path>, running: Option<&Path>, release: Option<&Path>, repository: Option<&Path>) -> anyhow::Error {
    let mut tried = Vec::new();
    if let Some(p) = env {
        tried.push(format!("SANDBAR_UI_BIN={}", p.display()));
    }
    if let Some(d) = running {
        tried.push(d.join(UI_BINARY).display().to_string());
    }
    if let Some(d) = release {
        tried.push(d.join("bin").join(UI_BINARY).display().to_string());
    }
    if let Some(d) = repository {
        tried.push(d.join("ui/target/release").join(UI_BINARY).display().to_string());
    }
    let tried = if tried.is_empty() { "no candidates".to_owned() } else { tried.join(", ") };
    anyhow::anyhow!("ui-binary-missing: no front-end binary found ({tried}); build it with `{BUILD_COMMAND}`")
}

/// Resolve the front-end binary from the four inputs, in the order the command promises.
/// This is deliberately independent of the process environment and the running installation;
/// the caller supplies both, and the filesystem only decides whether a named candidate exists.
pub fn resolve_ui_binary(
    env: Option<&Path>,
    running_binary_dir: Option<&Path>,
    release_dir: Option<&Path>,
    repository_dir: Option<&Path>,
) -> anyhow::Result<(PathBuf, UiSource)> {
    if let Some(path) = env {
        if path.is_file() {
            return Ok((path.to_path_buf(), UiSource::Environment));
        }
        // An explicit path that is wrong is named as such instead of silently falling through:
        // the user asked for that binary.
        bail!("ui-binary-missing: SANDBAR_UI_BIN={} is not a file; build it with `{BUILD_COMMAND}`", path.display());
    }
    let candidates = [
        (running_binary_dir.map(|d| d.join(UI_BINARY)), UiSource::Sibling),
        (release_dir.map(|d| d.join("bin").join(UI_BINARY)), UiSource::Release),
        (repository_dir.map(|d| d.join("ui/target/release").join(UI_BINARY)), UiSource::Repository),
    ];
    for (path, source) in candidates {
        if let Some(path) = path {
            if path.is_file() {
                return Ok((path, source));
            }
        }
    }
    Err(missing(env, running_binary_dir, release_dir, repository_dir))
}

/// The release directory named by a serve record. New records carry `release_dir` beside the
/// `release` version; records written before that field fall back to `<home>/releases/<version>`.
fn release_dir_from_record(p: &Paths, record: &Value) -> Option<PathBuf> {
    if let Some(dir) = record.get("release_dir").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let release = record.get("release")?;
    if let Some(version) = release.as_str().filter(|s| !s.trim().is_empty()) {
        return Some(crate::cli::release::release_dir(p, version));
    }
    // Tolerate a structured record as well: {"release": {"version": ..., "dir": ...}}.
    let version = release.get("version").and_then(Value::as_str).filter(|s| !s.trim().is_empty());
    let dir = release.get("dir").or_else(|| release.get("directory")).and_then(Value::as_str).filter(|s| !s.trim().is_empty());
    match (dir, version) {
        (Some(dir), _) => Some(PathBuf::from(dir)),
        (None, Some(version)) => Some(crate::cli::release::release_dir(p, version)),
        (None, None) => None,
    }
}

fn recorded_release_dir(p: &Paths) -> Option<PathBuf> {
    let record = paths::read_record(&p.record("serve"))?;
    release_dir_from_record(p, &record)
}

/// Start the selected front-end with the caller's arguments unchanged (a shell expansion is
/// never involved), detached from this process, and record its pid under `run/ui.json`.
fn start_ui_at(p: &Paths, bin: &Path, argv: &[String]) -> anyhow::Result<u32> {
    let mut cmd = std::process::Command::new(bin);
    cmd.args(argv).env("SANDBAR_HOME", &p.home);
    // No cwd change: a relative SANDBAR_UI_BIN is resolved where the user launched us.
    let pid = procs::spawn_detached(cmd, &p.log().join("ui.log"), None)?;
    let record = paths::record_for(pid, &bin.to_string_lossy(), 0, json!({"args": argv}));
    if let Err(e) = paths::write_record(&p.record("ui"), &record) {
        let _ = procs::stop(pid, std::time::Duration::from_secs(1));
        return Err(e);
    }
    Ok(pid)
}

pub fn run(argv: &[String]) -> anyhow::Result<()> {
    let p = Paths::new()?;
    let exe = std::env::current_exe().context("cannot find my own path")?;
    let running_dir = exe.parent().map(Path::to_path_buf);
    let env = std::env::var_os("SANDBAR_UI_BIN").map(PathBuf::from);
    let release = recorded_release_dir(&p);
    let repository = if paths::BUILD == "dev" { option_env!("SANDBAR_REPOSITORY").map(PathBuf::from) } else { None };
    let (bin, source) = resolve_ui_binary(env.as_deref(), running_dir.as_deref(), release.as_deref(), repository.as_deref())?;
    let pid = start_ui_at(&p, &bin, argv)?;
    println!("{}", procs::line("front-end", "started", pid, json!({"source": source.label(), "binary": bin.to_string_lossy()})));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"x").unwrap();
    }

    #[test]
    fn the_environment_names_the_binary_first() {
        let d = crate::test_dir("ui-rule-env");
        let env = d.join("env").join(UI_BINARY);
        let sibling = d.join("bin").join(UI_BINARY);
        let release = d.join("release").join("bin").join(UI_BINARY);
        let repo = d.join("repo/ui/target/release").join(UI_BINARY);
        for p in [&env, &sibling, &release, &repo] {
            touch(p);
        }
        let (got, source) = resolve_ui_binary(Some(&env), Some(sibling.parent().unwrap()), Some(release.parent().unwrap().parent().unwrap()), Some(&d.join("repo"))).unwrap();
        assert_eq!(got, env);
        assert_eq!(source, UiSource::Environment);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_sibling_of_the_running_sandbar_is_next() {
        let d = crate::test_dir("ui-rule-sibling");
        let sibling = d.join("bin").join(UI_BINARY);
        let release = d.join("release").join("bin").join(UI_BINARY);
        let repo = d.join("repo/ui/target/release").join(UI_BINARY);
        for p in [&sibling, &release, &repo] {
            touch(p);
        }
        let (got, source) = resolve_ui_binary(None, Some(sibling.parent().unwrap()), Some(release.parent().unwrap().parent().unwrap()), Some(&d.join("repo"))).unwrap();
        assert_eq!(got, sibling);
        assert_eq!(source, UiSource::Sibling);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_running_release_is_used_when_no_sibling_exists() {
        let d = crate::test_dir("ui-rule-release");
        let release = d.join("release").join("bin").join(UI_BINARY);
        let repo = d.join("repo/ui/target/release").join(UI_BINARY);
        for p in [&release, &repo] {
            touch(p);
        }
        let (got, source) = resolve_ui_binary(None, Some(&d.join("bin")), Some(release.parent().unwrap().parent().unwrap()), Some(&d.join("repo"))).unwrap();
        assert_eq!(got, release);
        assert_eq!(source, UiSource::Release);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_development_build_falls_back_to_the_repository() {
        let d = crate::test_dir("ui-rule-repo");
        let repo = d.join("repo");
        let binary = repo.join("ui/target/release").join(UI_BINARY);
        touch(&binary);
        let (got, source) = resolve_ui_binary(None, Some(&d.join("bin")), Some(&d.join("release")), Some(&repo)).unwrap();
        assert_eq!(got, binary);
        assert_eq!(source, UiSource::Repository);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn no_binary_refuses_with_the_build_command() {
        let d = crate::test_dir("ui-rule-none");
        let e = resolve_ui_binary(None, Some(&d.join("bin")), Some(&d.join("release")), Some(&d.join("repo"))).unwrap_err().to_string();
        assert!(e.contains("ui-binary-missing"), "{e}");
        assert!(e.contains(BUILD_COMMAND), "{e}");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_record_carries_the_pid_and_the_arguments() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = crate::test_dir("ui-record");
        std::fs::create_dir_all(&d).unwrap();
        let p = Paths { home: d.join("home") };
        let bin = d.join(UI_BINARY);
        std::fs::write(&bin, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let argv = vec!["--project".to_owned(), "demo".to_owned(), "--rail".to_owned(), "tasks".to_owned()];
        let pid = start_ui_at(&p, &bin, &argv).unwrap();
        let record = paths::read_record(&p.record("ui")).unwrap();
        assert_eq!(record.get("pid").and_then(Value::as_u64), Some(pid as u64));
        assert_eq!(record.get("command").and_then(Value::as_str), Some(bin.to_string_lossy().as_ref()));
        assert_eq!(record.get("args"), Some(&json!(argv)));
        assert!(procs::alive(pid), "the front-end started");
        // Reap the direct child so this test does not leave a zombie behind.
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGKILL);
            libc::waitpid(pid as libc::pid_t, std::ptr::null_mut(), 0);
        }
        let _ = std::fs::remove_dir_all(d);
    }
}
