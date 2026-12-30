use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingRebase {
    pub repo: String,
    pub worktree: std::path::PathBuf,
    pub stopped_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TaskWorktree {
    repo: String,
    branch: String,
    merge_source: Option<String>,
    stopped_at: Option<String>,
    worktree: std::path::PathBuf,
}

fn task_worktrees(loaded: &LoadedProject, t: &TaskRow) -> Vec<TaskWorktree> {
    let runs = std::path::Path::new(&loaded.workspace).join(".sandbar/runs").join(&t.id);
    t.worktrees
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|w| Some((w.get("repo").and_then(Value::as_str)?, w.get("branch").and_then(Value::as_str)?, w.get("merge_source").and_then(Value::as_str))))
                .map(|(repo, branch, merge_source)| {
            let entry = t.worktrees.as_array().and_then(|a| a.iter().find(|w| w.get("repo").and_then(Value::as_str) == Some(repo)));
            TaskWorktree {
                repo: repo.to_owned(),
                branch: branch.to_owned(),
                merge_source: merge_source.map(str::to_owned),
                stopped_at: entry.and_then(|w| w.get("rebase_stopped_at")).and_then(Value::as_str).map(str::to_owned),
                worktree: crate::types::task_worktree_dir(&runs, &t.id, repo),
            }
        })
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn rebase_plan(loaded: &LoadedProject, t: &TaskRow, action: &str) -> Result<Vec<PendingRebase>, ApiFault> {
    let forbidden = axum::http::StatusCode::FORBIDDEN;
    let conflict = axum::http::StatusCode::CONFLICT;
    let mut pending: Vec<PendingRebase> = Vec::new();
    let mut quiet: Vec<String> = Vec::new();
    let mut left: Vec<String> = Vec::new();
    for w in task_worktrees(loaded, t) {
        let mid = match crate::activities::rebase::in_progress(&w.worktree) {
            Ok(mid) => mid,
            Err(e) => {
                quiet.push(format!("{} is not mid-rebase ({} cannot be read: {e})", w.repo, w.worktree.display()));
                continue;
            }
        };
        if !mid {
            quiet.push(format!("{} is not mid-rebase", w.repo));
            continue;
        }
        if let Some(moves) = crate::activities::rebase::rebased_ref(&w.worktree).map(|r| r.trim_start_matches("refs/heads/").to_owned()) {
            let expected = w.merge_source.as_deref().unwrap_or(&w.branch);
            if moves != expected {
                return Err(ApiFault::new(
                    forbidden,
                    "rebase-on-another-branch",
                    format!("{action} refused: the rebase under way in the worktree of task {} for repository {} moves {moves}, which is not the branch this task lands on there ({}); a bot never touches another branch", t.id, w.repo, expected),
                ));
            }
        }
        let left_here = crate::activities::rebase::Left::of(&w.worktree).map_err(|e| ApiFault::new(conflict, "rebase-not-read", format!("{action} refused: the worktree of task {} for repository {} cannot be read: {e}", t.id, w.repo)))?;
        if !left_here.is_empty() {
            left.push(format!("{}: {}", w.repo, left_here.said()));
        }
        pending.push(PendingRebase { repo: w.repo, worktree: w.worktree, stopped_at: w.stopped_at });
    }
    if !left.is_empty() {
        return Err(ApiFault::new(
            conflict,
            "rebase-paths-left",
            format!("{action} refused: a rebase of task {} is under way with paths left; resolve them, stage them yourself with `git add` and call it again ({})", t.id, left.join("; ")),
        ));
    }
    if pending.is_empty() {
        let why = if quiet.is_empty() { "it has no worktree".to_owned() } else { quiet.join(", ") };
        return Err(ApiFault::new(
            conflict,
            "task-not-mid-rebase",
            format!("{action} refused: no worktree of task {} is mid-rebase; a rebase is finished here and never started ({why})", t.id),
        ));
    }
    Ok(pending)
}
