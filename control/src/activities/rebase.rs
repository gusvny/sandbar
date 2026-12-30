    use super::*;
    use std::process::Command;

    #[derive(Debug, Clone, PartialEq)]
    pub struct SyncResult {
        pub outcome: String,
        pub old_commit: String,
        pub new_commit: Option<String>,
        pub onto: String,
        pub tree: Option<String>,
        pub conflicts: Vec<String>,
        pub reason: Option<String>,
    }

    fn git_output(dir: &Path, args: &[&str]) -> std::io::Result<std::process::Output> {
        Command::new("git")
            .args(["-C", &dir.to_string_lossy()])
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
    }

    fn git_output_clean(dir: &Path, args: &[&str]) -> std::io::Result<std::process::Output> {
        let mut cmd = Command::new("git");
        cmd.args(["-c", &format!("safe.directory={}", dir.display()), "-C", &dir.to_string_lossy()]).args(args);
        cmd.env_clear();
        for k in ["PATH", "HOME", "LANG"] {
            if let Some(v) = std::env::var_os(k) {
                cmd.env(k, v);
            }
        }
        cmd.env("GIT_TERMINAL_PROMPT", "0");
        cmd.output()
    }

    pub fn branch_tip(worktree: &Path, branch: &str) -> anyhow::Result<String> {
        crate::project::git_clean(worktree, &["rev-parse", "--verify", &format!("refs/heads/{branch}")])
            .with_context(|| format!("cannot read branch {branch} from {}", worktree.display()))
    }

    pub fn branch_exists(worktree: &Path, branch: &str) -> anyhow::Result<bool> {
        let out = git_output_clean(worktree, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")])?;
        Ok(out.status.success())
    }

    pub fn create_branch(worktree: &Path, branch: &str, at: &str) -> anyhow::Result<()> {
        crate::project::git_clean(worktree, &["update-ref", &format!("refs/heads/{branch}"), at, ""])
            .with_context(|| format!("cannot create branch {branch} at {at} from {}", worktree.display()))?;
        Ok(())
    }

    pub const CONTROL_AUTHOR: (&str, &str) = ("sandbar-control", "control@sandbar.invalid");

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Committed {
        pub before: String,
        pub commit: String,
        pub files: Vec<String>,
        pub message: String,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Taken {
        pub round_commit: String,
        pub worktree_commit: String,
        pub committed: Option<Committed>,
    }

    impl Taken {
        pub fn moved(&self) -> bool {
            self.worktree_commit != self.round_commit
        }

        pub fn words(&self) -> String {
            let mut parts = Vec::new();
            if let Some(c) = &self.committed {
                parts.push(format!(
                    "the worktree held uncommitted changes at the landing: the control plane committed them as {} on top of {} ({})",
                    c.commit, c.before, c.message
                ));
            }
            parts.push(format!(
                "the task lands on a bot branch, so the landing takes the worktree's HEAD {} (the round recorded {})",
                self.worktree_commit, self.round_commit
            ));
            parts.join("; ")
        }

        pub fn json(&self) -> Value {
            json!({
                "round_commit": self.round_commit,
                "worktree_commit": self.worktree_commit,
                "committed": self.committed.as_ref().map(|c| json!({"before": c.before, "commit": c.commit, "message": c.message, "files": c.files})),
            })
        }
    }

    pub fn landing_commit_message(bot: &str) -> String {
        format!("worktree changes by {bot} at the landing")
    }

    pub fn earned_checks_stand(branch: &str, taken: Option<&Taken>) -> bool {
        crate::types::is_bot_branch(branch) && !taken.is_some_and(Taken::moved)
    }

    pub fn gate_after_rebase(stand: bool, approved: &str) -> String {
        if stand {
            format!("the checks the task earned on {approved} stand for the landing: nothing runs again on the rebased tree because the tip moved, and the merge ticket measures the whole branch before anything reaches the project's branch")
        } else {
            "every verification will run again on the rebased tree".to_owned()
        }
    }

    pub fn commit_uncommitted(worktree: &Path, bot: &str, task: &str, files: usize) -> anyhow::Result<String> {
        let message = format!(
            "{}\n\nticket {task}: the control plane committed what this bot's task held uncommitted in the worktree at the landing, so every verification runs on it ({files} file(s))",
            landing_commit_message(bot)
        );
        let (name, email) = CONTROL_AUTHOR;
        super::unverified::git_with_stdin(worktree, &["add", "-A"], &[], "")?;
        super::unverified::git_with_stdin(
            worktree,
            &["commit", "-q", "--no-verify", "-F", "-"],
            &[("GIT_AUTHOR_NAME", name.to_owned()), ("GIT_AUTHOR_EMAIL", email.to_owned()), ("GIT_COMMITTER_NAME", name.to_owned()), ("GIT_COMMITTER_EMAIL", email.to_owned())],
            &message,
        )?;
        super::unverified::git_with_stdin(worktree, &["rev-parse", "HEAD"], &[], "")
    }

    pub fn take_worktree(worktree: &Path, bot: &str, task: &str, round_commit: &str) -> anyhow::Result<Taken> {
        let before = crate::project::git(worktree, &["rev-parse", "HEAD"])?;
        let dirty = crate::project::git(worktree, &["status", "--porcelain", "--untracked-files=all"])?;
        let committed = if dirty.is_empty() || in_progress(worktree)? {
            None
        } else {
            let would_add = crate::secret_scan::would_add(worktree)?;
            let findings = crate::secret_scan::scan(worktree, &would_add, 1 << 20);
            if !findings.is_empty() {
                bail!(
                    "the worktree of this bot's task holds uncommitted changes the control plane does not commit: {}",
                    crate::secret_scan::reason(&findings)
                );
            }
            let mut files: Vec<String> = would_add.iter().map(|p| p.to_string_lossy().into_owned()).collect();
            files.sort();
            let commit = commit_uncommitted(worktree, bot, task, files.len())?;
            Some(Committed { before: before.clone(), commit, files, message: landing_commit_message(bot) })
        };
        let worktree_commit = crate::project::git(worktree, &["rev-parse", "HEAD"])?;
        Ok(Taken { round_commit: round_commit.to_owned(), worktree_commit, committed })
    }

    pub fn is_descendant(worktree: &Path, tip: &str, commit: &str) -> anyhow::Result<bool> {
        let out = git_output_clean(worktree, &["merge-base", "--is-ancestor", tip, commit])?;
        match out.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => bail!("git merge-base --is-ancestor {tip} {commit} failed in {}: {}", worktree.display(), String::from_utf8_lossy(&out.stderr).trim()),
        }
    }

    fn unmerged(worktree: &Path) -> Vec<String> {
        git_output(worktree, &["diff", "--name-only", "--diff-filter=U"])
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).lines().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect())
            .unwrap_or_default()
    }

    fn rebase_quiet(worktree: &Path, onto: &str) -> std::io::Result<std::process::Output> {
        Command::new("git")
            .args([
                "-C",
                &worktree.to_string_lossy(),
                "-c",
                "user.name=sandbar-control",
                "-c",
                "user.email=control@sandbar.invalid",
                "-c",
                "commit.gpgsign=false",
                "rebase",
                onto,
            ])
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
    }

    pub fn sync(worktree: &Path, branch: &str, commit: &str, task: Option<&str>) -> anyhow::Result<SyncResult> {
        let tip = branch_tip(worktree, branch)?;
        if let Some(sha) = super::check::already_landed(worktree, branch, commit, task)? {
            return Ok(SyncResult {
                outcome: "up-to-date".into(),
                old_commit: commit.to_owned(),
                new_commit: None,
                onto: tip,
                tree: Some(crate::project::git(worktree, &["rev-parse", &format!("{sha}^{{tree}}")])?),
                conflicts: Vec::new(),
                reason: Some(format!("already landed: {sha} is on {branch}; nothing to rebase")),
            });
        }
        let head = crate::project::git(worktree, &["rev-parse", "HEAD"])?;
        if head != commit {
            bail!("worktree {} is at {head}, not the approved commit {commit}; not rebasing", worktree.display());
        }
        if is_descendant(worktree, &tip, commit)? {
            return Ok(SyncResult {
                outcome: "up-to-date".into(),
                old_commit: commit.to_owned(),
                new_commit: None,
                onto: tip,
                tree: Some(crate::project::git(worktree, &["rev-parse", "HEAD^{tree}"])?),
                conflicts: Vec::new(),
                reason: None,
            });
        }
        if !crate::project::git(worktree, &["status", "--porcelain", "--untracked-files=all"])?.is_empty() {
            bail!("worktree {} has uncommitted changes; not rebasing", worktree.display());
        }
        let out = rebase_quiet(worktree, &tip)?;
        if out.status.success() {
            let new = crate::project::git(worktree, &["rev-parse", "HEAD"])?;
            let tree = crate::project::git(worktree, &["rev-parse", "HEAD^{tree}"])?;
            return Ok(SyncResult {
                outcome: "rebased".into(),
                old_commit: commit.to_owned(),
                new_commit: Some(new.clone()),
                onto: tip.clone(),
                tree: Some(tree),
                conflicts: Vec::new(),
                reason: Some(format!("{branch} had moved to {tip}: rebased {commit} onto it as {new}")),
            });
        }
        let conflicts = unmerged(worktree);
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        let _ = git_output(worktree, &["rebase", "--abort"]);
        crate::project::git(worktree, &["reset", "--hard", commit])
            .with_context(|| format!("cannot restore {commit} in {}", worktree.display()))?;
        let reason = if conflicts.is_empty() {
            format!("rebase onto {tip} failed: {stderr}; the worktree was restored to the approved commit {commit}")
        } else {
            format!("rebase conflict on {branch} (onto {tip}): {}; the worktree was restored to the approved commit {commit}", conflicts.join(", "))
        };
        Ok(SyncResult { outcome: "conflict".into(), old_commit: commit.to_owned(), new_commit: None, onto: tip, tree: None, conflicts, reason: Some(reason) })
    }

    fn head(worktree: &Path) -> anyhow::Result<String> {
        crate::project::git(worktree, &["rev-parse", "HEAD"])
    }

    fn follow(worktree: &Path, commit: &str) -> anyhow::Result<()> {
        let dirty = crate::project::git(worktree, &["status", "--porcelain", "--untracked-files=no"])?;
        if !dirty.is_empty() {
            bail!("worktree {} has uncommitted changes, so it cannot follow the branch tip {commit}:\n{dirty}", worktree.display());
        }
        crate::project::git(worktree, &["checkout", "-q", "--detach", commit]).map(|_| ())
    }

    pub fn move_branch(worktree: &Path, branch: &str, new: &str, old: &str, task: &str) -> anyhow::Result<()> {
        super::unverified::compare_and_swap(worktree, branch, new, old, task).map_err(|e| anyhow::anyhow!("{}", e.reason()))
    }

    fn same_line(outcome: &str, tip: &str, onto: &str, new: Option<String>, worktree: &Path, said: Option<String>) -> anyhow::Result<SyncResult> {
        Ok(SyncResult { outcome: outcome.to_owned(), old_commit: tip.to_owned(), new_commit: new.clone(), onto: onto.to_owned(), tree: Some(tree_of(worktree, new.as_deref().unwrap_or(tip))?), conflicts: Vec::new(), reason: said })
    }

    fn conflict(tip: &str, onto: &str, files: Vec<String>, said: String) -> SyncResult {
        SyncResult {
            outcome: "conflict".into(),
            old_commit: tip.to_owned(),
            new_commit: None,
            onto: onto.to_owned(),
            tree: None,
            conflicts: files,
            reason: Some(format!("{said}; resolve the conflicting files in the worktree, stage them yourself with `git add`, and finish the rebase with bot_action resolve_rebase (cause: {})", crate::types::CAUSE_REBASE)),
        }
    }

    fn not_settled(tip: &str, onto: &str, why: String) -> SyncResult {
        SyncResult { outcome: "unresolved".into(), old_commit: tip.to_owned(), new_commit: None, onto: onto.to_owned(), tree: None, conflicts: Vec::new(), reason: Some(format!("{why} (cause: {})", crate::types::CAUSE_REBASE)) }
    }

    fn rebase_onto_quiet(worktree: &Path, onto: &str, from: &str) -> std::io::Result<std::process::Output> {
        let mut cmd = Command::new("git");
        cmd.args(["-C", &worktree.to_string_lossy(), "-c", "user.name=sandbar-control", "-c", "user.email=control@sandbar.invalid", "-c", "commit.gpgsign=false", "rebase", "--onto", onto, from]);
        cmd.env("GIT_EDITOR", "true").env("GIT_TERMINAL_PROMPT", "0");
        cmd.stdin(std::process::Stdio::null());
        cmd.output()
    }

    fn stopped_rebase(worktree: &Path, onto: &str, tip: &str, source: &str, target: &str, out: std::process::Output) -> anyhow::Result<SyncResult> {
        let conflicts = unmerged(worktree);
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        if conflicts.is_empty() {
            let _ = git_output(worktree, &["rebase", "--abort"]);
            crate::project::git(worktree, &["reset", "--hard", tip]).with_context(|| format!("cannot restore {tip} in {}", worktree.display()))?;
            bail!("rebase onto {onto} from {tip} failed without a conflict: {stderr}; the worktree was restored");
        }
        Ok(conflict(tip, onto, conflicts.clone(), format!("the rebase of {source} onto {target} (onto {onto}) stopped at a conflict in: {}", conflicts.join(", "))))
    }

    fn bring(worktree: &Path, target: &str, source: &str, onto: &str, tip: &str) -> anyhow::Result<SyncResult> {
        let out = rebase_quiet(worktree, onto)?;
        if out.status.success() {
            let new = head(worktree)?;
            let said = format!("rebased onto {onto} as {new}; the rebase ran to its end");
            return same_line("rebased", tip, onto, Some(new), worktree, Some(said));
        }
        stopped_rebase(worktree, onto, tip, source, target, out)
    }

    fn after_the_rebase(worktree: &Path, target: &str, source: &str, onto: &str, tip: &str, from: &str, new: &str, said: String) -> anyhow::Result<SyncResult> {
        if from == tip {
            return same_line("rebased", tip, onto, Some(new.to_owned()), worktree, Some(said));
        }
        if !is_descendant(worktree, from, tip)? {
            return Ok(not_settled(tip, onto, format!("{source} moved from {from} to {tip} while its rebase was under way in this worktree, and the rebased candidate {new} does not stand behind that tip; a person decides where the branch stands")));
        }
        if head(worktree)? != tip {
            follow(worktree, tip)?;
        }
        let out = rebase_onto_quiet(worktree, new, from)?;
        if out.status.success() {
            let last = head(worktree)?;
            let said = format!("the branch moved on while its rebase was under way: the commits after {from} were rebased onto {new} as well; the candidate is {last}");
            return same_line("rebased", tip, onto, Some(last), worktree, Some(said));
        }
        stopped_rebase(worktree, new, tip, source, target, out)
    }

    pub fn merge_sync(worktree: &Path, target: &str, source: &str, began_at: Option<&str>, stopped_at: Option<&str>, task: &str) -> anyhow::Result<(SyncResult, bool)> {
        let onto = branch_tip(worktree, target)?;
        let tip = branch_tip(worktree, source)?;
        let mut r = settle(worktree, target, source, &onto, &tip, began_at, stopped_at)?;
        let mut branch_moved = false;
        if r.outcome == "rebased" {
            let new = r.new_commit.clone().unwrap_or_default();
            if new != tip {
                match move_branch(worktree, source, &new, &tip, task) {
                    Ok(()) => branch_moved = true,
                    Err(e) => r = not_settled(&tip, &r.onto.clone(), format!("the candidate was rebased to {new} but {source} did not move from {tip}: {e}; a person decides where the branch stands")),
                }
            }
        }
        Ok((r, branch_moved))
    }

    fn settle(worktree: &Path, target: &str, source: &str, onto: &str, tip: &str, began_at: Option<&str>, stopped_at: Option<&str>) -> anyhow::Result<SyncResult> {
        let head = head(worktree)?;
        if in_progress(worktree)? {
            let from = rebase_state(worktree, "orig-head").unwrap_or_else(|| head.clone());
            let left = Left::of(worktree)?;
            if !left.is_empty() {
                return Ok(conflict(&from, onto, left.unmerged.iter().chain(left.unstaged.iter()).cloned().collect(), format!("the rebase of {source} onto {target} (onto {onto}) is stopped with paths left in: {}", left.said())));
            }
            let finished = finish_stopped(worktree, stopped_at)?;
            if finished.outcome != "rebased" {
                let files = finished.conflicts.clone();
                let said = format!("the rebase of {source} onto {target} went on and stopped again at a conflict in: {}", files.join(", "));
                return Ok(conflict(&from, onto, files, said));
            }
            let new = finished.new_commit.clone().unwrap_or_else(|| head.clone());
            let said = format!("the rebase that was left in this worktree ran to its end: the candidate is {new}, on top of {onto}; {source} follows it");
            return after_the_rebase(worktree, target, source, onto, tip, &from, &new, said);
        }
        if head != *tip && !is_descendant(worktree, tip, &head)? && is_descendant(worktree, onto, &head)? {
            if let Some(from) = began_at {
                let said = format!("the rebase ran to its end in this worktree: the candidate is {head}, on top of {onto}; {source} follows it");
                return after_the_rebase(worktree, target, source, onto, tip, from, &head, said);
            }
        }
        if head != *tip {
            follow(worktree, tip)?;
        }
        if is_descendant(worktree, onto, tip)? {
            let said = (head != *tip).then(|| format!("the branch moved on to {tip} since this worktree looked; it is on {onto} already, nothing to rebase"));
            return same_line("up-to-date", tip, onto, None, worktree, said);
        }
        bring(worktree, target, source, onto, tip)
    }

    fn words_of(worktree: &Path, commit: &str) -> anyhow::Result<String> {
        crate::project::git(worktree, &["log", "-1", "--format=%an%n%ae%n%aD%n%B", commit])
    }

    pub fn restore_stopped_commit(worktree: &Path, stopped_at: Option<&str>) -> anyhow::Result<bool> {
        if !in_progress(worktree)? || !Left::of(worktree)?.is_empty() {
            return Ok(false);
        }
        let (Some(stopped), Some(replayed)) = (stopped_at, rebase_state(worktree, "stopped-sha")) else { return Ok(false) };
        let head = head(worktree)?;
        if head == stopped || !is_descendant(worktree, stopped, &head)? || words_of(worktree, &head)? == words_of(worktree, &replayed)? {
            return Ok(false);
        }
        let out = Command::new("git")
            .args(["-C", &worktree.to_string_lossy(), "-c", "user.name=sandbar-control", "-c", "user.email=control@sandbar.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "--amend", "--no-edit", "--no-verify", "-C", &replayed])
            .env("GIT_EDITOR", "true")
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(std::process::Stdio::null())
            .output()?;
        if !out.status.success() {
            bail!("cannot give the commit made for the stopped step back to the rebase in {}: {}", worktree.display(), String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(true)
    }

    pub fn finish_stopped(worktree: &Path, stopped_at: Option<&str>) -> anyhow::Result<SyncResult> {
        restore_stopped_commit(worktree, stopped_at)?;
        finish(worktree)
    }

    fn knows_commit(worktree: &Path, sha: &str) -> bool {
        crate::project::git_clean(worktree, &["rev-parse", "--verify", "--quiet", &format!("{sha}^{{commit}}")]).is_ok()
    }

    fn head_is_detached(worktree: &Path) -> bool {
        crate::project::git_clean(worktree, &["symbolic-ref", "-q", "HEAD"]).is_err()
    }

    fn tree_of(worktree: &Path, sha: &str) -> anyhow::Result<String> {
        crate::project::git(worktree, &["rev-parse", &format!("{sha}^{{tree}}")])
    }

    fn unresolved(worktree: &Path, commit: &str, onto: &str, why: &str, details: &str) -> SyncResult {
        let mut reason = format!(
            "the resolution round left no tree the control plane can land in {}: {why}. The round's commit {commit} is kept as it is; what lands is a commit, so leave the worktree clean with the resolution committed (cause: {})",
            worktree.display(),
            crate::types::CAUSE_REBASE
        );
        if !details.trim().is_empty() {
            reason.push('\n');
            reason.push_str(details.trim_end());
        }
        SyncResult { outcome: "unresolved".into(), old_commit: commit.to_owned(), new_commit: None, onto: onto.to_owned(), tree: None, conflicts: Vec::new(), reason: Some(reason) }
    }

    fn commit_round_tree(worktree: &Path, tree: &str, parent: &str, commit: &str) -> anyhow::Result<String> {
        let author = |key: &str| crate::project::git(worktree, &["log", "-1", &format!("--format=%{key}"), commit]);
        let message = crate::project::git(worktree, &["log", "-1", "--format=%B", commit])?;
        super::unverified::git_with_stdin(
            worktree,
            &["commit-tree", tree, "-p", parent],
            &[
                ("GIT_AUTHOR_NAME", author("an")?),
                ("GIT_AUTHOR_EMAIL", author("ae")?),
                ("GIT_AUTHOR_DATE", author("aD")?),
                ("GIT_COMMITTER_NAME", "sandbar-control".to_owned()),
                ("GIT_COMMITTER_EMAIL", "control@sandbar.invalid".to_owned()),
            ],
            &message,
        )
    }

    pub fn resolve(worktree: &Path, branch: &str, commit: &str, onto: &str, task: Option<&str>) -> anyhow::Result<SyncResult> {
        let tip = branch_tip(worktree, branch)?;
        let head = crate::project::git(worktree, &["rev-parse", "HEAD"])?;
        if head != commit {
            bail!("worktree {} is at {head}, not the round's commit {commit}; not landing its tree", worktree.display());
        }
        let mut round = commit.to_owned();
        if in_progress(worktree)? {
            let left = Left::of(worktree)?;
            if !left.is_empty() {
                return Ok(unresolved(worktree, commit, onto, &format!("a rebase is under way in the worktree ({}); finish it (`git rebase --continue`, or resolve_rebase) or abort it, then commit the resolved work", left.said()), ""));
            }
            let finished = finish(worktree)?;
            if finished.outcome != "rebased" {
                return Ok(SyncResult {
                    outcome: finished.outcome,
                    old_commit: commit.to_owned(),
                    new_commit: None,
                    onto: finished.onto,
                    tree: None,
                    conflicts: finished.conflicts,
                    reason: finished.reason.map(|r| format!("the rebase the round left under way was continued by the control plane and stopped again: {r}")),
                });
            }
            round = finished.new_commit.unwrap_or_else(|| commit.to_owned());
        }
        if let Some(sha) = super::check::already_landed(worktree, branch, &round, task)? {
            return Ok(SyncResult {
                outcome: "up-to-date".into(),
                old_commit: commit.to_owned(),
                new_commit: None,
                onto: tip,
                tree: Some(tree_of(worktree, &sha)?),
                conflicts: Vec::new(),
                reason: Some(format!("already landed: {sha} is on {branch}; nothing to rebase")),
            });
        }
        if is_descendant(worktree, &tip, &round)? {
            let continued = (round != commit).then(|| format!("the rebase the round left under way was continued by the control plane to its end: the work of {commit} is now {round}, on top of {tip}"));
            return Ok(SyncResult {
                outcome: "up-to-date".into(),
                old_commit: commit.to_owned(),
                new_commit: (round != commit).then_some(round.clone()),
                onto: tip,
                tree: Some(tree_of(worktree, &round)?),
                conflicts: Vec::new(),
                reason: continued,
            });
        }
        if !knows_commit(worktree, onto) || is_descendant(worktree, onto, &round)? {
            let mut settled = sync(worktree, branch, &round, task)?;
            settled.old_commit = commit.to_owned();
            return Ok(settled);
        }
        let dirty = crate::project::git(worktree, &["status", "--porcelain", "--untracked-files=all"])?;
        if !dirty.is_empty() {
            return Ok(unresolved(worktree, commit, onto, "the worktree has uncommitted changes; what was never committed cannot be landed", &dirty));
        }
        if !head_is_detached(worktree) {
            bail!("worktree {} has a branch checked out, so the round's tree cannot be committed under it; detach HEAD at {commit} first", worktree.display());
        }
        let tree = tree_of(worktree, &round)?;
        let adopted = commit_round_tree(worktree, &tree, onto, &round)?;
        crate::project::git_clean(worktree, &["update-ref", "--no-deref", "-m", "sandbar resolution round", "HEAD", &adopted, &round])
            .with_context(|| format!("cannot move HEAD to the round's tree {adopted} in {}", worktree.display()))?;
        let committed = format!("the resolution round's tree of {round} was committed by the control plane on {onto} as {adopted}");
        let settled = sync(worktree, branch, &adopted, task)?;
        let reason = match settled.outcome.as_str() {
            "up-to-date" => Some(committed),
            "rebased" => Some(format!("{committed}; {branch} had moved on to {}: rebased it onto it as {}", settled.onto, settled.new_commit.clone().unwrap_or_else(|| adopted.clone()))),
            _ => settled.reason.clone().map(|r| format!("{committed}; {r}")),
        };
        Ok(SyncResult {
            outcome: if settled.outcome == "up-to-date" { "rebased".into() } else { settled.outcome },
            old_commit: commit.to_owned(),
            new_commit: settled.new_commit.clone().or_else(|| Some(adopted.clone())),
            onto: settled.onto,
            tree: settled.tree,
            conflicts: settled.conflicts,
            reason,
        })
    }

    pub fn in_progress(worktree: &Path) -> anyhow::Result<bool> {
        for state in ["rebase-merge", "rebase-apply"] {
            if git_path(worktree, state)?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn rebase_state(worktree: &Path, name: &str) -> Option<String> {
        let path = git_path(worktree, &format!("rebase-merge/{name}")).ok()??;
        std::fs::read_to_string(path).ok().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
    }

    pub fn rebased_ref(worktree: &Path) -> Option<String> {
        rebase_state(worktree, "head-name").filter(|n| n != "detached HEAD")
    }

    fn git_path(worktree: &Path, name: &str) -> anyhow::Result<Option<PathBuf>> {
        let out = git_output_clean(worktree, &["rev-parse", "--git-path", name])?;
        if !out.status.success() {
            bail!("git rev-parse --git-path {name} failed in {}: {}", worktree.display(), String::from_utf8_lossy(&out.stderr).trim());
        }
        let said = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if said.is_empty() {
            return Ok(None);
        }
        let path = Path::new(&said);
        let at = if path.is_absolute() { path.to_path_buf() } else { worktree.join(path) };
        Ok(at.exists().then_some(at))
    }

    fn changed(worktree: &Path, filter: &str) -> anyhow::Result<Vec<String>> {
        let out = git_output_clean(worktree, &["diff", "--name-only", "--diff-filter", filter])?;
        if !out.status.success() {
            bail!("git diff --name-only --diff-filter {filter} failed in {}: {}", worktree.display(), String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(String::from_utf8_lossy(&out.stdout).lines().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect())
    }

    #[derive(Debug, Clone, PartialEq, Eq, Default)]
    pub struct Left {
        pub unmerged: Vec<String>,
        pub unstaged: Vec<String>,
    }

    impl Left {
        pub fn of(worktree: &Path) -> anyhow::Result<Self> {
            let unmerged = changed(worktree, "U")?;
            let unstaged = changed(worktree, "M")?.into_iter().filter(|p| !unmerged.contains(p)).collect();
            Ok(Self { unmerged, unstaged })
        }

        pub fn is_empty(&self) -> bool {
            self.unmerged.is_empty() && self.unstaged.is_empty()
        }

        pub fn said(&self) -> String {
            let mut parts = Vec::new();
            if !self.unmerged.is_empty() {
                parts.push(format!("unmerged paths left: {}", self.unmerged.join(", ")));
            }
            if !self.unstaged.is_empty() {
                parts.push(format!("changes not staged: {}", self.unstaged.join(", ")));
            }
            parts.join("; ")
        }
    }

    pub fn finish(worktree: &Path) -> anyhow::Result<SyncResult> {
        if !in_progress(worktree)? {
            bail!("worktree {} is not mid-rebase; there is no rebase to continue", worktree.display());
        }
        let left = Left::of(worktree)?;
        if !left.is_empty() {
            bail!("worktree {} still has {}; resolve them and stage them yourself with `git add` first", worktree.display(), left.said());
        }
        let onto = rebase_state(worktree, "onto");
        let old_commit = rebase_state(worktree, "orig-head").or_else(|| crate::project::git(worktree, &["rev-parse", "HEAD"]).ok()).unwrap_or_default();
        let out = continue_quiet(worktree)?;
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if out.status.success() && !in_progress(worktree)? {
            let new = crate::project::git(worktree, &["rev-parse", "HEAD"])?;
            let onto = onto.unwrap_or_else(|| new.clone());
            let tree = crate::project::git(worktree, &["rev-parse", "HEAD^{tree}"])?;
            return Ok(SyncResult {
                outcome: "rebased".into(),
                old_commit: old_commit.clone(),
                new_commit: Some(new.clone()),
                onto: onto.clone(),
                tree: Some(tree),
                conflicts: Vec::new(),
                reason: Some(format!("the rebase ran to its end: the work of {old_commit} is now {new}, on top of {onto}")),
            });
        }
        let conflicts = changed(worktree, "U")?;
        if !conflicts.is_empty() {
            let head = crate::project::git(worktree, &["rev-parse", "HEAD"]).unwrap_or_default();
            return Ok(SyncResult {
                outcome: "conflict".into(),
                old_commit,
                new_commit: None,
                onto: onto.unwrap_or_default(),
                tree: None,
                conflicts: conflicts.clone(),
                reason: Some(format!(
                    "the rebase went on and stopped again at a conflict in: {}; HEAD is the last commit applied ({head}); resolve them, stage them yourself with `git add`, and the rebase is continued from what is staged",
                    conflicts.join(", ")
                )),
            });
        }
        let said = |what: &str| {
            format!(
                "git rebase --continue in {} {what}{}{}",
                worktree.display(),
                if stderr.is_empty() { String::new() } else { format!(": {stderr}") },
                if stdout.is_empty() { String::new() } else { format!(" {stdout}") }
            )
        };
        if out.status.success() {
            bail!("{}", said("left the rebase in progress"));
        }
        bail!("{}", said("did not continue the rebase"));
    }

    fn continue_quiet(worktree: &Path) -> std::io::Result<std::process::Output> {
        let mut cmd = Command::new("git");
        cmd.args([
            "-c",
            &format!("safe.directory={}", worktree.display()),
            "-c",
            "user.name=sandbar-control",
            "-c",
            "user.email=control@sandbar.invalid",
            "-c",
            "commit.gpgsign=false",
            "-C",
            &worktree.to_string_lossy(),
            "rebase",
            "--continue",
        ]);
        cmd.env_clear();
        for k in ["PATH", "HOME", "LANG"] {
            if let Some(v) = std::env::var_os(k) {
                cmd.env(k, v);
            }
        }
        cmd.env("GIT_EDITOR", "true").env("GIT_TERMINAL_PROMPT", "0");
        cmd.stdin(std::process::Stdio::null());
        cmd.output()
    }

    #[cfg(test)]
    mod tests;
