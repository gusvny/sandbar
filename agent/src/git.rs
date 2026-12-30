//! Git reads and the command runs an agent round depends on.
//!
//! A developer round reads HEAD, lists what changed and makes its commit; a reviewer round
//! reads HEAD and the changed paths. These two helpers moved here from
//! `control::project` (which re-exports them) so the runtime does not reach back into the
//! control plane: they run `git` and say what it printed, nothing more.
#![allow(unreachable_pub)]
use std::path::Path;
use std::process::Command;

use anyhow::{Context as _, bail};

pub fn git(dir: &Path, args: &[&str]) -> anyhow::Result<String> {
    Ok(git_raw(dir, args)?.trim().to_owned())
}

/// Like `git`, but the stdout is returned exactly as git wrote it (a diff's leading spaces
/// and trailing newline are content).
pub fn git_raw(dir: &Path, args: &[&str]) -> anyhow::Result<String> {
    Ok(String::from_utf8_lossy(&git_bytes(dir, args)?).into_owned())
}

pub fn git_bytes(dir: &Path, args: &[&str]) -> anyhow::Result<Vec<u8>> {
    let out = Command::new("git")
        .args(["-C", &dir.to_string_lossy()])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .context("cannot run git")?;
    if !out.status.success() {
        bail!("git {} in {} exited {}: {}", args.join(" "), dir.display(), out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(out.stdout)
}
