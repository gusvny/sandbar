#![allow(unreachable_pub)]
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use anyhow::{Context as _, bail};

use crate::types::RepoTarget;

#[derive(Debug, Clone)]
pub struct Copy {
    pub repo: String,
    pub path: PathBuf,
    pub commit: String,
    source: PathBuf,
}

pub struct ExperimentCopies {
    root: PathBuf,
    repos: Vec<RepoTarget>,
    made: Mutex<Vec<Copy>>,
}

impl ExperimentCopies {
    pub fn new(state_dir: &Path, repos: &[RepoTarget]) -> ExperimentCopies {
        ExperimentCopies { root: state_dir.join("experiment"), repos: repos.to_vec(), made: Mutex::new(Vec::new()) }
    }

    pub fn ensure(&self) -> anyhow::Result<Vec<Copy>> {
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        if !made.is_empty() || self.repos.is_empty() {
            return Ok(made.clone());
        }
        let mut out: Vec<Copy> = Vec::new();
        for repo in &self.repos {
            match self.one(repo) {
                Ok(copy) => out.push(copy),
                Err(e) => {
                    for copy in &out {
                        forget(copy);
                    }
                    let _ = fs::remove_dir_all(&self.root);
                    return Err(e);
                }
            }
        }
        *made = out.clone();
        Ok(out)
    }

    fn one(&self, repo: &RepoTarget) -> anyhow::Result<Copy> {
        let dest = self.root.join(worktree_name(&repo.id)?);
        let head = crate::git::git(Path::new(&repo.worktree), &["rev-parse", "HEAD"])?;
        if head.is_empty() {
            bail!("the reviewed worktree {} has no commit to copy", repo.worktree);
        }
        add(&repo.worktree, &dest, &head)?;
        Ok(Copy { repo: repo.id.clone(), path: dest, commit: head, source: PathBuf::from(&repo.worktree) })
    }

    pub fn dispose(&self) {
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        for copy in made.iter() {
            forget(copy);
        }
        made.clear();
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Drop for ExperimentCopies {
    fn drop(&mut self) {
        self.dispose();
    }
}

fn worktree_name(id: &str) -> anyhow::Result<&str> {
    if id.is_empty() || id.contains('/') || id.contains('\\') || id.contains("..") {
        bail!("repository id {id:?} cannot name an experiment copy");
    }
    Ok(id)
}

fn forget(copy: &Copy) {
    let dest = copy.path.to_string_lossy().into_owned();
    let _ = crate::git::git(&copy.source, &["worktree", "remove", "--force", &dest]);
    let _ = crate::git::git(&copy.source, &["worktree", "prune"]);
    let _ = fs::remove_dir_all(&copy.path);
}

fn add(worktree: &str, dest: &Path, commit: &str) -> anyhow::Result<()> {
    let source = Path::new(worktree);
    if !source.is_dir() {
        bail!("the reviewed worktree {} is not there", source.display());
    }
    let dest_text = dest.to_string_lossy().into_owned();
    let _ = crate::git::git(source, &["worktree", "remove", "--force", &dest_text]);
    let _ = crate::git::git(source, &["worktree", "prune"]);
    remove_dir(dest)?;
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).with_context(|| format!("cannot create {}", parent.display()))?;
    }
    let mut last = String::new();
    for _ in 0..2 {
        let out = Command::new("git")
            .args(["-C", worktree, "worktree", "add", "--detach", "-q", &dest_text, commit])
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .context("cannot run git")?;
        if out.status.success() {
            return Ok(());
        }
        last = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        let _ = fs::remove_dir_all(dest);
        let _ = crate::git::git(source, &["worktree", "prune"]);
    }
    bail!("git worktree add for {} failed: {last}", dest.display())
}

fn remove_dir(path: &Path) -> anyhow::Result<()> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(anyhow::anyhow!("cannot remove {}: {e}", path.display())),
    }
}
