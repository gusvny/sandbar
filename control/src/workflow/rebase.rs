use super::*;

pub(crate) fn rebase_conflict_reason(reasons: &[String]) -> String {
    let said = reasons.join("; ");
    let said = if said.trim().is_empty() { "rebase conflict on the landing branch; the worktree was restored to the approved commit".to_owned() } else { said };
    format!("{said} (cause: {CAUSE_REBASE})")
}

fn rebase_wait_reason(reasons: &[String], attempts: i64, tips: &[String], files: &[String]) -> String {
    let base = reasons.join("; ");
    let files = if files.is_empty() { "the files the rebase named".to_owned() } else { files.join(", ") };
    let tips = if tips.is_empty() { "the landing branch's current tip".to_owned() } else { tips.join(", ") };
    let prefix = if base.trim().is_empty() { format!("rebase conflict on the landing branch (onto {tips}): {files}") } else { base };
    format!("{prefix}; {attempts} automatic resolution round(s) were tried; continue to try one more by hand, reject to stop (cause: {CAUSE_REBASE})")
}

pub(crate) fn rebase_resolution_spec(spec: &str, tips: &[String], files: &[String]) -> String {
    let tips = if tips.is_empty() { "its current tip".to_owned() } else { tips.join(", ") };
    let files = if files.is_empty() { "the files the conflict named".to_owned() } else { files.join(", ") };
    let mut out = String::from(spec.trim_end());
    out.push_str(&format!(
        "\n\nA landing's rebase conflicted. The landing branch had moved, to {tips}; merge or rebase this approved work onto it.\nResolve the conflicts in: {files}.\nKeep both sides' intent: do not drop either side's change to make the conflict go away.\nThen run the usual verifications; the review follows.\n"
    ));
    out
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum RebaseStep {
    Resolve { attempt: i64, spec: String },
    Wait { reason: String },
}

pub(crate) fn rebase_step(spec: &str, used: i64, limit: i64, reasons: &[String], tips: &[String], files: &[String]) -> RebaseStep {
    if used < limit {
        RebaseStep::Resolve { attempt: used + 1, spec: rebase_resolution_spec(spec, tips, files) }
    } else {
        RebaseStep::Wait { reason: rebase_wait_reason(reasons, used, tips, files) }
    }
}

fn without_rebase_cause(reason: &str) -> String {
    let cause = format!(" (cause: {CAUSE_REBASE})");
    let mut lines = reason.lines();
    let first = lines.next().unwrap_or("").trim().trim_end_matches(&cause).trim_end().to_owned();
    std::iter::once(first).chain(lines.map(str::to_owned)).collect::<Vec<_>>().join("\n")
}

pub(crate) fn unresolved_wait_reason(reasons: &[String]) -> String {
    let said: Vec<String> = reasons.iter().map(|r| without_rebase_cause(r).lines().next().unwrap_or("").trim().to_owned()).collect();
    format!("{}; continue to run one more resolution round, reject to stop (cause: {CAUSE_REBASE})", said.join("; "))
}

pub(crate) fn unresolved_round_spec(spec: &str, reasons: &[String]) -> String {
    let said: Vec<String> = reasons.iter().map(|r| without_rebase_cause(r)).collect();
    let mut out = String::from(spec.trim_end());
    out.push_str(&format!(
        "\n\nA landing's rebase conflicted, and the last resolution round left no tree the control plane can land:\n{}\nFinish the resolution in this task's worktree and COMMIT it: the worktree clean, its HEAD a commit that holds the resolved files on top of the branch tip named above. Then run the usual verifications; the review follows.\n",
        said.join("\n")
    ));
    out
}

pub(crate) fn lands_on_bot_branches(targets: &BTreeMap<String, String>) -> bool {
    !targets.is_empty() && targets.values().all(|b| crate::types::is_bot_branch(b))
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum RebaseNote {
    Conflict { why: String, files: Vec<String>, tip: String, branch: String },
    Unresolved(String),
    Rebased { onto: String },
    Unchanged,
}

pub(crate) fn note_rebase(repo_id: &str, r: RebaseOut, changed: &mut BTreeMap<String, String>, trees: &mut BTreeMap<String, String>) -> RebaseNote {
    if r.outcome == "conflict" {
        changed.insert(repo_id.to_owned(), r.old_commit.clone());
        RebaseNote::Conflict {
            why: r.reason.clone().unwrap_or_else(|| format!("rebase conflict (repository {repo_id})")),
            files: r.conflicts.clone(),
            tip: r.onto.clone(),
            branch: r.branch.clone(),
        }
    } else if r.outcome == "unresolved" {
        RebaseNote::Unresolved(r.reason.clone().unwrap_or_else(|| format!("the resolution round of repository {repo_id} left no tree to land")))
    } else if r.outcome == "rebased" || r.new_commit.is_some() {
        if let Some(new) = &r.new_commit {
            changed.insert(repo_id.to_owned(), new.clone());
        }
        if let Some(tree) = &r.tree {
            trees.insert(repo_id.to_owned(), tree.clone());
        }
        RebaseNote::Rebased { onto: r.onto.clone() }
    } else {
        RebaseNote::Unchanged
    }
}

pub(crate) fn round_repo(repo: &RepoTarget, changed: &BTreeMap<String, String>) -> RepoTarget {
    let mut r = repo.clone();
    if let Some(c) = changed.get(&r.id) {
        r.base_commit = c.clone();
    }
    r
}
