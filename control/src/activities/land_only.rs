    use super::*;

    pub const TURN_WAIT_LIMIT_S: u64 = 10 * 60;
    pub const TURN_POLL_S: u64 = 5;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct WaitPacing {
        pub poll: Duration,
        pub limit: Duration,
    }

    pub const TURN_WAIT: WaitPacing = WaitPacing { poll: Duration::from_secs(TURN_POLL_S), limit: Duration::from_secs(TURN_WAIT_LIMIT_S) };

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct TurnWait {
        pub busy: Vec<String>,
        pub waited: Duration,
    }

    impl TurnWait {
        pub fn words(&self) -> String {
            format!("waiting for the running turn to end ({}){}", clock(self.waited), sessions(&self.busy))
        }

        pub fn gave_up(&self) -> String {
            format!("session-busy: waited {} for the running turn to end; {} still busy; nothing was committed", clock(self.waited), busy_words(&self.busy))
        }
    }

    fn sessions(busy: &[String]) -> String {
        if busy.is_empty() { String::new() } else { format!(": session {}", busy.join(", ")) }
    }

    fn busy_words(busy: &[String]) -> String {
        match busy.len() {
            0 => "nobody".to_owned(),
            1 => format!("session {}", busy[0]),
            _ => format!("sessions {}", busy.join(", ")),
        }
    }

    pub fn clock(d: Duration) -> String {
        let s = d.as_secs();
        let (h, m, s) = (s / 3600, (s % 3600) / 60, s % 60);
        if h > 0 {
            format!("{h} h {m} m")
        } else if m > 0 {
            format!("{m} m {s} s")
        } else {
            format!("{s} s")
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum WaitEnd {
        Quiet(Duration),
        StillBusy(TurnWait),
        Cancelled(TurnWait),
    }

    pub async fn wait_for_quiet<Fut>(running: &crate::sessions::RunningTurns, project: &str, pacing: WaitPacing, cancelled: impl Future<Output = ()>, mut on_wait: impl FnMut(&TurnWait) -> Fut) -> WaitEnd
    where
        Fut: Future<Output = ()>,
    {
        let started = tokio::time::Instant::now();
        tokio::pin!(cancelled);
        loop {
            let busy = running.busy_of(project).await;
            if busy.is_empty() {
                return WaitEnd::Quiet(started.elapsed());
            }
            let waited = started.elapsed();
            let last = TurnWait { busy, waited };
            if waited >= pacing.limit {
                return WaitEnd::StillBusy(last);
            }
            on_wait(&last).await;
            tokio::select! {
                _ = &mut cancelled => return WaitEnd::Cancelled(last),
                _ = tokio::time::sleep(pacing.poll) => {}
            }
        }
    }

    pub enum Examination {
        Dirty { head: String },
        Skip { reason: String },
    }

    pub fn current_branch(dir: &Path) -> String {
        crate::project::git(dir, &["symbolic-ref", "-q", "--short", "HEAD"]).unwrap_or_default()
    }

    pub fn examine(dir: &Path, branch: &str) -> anyhow::Result<Examination> {
        if let Some(what) = crate::project::operation_in_progress(dir) {
            return Ok(Examination::Skip { reason: format!("checkout is mid-{what}; nothing was touched") });
        }
        let current = current_branch(dir);
        if current != branch {
            return Ok(Examination::Skip { reason: format!("checkout is on branch {current:?}, not the landing branch {branch:?}") });
        }
        let status = crate::project::git(dir, &["status", "--porcelain"])?;
        if status.is_empty() {
            return Ok(Examination::Skip { reason: "nothing to land: the checkout is clean".into() });
        }
        let head = crate::project::git(dir, &["rev-parse", "HEAD"])?;
        let reading = read_checkout(dir, branch, &head, None, "");
        if matches!(reading.shape, CheckoutShape::Uncommitted(_)) && reading.index_is_old_tip {
            let why = "the checkout is behind its branch and also holds uncommitted work";
            return Ok(Examination::Skip { reason: format!("{why}; nothing was committed; {}", checkout_not_refreshed_with(why, reading.behind, &behind_with_work_remedy(branch))) });
        }
        if matches!(reading.shape, CheckoutShape::Stale { .. }) {
            let in_the_way = match what_the_refresh_would_overwrite(dir, &head) {
                Ok(in_the_way) => in_the_way,
                Err(e) => Some(unreadable_untracked_reason(&e)),
            };
            if let Some(why) = in_the_way {
                return Ok(Examination::Skip { reason: format!("{why}; nothing was committed; {}", checkout_not_refreshed_with(&why, reading.behind, &in_the_way_remedy(branch))) });
            }
            match refresh_checkout_to_head(dir) {
                Ok(()) => {
                    if crate::project::git(dir, &["status", "--porcelain"])?.is_empty() {
                        return Ok(Examination::Skip { reason: "checkout refreshed to HEAD; nothing to land".into() });
                    }
                }
                Err(e) => return Ok(Examination::Skip { reason: format!("checkout NOT refreshed to HEAD: {e}; {}; nothing to land", checkout_not_refreshed(dir, branch, &format!("HEAD refresh failed: {e}"), None)) }),
            }
        }
        let files = crate::secret_scan::would_add(dir)?;
        let findings = crate::secret_scan::scan(dir, &files, 1 << 20);
        if !findings.is_empty() {
            return Ok(Examination::Skip { reason: crate::secret_scan::reason(&findings) });
        }
        Ok(Examination::Dirty { head })
    }

    pub fn commit_all(dir: &Path, body: &str) -> anyhow::Result<String> {
        let g = |args: &[&str]| crate::project::git(dir, args);
        g(&["add", "-A"])?;
        let out = std::process::Command::new("git")
            .args(["-C", &dir.to_string_lossy(), "-c", "user.name=sandbar-agent", "-c", "user.email=sandbar-agent@localhost", "-c", "commit.gpgsign=false", "commit", "-q", "-m", body])
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()?;
        if !out.status.success() {
            bail!("git commit exited {}: {} {}", out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stderr).trim(), String::from_utf8_lossy(&out.stdout).trim());
        }
        g(&["rev-parse", "HEAD"])
    }

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OntoBranch {
    Landed { commit: String, onto: String, note: Option<String> },
    Skip { reason: String },
}

pub async fn declared_branch(store: &crate::store::Store, project: &str, repo: &str) -> Result<String, String> {
    let row = store.blocking().project(project).await.map_err(|e| format!("store: {e}"))?.ok_or_else(|| format!("project {project:?} is not registered"))?;
    let loaded = crate::project::load_workspace(Path::new(&row.workspace)).map_err(|e| format!("project {project:?} cannot be read: {e}"))?;
    loaded.project.repositories.iter().find(|r| r.id == repo).map(|r| r.branch.clone()).ok_or_else(|| format!("repository {repo:?} is no longer declared by project {project:?}; nothing was committed"))
}

pub fn commit_onto_branch(dir: &Path, branch: &str, start: &str, body: &str, scratch: &Path) -> anyhow::Result<OntoBranch> {
    if current_branch(dir) == branch {
        return Ok(OntoBranch::Skip { reason: format!("the checkout is on {branch} itself: a landing onto {branch} is made from a checkout on another branch, whose HEAD stays where it is; nothing was committed") });
    }
    let land = scratch.join("land");
    let scratch = land.join(dir.file_name().unwrap_or_default());
    let drop_scratch = || {
        let _ = std::fs::remove_dir_all(&scratch);
        let _ = std::fs::remove_dir(&land);
    };
    std::fs::create_dir_all(&scratch).with_context(|| format!("cannot create {}", scratch.display()))?;
    let source_index = scratch.join("source.index");
    let target_index = scratch.join("target.index");
    let patch = scratch.join("changes.patch");
    for stale in [&source_index, &target_index, &patch] {
        let _ = std::fs::remove_file(stale);
    }
    let git_env = |index: &Path, args: &[&str]| crate::project::git_clean_env_bytes(dir, &[("GIT_INDEX_FILE", &index.to_string_lossy())], args);
    git_env(&source_index, &["read-tree", "HEAD"])?;
    git_env(&source_index, &["add", "-A", "--"])?;
    let added = String::from_utf8_lossy(&git_env(&source_index, &["diff", "--cached", "--name-only", "--no-renames", "-z", "--diff-filter=A", "HEAD"])?).split('\0').filter(|p| !p.is_empty()).map(str::to_owned).collect::<Vec<_>>();
    let diff = git_env(&source_index, &["diff", "--cached", "--binary", "--full-index", "--no-color", "--no-ext-diff", "--no-textconv", "--no-renames", "HEAD"])?;
    if diff.is_empty() {
        drop_scratch();
        return Ok(OntoBranch::Skip { reason: "nothing to land: the checkout is clean".into() });
    }
    std::fs::write(&patch, &diff).with_context(|| format!("cannot write {}", patch.display()))?;
    let existed = crate::project::git(dir, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]);
    let (tip, expected) = match existed {
        Ok(tip) => (tip.clone(), tip),
        Err(_) => (crate::project::git(dir, &["rev-parse", "--verify", &format!("refs/heads/{start}")]).with_context(|| format!("refs/heads/{start}"))?, "0".repeat(40)),
    };
    git_env(&target_index, &["read-tree", &tip])?;
    let patch_arg = patch.to_string_lossy().into_owned();
    if let Err(e) = git_env(&target_index, &["apply", "--cached", "--check", "--whitespace=nowarn", &patch_arg]) {
        drop_scratch();
        return Ok(OntoBranch::Skip { reason: format!("the checkout's changes do not apply cleanly onto {branch} (its tip {}): {e}; nothing was committed", short(&tip)) });
    }
    git_env(&target_index, &["apply", "--cached", "--whitespace=nowarn", &patch_arg])?;
    let tree = String::from_utf8_lossy(&git_env(&target_index, &["write-tree"])?).trim().to_owned();
    let who = [("GIT_AUTHOR_NAME", "sandbar-agent"), ("GIT_AUTHOR_EMAIL", "sandbar-agent@localhost"), ("GIT_COMMITTER_NAME", "sandbar-agent"), ("GIT_COMMITTER_EMAIL", "sandbar-agent@localhost")];
    let commit = String::from_utf8_lossy(&crate::project::git_clean_env_bytes(dir, &who, &["commit-tree", &tree, "-p", &tip, "-m", body])?).trim().to_owned();
    crate::project::git_clean(dir, &["update-ref", &format!("refs/heads/{branch}"), &commit, &expected])?;
    let note = match crate::project::git_clean(dir, &["reset", "-q", "--hard", "HEAD"]) {
        Ok(_) => {
            clean_after_landing(dir, branch, &added);
            None
        }
        Err(e) => Some(format!("committed {commit} on {branch}, but the checkout could not be cleaned: {e}; its changes are still there")),
    };
    drop_scratch();
    Ok(OntoBranch::Landed { commit, onto: tip, note })
}

fn clean_after_landing(dir: &Path, branch: &str, added: &[String]) {
    if current_branch(dir) == branch {
        return;
    }
    for path in added {
        let _ = std::fs::remove_file(dir.join(path));
    }
    prune_empty_dirs(dir, added);
}

fn prune_empty_dirs(dir: &Path, paths: &[String]) {
    for path in paths {
        let Some(parent) = Path::new(path).parent() else { continue };
        let mut parent = dir.join(parent);
        while parent != dir && parent.starts_with(dir) {
            if std::fs::remove_dir(&parent).is_err() {
                break;
            }
            match parent.parent() {
                Some(up) => parent = up.to_path_buf(),
                None => break,
            }
        }
    }
}

    pub fn close_decision(landed: &[String], skipped: &[(String, String)]) -> (String, Option<String>) {
        if !landed.is_empty() {
            return ("completed".into(), None);
        }
        let why = if skipped.is_empty() { "no repository declared".to_owned() } else { skipped.iter().map(|(r, why)| format!("{r}: {why}")).collect::<Vec<_>>().join("; ") };
        ("canceled".into(), Some(format!("nothing to land ({why})")))
    }

    #[cfg(test)]
    mod tests;
