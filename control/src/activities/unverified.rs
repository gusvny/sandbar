    use super::*;
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    const COLUMNS: [&str; 5] = ["What", "Why", "Evidence", "Rulings", "Leftovers"];

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) struct Landed {
        pub commit: String,
        pub previous_tip: String,
        pub already: bool,
    }

    fn refused<T>(reason: impl Into<String>) -> Result<T, LandProblem> {
        Err(LandProblem::Refused(reason.into()))
    }

    fn git(dir: &Path, args: &[&str]) -> Result<String, LandProblem> {
        crate::project::git_clean(dir, args).map_err(|e| LandProblem::Refused(e.to_string()))
    }

    pub(crate) fn git_with_stdin(dir: &Path, args: &[&str], env: &[(&str, String)], stdin: &str) -> anyhow::Result<String> {
        let mut cmd = Command::new("git");
        cmd.args(["-c", &format!("safe.directory={}", dir.display()), "-c", "commit.gpgsign=false", "-C", &dir.to_string_lossy()]).args(args);
        cmd.env_clear();
        for k in ["PATH", "HOME", "LANG"] {
            if let Some(v) = std::env::var_os(k) {
                cmd.env(k, v);
            }
        }
        cmd.env("GIT_TERMINAL_PROMPT", "0");
        for (k, v) in env {
            cmd.env(k, v);
        }
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().context("cannot run git")?;
        child.stdin.take().context("git stdin is not piped")?.write_all(stdin.as_bytes())?;
        let out = child.wait_with_output()?;
        if !out.status.success() {
            bail!("git {} in {} exited {}: {}", args.join(" "), dir.display(), out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    }

    pub(crate) fn compare_and_swap(worktree: &Path, branch: &str, new: &str, old: &str, task: &str) -> Result<(), LandProblem> {
        let refname = format!("refs/heads/{branch}");
        match git(worktree, &["update-ref", "-m", &format!("sandbar land {task}"), &refname, new, old]) {
            Ok(_) => Ok(()),
            Err(LandProblem::Refused(e)) => refused(format!("cannot move {refname} from {old} to {new} (the branch tip changed while landing): {e}")),
            Err(LandProblem::Infrastructure(e)) => Err(LandProblem::Infrastructure(e)),
            Err(other) => Err(other),
        }
    }

    pub(crate) fn non_fast_forward(branch: &str, tip: &str, commit: &str) -> String {
        format!("commit {commit} is not a descendant of {branch} tip {tip}: landing would not be a fast-forward")
    }

    fn cas_was_refused(reason: &str) -> bool {
        reason.contains("branch tip changed while landing")
    }

    pub(crate) fn land_checked(
        worktree: &Path,
        branch: &str,
        commit: &str,
        task: &str,
        summary: &BTreeMap<String, String>,
        before_cas: &mut dyn FnMut(&Path),
    ) -> Result<Landed, LandProblem> {
        let mut cas_failures = 0;
        loop {
            let tip = rebase::branch_tip(worktree, branch).map_err(|e| LandProblem::Refused(e.to_string()))?;
            if let Some(sha) = check::already_landed(worktree, branch, commit, Some(task)).map_err(|e| LandProblem::Refused(e.to_string()))? {
                return Ok(Landed { commit: sha, previous_tip: tip, already: true });
            }
            if !rebase::is_descendant(worktree, &tip, commit).map_err(|e| LandProblem::Refused(e.to_string()))? {
                return Err(LandProblem::StaleBase(non_fast_forward(branch, &tip, commit)));
            }
            let status = git(worktree, &["status", "--porcelain", "--untracked-files=all"])?;
            if !status.is_empty() {
                let short = git(worktree, &["status", "--porcelain"]).unwrap_or_else(|_| status.clone());
                return refused(format!("workspace is not clean:\n{short}"));
            }
            let tree = git(worktree, &["rev-parse", &format!("{commit}^{{tree}}")])?;
            let parent = first_parent(worktree, commit);
            let author = (
                git(worktree, &["log", "-1", "--format=%an", commit])?,
                git(worktree, &["log", "-1", "--format=%ae", commit])?,
                git(worktree, &["log", "-1", "--format=%aD", commit])?,
            );
            let subject = git(worktree, &["log", "-1", "--format=%s", commit])?;
            let body = COLUMNS
                .iter()
                .filter_map(|c| summary.get(*c).map(|v| v.trim()).filter(|v| !v.is_empty()).map(|v| format!("{c}: {v}")))
                .collect::<Vec<_>>()
                .join("\n");
            let message = format!("{subject}\n\n{body}\n");
            let mut args: Vec<String> = vec!["commit-tree".into(), tree.clone()];
            if let Some(p) = &parent {
                args.push("-p".into());
                args.push(p.clone());
            }
            args.push("-F".into());
            args.push("-".into());
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let env = [
                ("GIT_AUTHOR_NAME", author.0),
                ("GIT_AUTHOR_EMAIL", author.1),
                ("GIT_AUTHOR_DATE", author.2),
                ("GIT_COMMITTER_NAME", "sandbar-control".to_owned()),
                ("GIT_COMMITTER_EMAIL", "control@sandbar.invalid".to_owned()),
            ];
            let amended = git_with_stdin(worktree, &args, &env, &message).map_err(LandProblem::Infrastructure)?;
            let amended_tree = git(worktree, &["rev-parse", &format!("{amended}^{{tree}}")])?;
            if amended_tree != tree {
                return refused(format!("amended commit {amended} has tree {amended_tree}, expected {tree}; aborted before touching refs/heads/{branch}, original commit {commit} left in place"));
            }
            if first_parent(worktree, &amended) != parent {
                return refused(format!("amended commit {amended} changed the parent; aborted before touching refs/heads/{branch}"));
            }
            before_cas(worktree);
            match compare_and_swap(worktree, branch, &amended, &tip, task) {
                Ok(()) => {
                    let head = git(worktree, &["rev-parse", "HEAD"])?;
                    if head == commit && crate::project::git(worktree, &["symbolic-ref", "-q", "HEAD"]).is_err() {
                        crate::project::git(worktree, &["update-ref", "--no-deref", "-m", &format!("sandbar land {task}"), "HEAD", &amended, commit])
                            .map_err(|e| LandProblem::Refused(format!("cannot follow the detached HEAD to {amended}: {e}")))?;
                    }
                    return Ok(Landed { commit: amended, previous_tip: tip, already: false });
                }
                Err(LandProblem::Refused(e)) if cas_was_refused(&e) => {
                    cas_failures += 1;
                    if cas_failures >= 2 {
                        return refused(format!("{e}; the branch tip moved again on the retry: waiting for a person"));
                    }
                    continue;
                }
                Err(other) => return Err(other),
            }
        }
    }

    pub(crate) fn land_commit(
        worktree: &Path,
        branch: &str,
        commit: &str,
        task: &str,
        summary: &BTreeMap<String, String>,
    ) -> Result<Landed, LandProblem> {
        let mut no_hook = |_: &Path| {};
        land_checked(worktree, branch, commit, task, summary, &mut no_hook)
    }

    pub fn land_without_verification(
        worktree: &Path,
        branch: &str,
        commit: &str,
        task: &str,
        summary: &BTreeMap<String, String>,
    ) -> anyhow::Result<String> {
        match land_commit(worktree, branch, commit, task, summary) {
            Ok(l) => Ok(l.commit),
            Err(LandProblem::Refused(reason)) | Err(LandProblem::StaleBase(reason)) => bail!("{reason}"),
            Err(LandProblem::Infrastructure(e)) => Err(e),
        }
    }

    #[cfg(test)]
    mod tests;
