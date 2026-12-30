//! Serialized git worktree operations for one repository.
//!
//! Git's worktree commands mutate the repository's `.git/worktrees` directory. Two tasks on
//! one repository run them concurrently (one opens, another closes), and a `worktree prune`
//! that overtakes a `worktree add` still in progress deletes the add's half-made entry; the
//! add then fails. Every task-worktree create, remove and prune therefore takes the same
//! per-repository lock before it runs git.
//!
//! The lock is a file inside the repository's git directory, created atomically. A waiter
//! polls for a bounded time. A lock left behind by a dead process is taken over at once (its
//! recorded pid is no longer alive); a file that got no pid yet is only taken over once it is
//! older than a few minutes, so a live owner's lock is never stolen. A crash cannot block the
//! repository forever.
#![allow(unreachable_pub)]
use std::fs::{self, File, OpenOptions};
use std::io::{Read as _, Write as _};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};

const LOCK_NAME: &str = "sandbar-worktrees.lock";
/// How long a normal operation waits for another one on the same repository.
const LOCK_WAIT: Duration = Duration::from_secs(30);
/// A lock older than this whose pid is dead is stale and can be taken over.
const STALE_AFTER: Duration = Duration::from_secs(5 * 60);
const POLL: Duration = Duration::from_millis(25);

/// The lock that serializes worktree operations in one repository. Dropping it releases the
/// lock and removes its file.
pub struct RepoLock {
    path: PathBuf,
    _file: File,
}

impl Drop for RepoLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn pid_alive(pid: u32) -> bool {
    // kill(pid, 0): success or EPERM means a process is there.
    let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
    r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// The repository's git directory, whether `.git` is a directory (main checkout) or a file
/// naming one (another worktree). For a linked worktree this is the per-worktree
/// administrative directory (`.git/worktrees/<name>`), not the repository's shared `.git`;
/// `common_git_dir_of` walks up to the shared one.
pub(crate) fn git_dir_of(repo: &Path) -> anyhow::Result<PathBuf> {
    let dot_git = repo.join(".git");
    let meta = fs::metadata(&dot_git).with_context(|| format!("{} has no .git", repo.display()))?;
    if meta.is_dir() {
        return Ok(dot_git);
    }
    let text = fs::read_to_string(&dot_git).with_context(|| format!("cannot read {}", dot_git.display()))?;
    let target = text.trim().strip_prefix("gitdir:").with_context(|| format!("{} does not name a git directory", dot_git.display()))?.trim();
    let p = PathBuf::from(target);
    Ok(if p.is_absolute() { p } else { repo.join(p) })
}

/// Join `path` with `relative`, resolving `.` and `..` lexically (no filesystem access, so a
/// symlinked checkout keeps the spelling the caller used).
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// The git directory every worktree of `repo` shares: the lock lives there so that two tasks'
/// worktrees of one repository serialize with each other and with `create`/`remove`/`prune`.
/// A linked worktree's `.git` file names `.git/worktrees/<name>`, whose `commondir` file names
/// the repository's own `.git` (`../..`); the main checkout has no `commondir` and is its own
/// common directory.
pub(crate) fn common_git_dir_of(repo: &Path) -> anyhow::Result<PathBuf> {
    let dir = git_dir_of(repo)?;
    let Ok(text) = fs::read_to_string(dir.join("commondir")) else { return Ok(dir) };
    let target = text.trim();
    if target.is_empty() {
        return Ok(dir);
    }
    let target = PathBuf::from(target);
    Ok(normalize(&if target.is_absolute() { target } else { dir.join(target) }))
}

fn lock_is_stale(path: &Path, stale_after: Duration) -> bool {
    let Ok(meta) = fs::metadata(path) else { return false };
    let mut text = String::new();
    if let Ok(mut f) = File::open(path) {
        let _ = f.read_to_string(&mut text);
    }
    // A recorded pid that is no longer alive is a dead owner: take the lock over at once, so a
    // killed process (a landing killed mid-step, 08-fault A3) does not block the retry for
    // minutes. An empty file is the instant between `create_new` and the pid write: only age
    // may make that one stale, so a live owner's fresh lock is never stolen.
    if let Some(pid) = text.lines().next().and_then(|l| l.trim().parse::<u32>().ok()) {
        return !pid_alive(pid);
    }
    let age = meta.modified().ok().and_then(|t| t.elapsed().ok()).unwrap_or_default();
    age > stale_after
}

fn lock_repo_with(repo: &Path, wait: Duration, stale_after: Duration) -> anyhow::Result<RepoLock> {
    let dir = common_git_dir_of(repo)?;
    let path = dir.join(LOCK_NAME);
    let start = Instant::now();
    loop {
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                writeln!(file, "{}", std::process::id()).with_context(|| format!("cannot write {}", path.display()))?;
                file.flush().ok();
                return Ok(RepoLock { path, _file: file });
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if lock_is_stale(&path, stale_after) {
                    // The recorded process is gone (or the file never got a pid and is old):
                    // take it over.
                    match fs::remove_file(&path) {
                        Ok(()) => continue,
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                        Err(e) => return Err(e).with_context(|| format!("cannot take over stale worktree lock {}", path.display())),
                    }
                }
                if start.elapsed() >= wait {
                    let owner = fs::read_to_string(&path).ok().and_then(|s| s.lines().next().and_then(|l| l.trim().parse::<u32>().ok()));
                    bail!("timed out after {}s waiting for the worktree lock{}", wait.as_secs(), owner.map(|p| format!(" (pid {p})")).unwrap_or_default());
                }
                std::thread::sleep(POLL);
            }
            Err(e) => return Err(e).with_context(|| format!("cannot create worktree lock {}", path.display())),
        }
    }
}

fn lock_repo(repo: &Path) -> anyhow::Result<RepoLock> {
    lock_repo_with(repo, LOCK_WAIT, STALE_AFTER)
}

/// Take the repository's worktree lock for one landing. `repo` may be the main checkout or any
/// of the repository's task worktrees: the lock is the one file in the git directory they all
/// share (`<repo>/.git/sandbar-worktrees.lock`), the same one task-worktree create/remove/prune
/// and the close's kept-branch writes take. A landing reads the tip, re-checks it and moves the
/// ref, so two tasks landing into the same second serialize instead of racing the
/// compare-and-swap.
pub(crate) fn lock(repo: &Path) -> anyhow::Result<RepoLock> {
    lock_repo(repo)
}

fn git(repo: &Path, args: &[&str]) -> anyhow::Result<String> {
    Ok(crate::project::git(repo, args)?)
}

fn remove_path(path: &Path) -> anyhow::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(path).with_context(|| format!("cannot remove {}", path.display())),
        Ok(_) => fs::remove_file(path).with_context(|| format!("cannot remove {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).with_context(|| format!("cannot inspect {}", path.display())),
    }
}

/// Create `worktree` detached at `start`, serialized with every other worktree operation on
/// `repo`. A leftover worktree of a previous run with the same name is removed first. When
/// `git worktree add` fails, its half-made entry is pruned under the same lock and the
/// worktree directory is removed, so a refused task leaves no worktree behind.
pub fn create(repo: &Path, worktree: &Path, start: &str) -> anyhow::Result<()> {
    let _lock = lock_repo(repo)?;
    let wt = worktree.to_string_lossy();
    // A leftover worktree of a previous run with this name (a killed run), then any stale
    // administrative entry, before the new one is made.
    let _ = git(repo, &["worktree", "remove", "--force", &wt]);
    let _ = git(repo, &["worktree", "prune"]);
    remove_path(worktree)?;
    if let Some(parent) = worktree.parent() {
        fs::create_dir_all(parent).with_context(|| format!("cannot create {}", parent.display()))?;
    }
    let out = Command::new("git")
        .args(["-C", &repo.to_string_lossy(), "worktree", "add", "--detach", "-q", &wt, start])
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .context("cannot run git")?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        // A failed add can leave a directory and an entry under .git/worktrees. Remove the
        // directory (and its now-empty task directory), then prune the entry, under the lock
        // still held here.
        let _ = remove_path(worktree);
        if let Some(parent) = worktree.parent() {
            let _ = fs::remove_dir(parent);
        }
        let _ = git(repo, &["worktree", "prune"]);
        bail!("git worktree add failed: {why}");
    }
    Ok(())
}

pub fn create_branch(repo: &Path, worktree: &Path, branch: &str, start: &str) -> anyhow::Result<()> {
    let _lock = lock_repo(repo)?;
    let wt = worktree.to_string_lossy();
    let _ = git(repo, &["worktree", "remove", "--force", &wt]);
    let _ = git(repo, &["worktree", "prune"]);
    remove_path(worktree)?;
    if let Some(parent) = worktree.parent() {
        fs::create_dir_all(parent).with_context(|| format!("cannot create {}", parent.display()))?;
    }
    let out = Command::new("git")
        .args(["-C", &repo.to_string_lossy(), "worktree", "add", "-q", "-B", branch, &wt, start])
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .context("cannot run git")?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        let _ = remove_path(worktree);
        if let Some(parent) = worktree.parent() {
            let _ = fs::remove_dir(parent);
        }
        let _ = git(repo, &["worktree", "prune"]);
        bail!("git worktree add -b {branch} failed: {why}");
    }
    Ok(())
}

/// Remove one task worktree and prune the repository's worktree entries, under one lock.
pub fn remove(repo: &Path, worktree: &Path) -> anyhow::Result<()> {
    let _lock = lock_repo(repo)?;
    let result = git(repo, &["worktree", "remove", "--force", &worktree.to_string_lossy()]);
    let _ = git(repo, &["worktree", "prune"]);
    result.map(|_| ())
}

/// Prune stale worktree entries for a repository, under its lock.
pub fn prune(repo: &Path) -> anyhow::Result<()> {
    let _lock = lock_repo(repo)?;
    git(repo, &["worktree", "prune"]).map(|_| ())
}

/// What keeping a task's commit on its branch did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeepOutcome {
    /// The branch now points at the task's commit (created, already there, or moved from an
    /// earlier commit this task produced). `previous` is the old tip when there was one.
    Kept { previous: Option<String> },
    /// A branch of that name exists at a commit this task did not produce. It is left alone.
    NotMoved { existing: String },
}

/// Keep `commit` reachable on `branch` in `repo`, under the repository's worktree lock.
///
/// A missing branch is created. An existing branch is moved only when its tip is one of
/// `produced` (commits this task made earlier); a branch a person could have moved is never
/// touched. The compare-and-swap update refuses a concurrent move instead of overwriting it.
pub fn keep_branch(repo: &Path, branch: &str, commit: &str, produced: &[String]) -> anyhow::Result<KeepOutcome> {
    if branch.trim().is_empty() || branch.starts_with('-') || branch.contains("..") || branch.contains(' ') {
        bail!("invalid branch name {branch:?}");
    }
    let _lock = lock_repo(repo)?;
    let refname = format!("refs/heads/{branch}");
    let existing = git(repo, &["rev-parse", "--verify", "--quiet", &refname]).ok().filter(|s| !s.is_empty());
    match existing {
        None => {
            git(repo, &["update-ref", &refname, commit])?;
            Ok(KeepOutcome::Kept { previous: None })
        }
        Some(tip) if tip == commit => Ok(KeepOutcome::Kept { previous: Some(tip) }),
        Some(tip) if produced.iter().any(|c| c == &tip) => {
            git(repo, &["update-ref", &refname, commit, &tip])?;
            Ok(KeepOutcome::Kept { previous: Some(tip) })
        }
        Some(tip) => Ok(KeepOutcome::NotMoved { existing: tip }),
    }
}


/// One repository's uncommitted work, kept without moving the worktree's HEAD or index.
#[derive(Debug, Clone)]
pub struct WipOutcome {
    pub branch: String,
    /// The WIP commit on the branch, when the branch was chosen.
    pub commit: Option<String>,
    /// The patch file, when committing on the branch was not possible.
    pub patch: Option<String>,
    pub note: Option<String>,
}

static WIP_INDEX: AtomicU64 = AtomicU64::new(0);

/// A temporary index file, removed when dropped. All WIP staging happens against it, so the
/// worktree's real index and HEAD are never changed.
struct TempIndex(PathBuf);

impl TempIndex {
    fn new(tag: &str) -> TempIndex {
        let path = std::env::temp_dir().join(format!(
            "sandbar-{tag}-{}-{}-index",
            std::process::id(),
            WIP_INDEX.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_file(&path);
        TempIndex(path)
    }

    fn env(&self) -> Vec<(&str, String)> {
        vec![("GIT_INDEX_FILE", self.0.to_string_lossy().into_owned())]
    }
}

impl Drop for TempIndex {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn git_out(repo: &Path, args: &[&str], envs: &[(&str, String)]) -> anyhow::Result<std::process::Output> {
    Command::new("git")
        .args(["-C", &repo.to_string_lossy()])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .envs(envs.iter().map(|(k, v)| (*k, v.clone())))
        .output()
        .context("cannot run git")
}

fn git_env(repo: &Path, args: &[&str], envs: &[(&str, String)]) -> anyhow::Result<String> {
    let out = git_out(repo, args, envs)?;
    if !out.status.success() {
        bail!("git {} in {} exited {}: {}", args.join(" "), repo.display(), out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn first_line(summary: &str) -> String {
    let line = summary.lines().next().unwrap_or("").trim();
    if line.is_empty() { "no summary".to_owned() } else { line.to_owned() }
}

/// Commit the worktree's current content on `branch`, using a temporary index and
/// `git commit-tree`; HEAD and the real index stay exactly as they were. An existing branch
/// whose tree already matches the worktree is left alone, so a close after a blocked end
/// does not add a duplicate WIP commit.
fn commit_wip(repo: &Path, branch: &str, status: &str, summary: &str) -> anyhow::Result<Option<(String, bool)>> {
    let index = TempIndex::new("wip");
    let env = index.env();
    git_env(repo, &["read-tree", "HEAD"], &env)?;
    git_env(repo, &["add", "-A"], &env)?;
    let tree = git_env(repo, &["write-tree"], &env)?;
    let head = crate::project::git(repo, &["rev-parse", "HEAD"])?;
    let refname = format!("refs/heads/{branch}");
    let existing = crate::project::git(repo, &["rev-parse", "--verify", "--quiet", &refname]).ok().filter(|s| !s.is_empty());
    if let Some(tip) = &existing {
        if crate::project::git(repo, &["rev-parse", &format!("{tip}^{{tree}}")]).ok().as_deref() == Some(tree.as_str()) {
            return Ok(Some((tip.clone(), true)));
        }
    }
    let message = format!(
        "wip: {status}: {}\n\nKept the agent's uncommitted changes on branch {branch}: the worktree's HEAD and index were not touched (a temporary index was used).\n",
        first_line(summary)
    );
    let commit = git_env(
        repo,
        &["-c", "user.name=sandbar-agent", "-c", "user.email=agent@sandbar.invalid", "commit-tree", &tree, "-p", &head, "-m", &message],
        &[],
    )?;
    match &existing {
        None => {
            crate::project::git(repo, &["update-ref", &refname, &commit])?;
        }
        Some(tip) if tip == &commit => {}
        Some(tip) => {
            // A previous WIP commit of this task (or an agent commit) is safe to move from.
            // Anything else may be a person's branch: leave it and fall back to the patch.
            let ours = tip == &head || crate::project::git(repo, &["merge-base", "--is-ancestor", &head, tip]).is_ok();
            if !ours {
                bail!("branch {branch} already exists at {tip}, which this task did not produce");
            }
            crate::project::git(repo, &["update-ref", &refname, &commit, tip])?;
        }
    }
    Ok(Some((commit.trim().to_owned(), false)))
}

/// Write the complete uncommitted diff (tracked changes and untracked files) to
/// `patch_path`. It is appended when another repository already wrote to the same file.
fn write_wip_patch(repo: &Path, patch_path: &Path, note: &str) -> anyhow::Result<()> {
    let index = TempIndex::new("wip-patch");
    let env = index.env();
    let diff = (|| -> anyhow::Result<String> {
        git_env(repo, &["read-tree", "HEAD"], &env)?;
        git_env(repo, &["add", "-A"], &env)?;
        git_env(repo, &["diff", "--cached", "--binary", "HEAD"], &env)
    })();
    let mut text = format!(
        "# sandbar WIP patch for {}: {}\n# The branch was not used; this patch is the kept work.\n",
        repo.display(),
        note.replace('\n', " ")
    );
    match diff {
        Ok(d) => text.push_str(&d),
        Err(e) => {
            // Last resort when staging itself is unavailable: the tracked diff, then each
            // untracked file as its own no-index diff.
            text.push_str(&format!("# temporary index unavailable: {e}\n"));
            text.push_str(&crate::project::git_raw(repo, &["diff", "--binary", "HEAD"]).unwrap_or_default());
            let untracked = crate::project::git_raw(repo, &["ls-files", "--others", "--exclude-standard", "-z"]).unwrap_or_default();
            for rel in untracked.split('\0').filter(|s| !s.is_empty()) {
                if let Ok(out) = Command::new("git")
                    .args(["-C", &repo.to_string_lossy(), "diff", "--no-index", "--binary", "--", "/dev/null", rel])
                    .env("GIT_TERMINAL_PROMPT", "0")
                    .output()
                {
                    text.push_str(&String::from_utf8_lossy(&out.stdout));
                }
            }
        }
    }
    if !text.ends_with('\n') {
        text.push('\n');
    }
    if let Some(parent) = patch_path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("cannot create {}", parent.display()))?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(patch_path).with_context(|| format!("cannot write {}", patch_path.display()))?;
    file.write_all(text.as_bytes()).with_context(|| format!("cannot write {}", patch_path.display()))?;
    Ok(())
}

/// Keep the worktree's uncommitted changes for a task: commit them on `sandbar/<task-id>`
/// without moving the worktree, or write `patch_path` when that is not possible. `None`
/// means the worktree was already clean.
pub fn keep_uncommitted(repo: &Path, branch: &str, status: &str, summary: &str, patch_path: &Path) -> anyhow::Result<Option<WipOutcome>> {
    if !repo.join(".git").exists() {
        return Ok(None);
    }
    let _lock = lock_repo(repo)?;
    let dirty = crate::project::git(repo, &["status", "--porcelain"])?;
    if dirty.trim().is_empty() {
        return Ok(None);
    }
    match commit_wip(repo, branch, status, summary) {
        Ok(Some((commit, already))) => Ok(Some(WipOutcome {
            branch: branch.to_owned(),
            commit: Some(commit),
            patch: None,
            note: Some(if already {
                format!("uncommitted changes already kept on branch {branch}")
            } else {
                format!("uncommitted changes kept on branch {branch}; the worktree's HEAD and index were not touched")
            }),
        })),
        Ok(None) => Ok(None),
        Err(e) => {
            write_wip_patch(repo, patch_path, &format!("could not commit on branch {branch}: {e}"))?;
            Ok(Some(WipOutcome {
                branch: branch.to_owned(),
                commit: None,
                patch: Some(patch_path.to_string_lossy().into_owned()),
                note: Some(format!("uncommitted changes written as a patch because committing on branch {branch} was not possible: {e}")),
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn repo(tag: &str) -> PathBuf {
        let d = crate::test_dir(tag);
        let repo = d.join("app");
        fs::create_dir_all(&repo).unwrap();
        let g = |a: &[&str]| crate::project::git(&repo, a).unwrap();
        g(&["init", "-q", "-b", "main"]);
        fs::write(repo.join("f"), "one").unwrap();
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
        repo
    }

    fn head(repo: &Path) -> String {
        crate::project::git(repo, &["rev-parse", "HEAD"]).unwrap()
    }

    fn entries(repo: &Path) -> String {
        crate::project::git(repo, &["worktree", "list", "--porcelain"]).unwrap()
    }

    #[test]
    fn the_lock_is_exclusive_between_two_threads() {
        let d = crate::test_dir("worktree-lock");
        let repo = d.join("app");
        fs::create_dir_all(repo.join(".git")).unwrap();
        let held = Arc::new(AtomicBool::new(false));
        let overlap = Arc::new(AtomicBool::new(false));

        let r1 = repo.clone();
        let held1 = held.clone();
        let t1 = std::thread::spawn(move || {
            let _lock = lock_repo(&r1).unwrap();
            held1.store(true, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(300));
            held1.store(false, Ordering::SeqCst);
        });
        while !held.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let r2 = repo.clone();
        let held2 = held.clone();
        let overlap2 = overlap.clone();
        let t2 = std::thread::spawn(move || {
            let _lock = lock_repo(&r2).unwrap();
            if held2.load(Ordering::SeqCst) {
                overlap2.store(true, Ordering::SeqCst);
            }
        });
        t1.join().unwrap();
        t2.join().unwrap();
        assert!(!overlap.load(Ordering::SeqCst), "a second thread entered while the first held the lock");
        assert!(!repo.join(".git").join(LOCK_NAME).exists(), "the lock file is removed when the guard drops");
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn a_task_worktree_locks_the_shared_git_directory_not_its_own() {
        let repo = repo("worktree-shared-lock");
        let d = repo.parent().unwrap().to_path_buf();
        let start = head(&repo);
        let mut wts = Vec::new();
        for name in ["261130-lock-a", "261130-lock-b"] {
            let wt = d.join("runs").join(name).join(format!("{name}-app"));
            create(&repo, &wt, &start).unwrap();
            wts.push(wt);
        }
        let (a, b) = (wts[0].clone(), wts[1].clone());
        // A linked worktree's `.git` file names its own administrative directory, which is
        // what `git_dir_of` returns: two worktrees would lock two different files there.
        assert_ne!(git_dir_of(&a).unwrap(), git_dir_of(&b).unwrap());
        assert!(git_dir_of(&a).unwrap().ends_with("261130-lock-a-app"));
        // The shared directory is the repository's own `.git` for both worktrees and for the
        // main checkout: one lock file for the repository.
        assert_eq!(common_git_dir_of(&a).unwrap(), std::fs::canonicalize(repo.join(".git")).unwrap());
        assert_eq!(common_git_dir_of(&b).unwrap(), std::fs::canonicalize(repo.join(".git")).unwrap());
        assert_eq!(std::fs::canonicalize(common_git_dir_of(&repo).unwrap()).unwrap(), std::fs::canonicalize(repo.join(".git")).unwrap());
        let lock_file = repo.join(".git").join(LOCK_NAME);

        let held = Arc::new(AtomicBool::new(false));
        let first = a.clone();
        let held1 = held.clone();
        let t = std::thread::spawn(move || {
            let _guard = lock(&first).unwrap();
            held1.store(true, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(900));
        });
        while !held.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        // A second task's worktree, and the main checkout, both wait on that one file.
        let from_other_worktree = lock_repo_with(&b, Duration::from_millis(150), Duration::from_secs(60));
        let e = from_other_worktree.err().expect("the second worktree must wait for the repository's lock");
        assert!(e.to_string().contains("timed out"), "{e}");
        assert!(lock_repo_with(&repo, Duration::from_millis(150), Duration::from_secs(60)).is_err(), "the main checkout waits on the same file");
        assert!(lock_file.exists(), "the lock file is the repository's one file");
        t.join().unwrap();
        assert!(!lock_file.exists(), "the guard removes the lock file");
        // After the release the second worktree takes the same file normally.
        let guard = lock(&b).unwrap();
        assert!(lock_file.exists());
        drop(guard);
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn a_lock_whose_recorded_process_is_gone_is_taken_over_at_once() {
        // A landing killed mid-step (08-fault A3) leaves the lock behind with a fresh mtime.
        // The retry must take it over without waiting out the age rule, or the landing would
        // stay blocked and the task would wait for a person.
        let d = crate::test_dir("worktree-dead-owner-lock");
        let repo = d.join("app");
        fs::create_dir_all(repo.join(".git")).unwrap();
        let mut child = Command::new("true").spawn().unwrap();
        let dead = child.id();
        child.wait().unwrap();
        let lock = repo.join(".git").join(LOCK_NAME);
        fs::write(&lock, format!("{dead}\n")).unwrap();
        let guard = lock_repo_with(&repo, Duration::from_millis(300), Duration::from_secs(300)).expect("a dead owner's lock is taken over at once, however fresh");
        assert!(lock.exists(), "the new owner holds the lock");
        assert_eq!(fs::read_to_string(&lock).unwrap().trim(), std::process::id().to_string());
        drop(guard);
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn a_stale_lock_from_a_dead_pid_is_taken_over() {
        let d = crate::test_dir("worktree-stale-lock");
        let repo = d.join("app");
        fs::create_dir_all(repo.join(".git")).unwrap();
        // A process that has certainly exited: its pid is then no longer alive.
        let mut child = Command::new("true").spawn().unwrap();
        let dead = child.id();
        child.wait().unwrap();
        let lock = repo.join(".git").join(LOCK_NAME);
        fs::write(&lock, format!("{dead}\n")).unwrap();
        let old = std::time::SystemTime::now() - Duration::from_secs(10 * 60);
        let f = File::options().write(true).open(&lock).unwrap();
        f.set_times(fs::FileTimes::new().set_modified(old)).unwrap();
        drop(f);

        let _guard = lock_repo_with(&repo, Duration::from_secs(2), Duration::from_secs(60)).expect("the dead pid's old lock is taken over");
        assert!(lock.exists(), "the new owner holds the lock");
        drop(_guard);
        assert!(!lock.exists(), "the overridden lock is released normally");
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn a_failed_creation_prunes_its_half_made_entry() {
        let repo = repo("worktree-failed-create");
        let d = repo.parent().unwrap().to_path_buf();
        let start = head(&repo);
        let wt = d.join("runs").join("261130-fail").join("261130-fail-app");
        // Make the checkout step fail after git has created the worktree's administrative
        // entry: the exact shape a failed create must clean up.
        let hook = repo.join(".git/hooks/post-checkout");
        fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
        let mut perms = fs::metadata(&hook).unwrap().permissions();
        use std::os::unix::fs::PermissionsExt as _;
        perms.set_mode(0o755);
        fs::set_permissions(&hook, perms).unwrap();

        let e = create(&repo, &wt, &start).unwrap_err();
        assert!(e.to_string().contains("git worktree add failed"), "{e}");
        assert!(!wt.exists(), "the half-made worktree directory is gone");
        let list = entries(&repo);
        assert!(!list.contains("261130-fail"), "the half-made entry is gone: {list}");
        assert_eq!(list.lines().filter(|l| l.starts_with("worktree ")).count(), 1, "only the main checkout is registered: {list}");
        assert!(!repo.join(".git/worktrees/261130-fail-app").exists(), "no administrative entry is left");
        assert!(!repo.join(".git").join(LOCK_NAME).exists(), "the failed create released the lock");
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn uncommitted_work_is_committed_on_the_task_branch_without_moving_head_or_index() {
        let repo = repo("worktree-wip");
        let d = repo.parent().unwrap().to_path_buf();
        let start = head(&repo);
        fs::write(repo.join("f"), "two").unwrap();
        fs::write(repo.join("new.txt"), "new").unwrap();
        let before = crate::project::git(&repo, &["status", "--porcelain"]).unwrap();
        let patch = d.join("run").join("agent-wip.patch");

        let kept = keep_uncommitted(&repo, "sandbar/261130-wip", "blocked", "Could not reach the knowledge repository\nsecond line", &patch).unwrap().unwrap();
        let sha = kept.commit.expect("the branch is the chosen path");
        assert_eq!(head(&repo), start, "HEAD is not moved");
        assert_eq!(crate::project::git(&repo, &["status", "--porcelain"]).unwrap(), before, "the worktree and its real index are unchanged");
        assert_eq!(crate::project::git(&repo, &["diff", "--cached", "--name-only"]).unwrap(), "", "nothing was staged in the real index");
        assert!(!patch.exists(), "no patch is written when the branch works");
        assert_eq!(kept.patch, None);

        let msg = crate::project::git(&repo, &["log", "-1", "--format=%B", &sha]).unwrap();
        assert!(msg.starts_with("wip: blocked: Could not reach the knowledge repository"), "{msg}");
        assert!(msg.contains("branch sandbar/261130-wip"), "the body says which path was chosen: {msg}");
        assert_eq!(crate::project::git(&repo, &["log", "-1", "--format=%an", &sha]).unwrap(), "sandbar-agent");
        assert_eq!(crate::project::git(&repo, &["show", &format!("{sha}:f")]).unwrap(), "two");
        assert_eq!(crate::project::git(&repo, &["show", &format!("{sha}:new.txt")]).unwrap(), "new", "untracked files are kept too");

        let again = keep_uncommitted(&repo, "sandbar/261130-wip", "canceled", "canceled", &patch).unwrap().unwrap();
        assert_eq!(again.commit.as_deref(), Some(sha.as_str()), "a second keep does not add a duplicate WIP commit");
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn an_unrelated_existing_task_branch_falls_back_to_a_complete_patch() {
        let repo = repo("worktree-wip-patch");
        let d = repo.parent().unwrap().to_path_buf();
        let start = head(&repo);
        // A branch of the task's name at a commit this task did not make: moving it would be
        // wrong, so the WIP goes to the patch file instead.
        let tree = crate::project::git(&repo, &["rev-parse", "HEAD^{tree}"]).unwrap();
        let unrelated = crate::project::git(&repo, &["-c", "user.name=t", "-c", "user.email=t@x", "commit-tree", &tree, "-m", "someone else"]).unwrap();
        crate::project::git(&repo, &["update-ref", "refs/heads/sandbar/261130-patch", &unrelated]).unwrap();
        fs::write(repo.join("f"), "two").unwrap();
        fs::write(repo.join("new.txt"), "new").unwrap();
        let patch = d.join("run").join("agent-wip.patch");

        let kept = keep_uncommitted(&repo, "sandbar/261130-patch", "failed", "container died", &patch).unwrap().unwrap();
        assert_eq!(kept.commit, None, "the unrelated branch is never moved");
        assert_eq!(kept.patch.as_deref(), Some(patch.to_string_lossy().as_ref()));
        assert_eq!(head(&repo), start);
        assert_eq!(crate::project::git(&repo, &["rev-parse", "refs/heads/sandbar/261130-patch"]).unwrap(), unrelated);
        let text = fs::read_to_string(&patch).unwrap();
        assert!(text.contains("The branch was not used"), "{text}");
        assert!(text.contains("diff --git a/f b/f") || text.contains("diff --git a/new.txt b/new.txt"), "{text}");
        assert!(text.contains("new.txt"), "untracked files are in the patch: {text}");
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn two_threads_opening_and_closing_back_to_back_do_not_fail() {
        let repo = repo("worktree-race");
        let d = repo.parent().unwrap().to_path_buf();
        let start = head(&repo);
        let mut threads = Vec::new();
        for t in 0..2 {
            let repo = repo.clone();
            let d = d.clone();
            let start = start.clone();
            threads.push(std::thread::spawn(move || {
                for i in 0..40 {
                    let task = format!("261130-t{t}{i:02}");
                    let wt = d.join("runs").join(&task).join(format!("{task}-app"));
                    create(&repo, &wt, &start).unwrap_or_else(|e| panic!("create {task} failed: {e}"));
                    assert!(wt.join(".git").is_file(), "{task} was created");
                    remove(&repo, &wt).unwrap_or_else(|e| panic!("remove {task} failed: {e}"));
                    assert!(!wt.exists(), "{task} was removed");
                }
            }));
        }
        for t in threads {
            t.join().unwrap();
        }
        let list = entries(&repo);
        assert_eq!(list.lines().filter(|l| l.starts_with("worktree ")).count(), 1, "only the main checkout remains: {list}");
        let _ = fs::remove_dir_all(d);
    }
}
