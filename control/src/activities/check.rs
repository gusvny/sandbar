    use super::*;

    pub struct LandingQuery<'a> {
        pub task: &'a str,
        pub repo: &'a str,
        pub tree: &'a str,
        pub run_id: &'a str,
        pub receipt: &'a Value,
        pub expected_items: &'a [String],
        pub reds: &'a [String],
        pub earned_on: Option<&'a str>,
    }

    #[derive(Debug, Clone, PartialEq)]
    pub struct Checked {
        pub fingerprints: Vec<String>,
        pub measured: String,
    }

    #[derive(Debug, Clone, PartialEq)]
    pub enum LandingDecision {
        AlreadyLanded(String),
        Checked(Checked),
    }

    pub fn already_landed(worktree: &Path, branch: &str, commit: &str, task: Option<&str>) -> anyhow::Result<Option<String>> {
        let tip = crate::activities::rebase::branch_tip(worktree, branch)?;
        if tip == commit || crate::activities::rebase::is_descendant(worktree, commit, &tip)? {
            return Ok(Some(commit.to_owned()));
        }
        if let Some(task) = task.filter(|t| !t.is_empty()) {
            let tip_tree = crate::project::git_clean(worktree, &["rev-parse", &format!("{tip}^{{tree}}")])?;
            let commit_tree = crate::project::git_clean(worktree, &["rev-parse", &format!("{commit}^{{tree}}")])?;
            let body = crate::project::git_clean(worktree, &["log", "-1", "--format=%B", &tip])?;
            if tip_tree == commit_tree && body.contains(task) && body.contains("What:") {
                return Ok(Some(tip));
            }
        }
        Ok(None)
    }

    pub fn precheck(store: &Store, q: &LandingQuery<'_>, worktree: &Path, branch: &str, commit: &str) -> anyhow::Result<LandingDecision> {
        if let Some(sha) = already_landed(worktree, branch, commit, Some(q.task))? {
            return Ok(LandingDecision::AlreadyLanded(sha));
        }
        declaration_check(store, q.task, worktree, branch, commit)?;
        let measured = measured_tree(store, q, worktree, branch, commit)?;
        check_landing(store, &LandingQuery { tree: &measured, ..*q }).map(LandingDecision::Checked)
    }

    pub fn measured_tree(store: &Store, q: &LandingQuery<'_>, worktree: &Path, branch: &str, commit: &str) -> anyhow::Result<String> {
        let Some(earned) = q.earned_on.map(str::trim).filter(|e| !e.is_empty()) else { return Ok(q.tree.to_owned()) };
        if earned == commit {
            return Ok(q.tree.to_owned());
        }
        if !crate::types::is_bot_branch(branch) {
            bail!("the checks earned on {earned} stand only for a landing on a bot's own branch, not on {branch}");
        }
        carried_by_rebases(store, q.task, q.repo, earned, commit)?;
        crate::project::git_clean(worktree, &["rev-parse", "--verify", &format!("{earned}^{{tree}}")])
            .with_context(|| format!("the checks were earned on {earned}, which is not a commit in {}", worktree.display()))
    }

    pub fn carried_by_rebases(store: &Store, task: &str, repo: &str, earned: &str, commit: &str) -> anyhow::Result<()> {
        let acts = store.activities_of(task)?;
        let mut at = earned.to_owned();
        for a in acts.iter().filter(|a| a.kind == "rebase" && a.status.as_deref() == Some("rebased")) {
            let Some(r) = a.result.as_ref() else { continue };
            let said = |k: &str| r.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty());
            if said("repo") != Some(repo) || said("old_commit") != Some(at.as_str()) {
                continue;
            }
            if let (Some(round), Some(worktree)) = (said("round_commit"), said("worktree_commit")) {
                if round != worktree {
                    bail!("the rebase that carried {at} landed the worktree's commit {worktree} with the round's {round}, so the checks earned on {earned} do not stand for {commit}");
                }
            }
            let Some(new) = said("new_commit") else { continue };
            at = new.to_owned();
            if at == commit {
                return Ok(());
            }
        }
        bail!("no rebase of this task carries {earned}, the commit the checks were earned on, to {commit}")
    }

    pub fn check_landing(store: &Store, q: &LandingQuery<'_>) -> anyhow::Result<Checked> {
        let mut problems = Vec::new();
        if q.run_id.is_empty() {
            problems.push("land is not run inside a workflow run: no run id in the activity context".to_owned());
        }
        let rows = store.green_verifications(q.task, q.tree, q.run_id)?;
        let not_run: Vec<String> = store.not_run_verifications(q.task, q.tree, q.run_id)?.iter().filter_map(|r| r.result.as_ref().and_then(|v| v.get("item")).and_then(Value::as_str).map(str::to_owned)).collect();
        let mut have: Vec<String> = Vec::new();
        for r in &rows {
            if let Some(i) = r.result.as_ref().and_then(|v| v.get("item")).and_then(Value::as_str) {
                have.push(i.to_owned());
            }
        }
        for item in q.expected_items {
            let carried = q.reds.iter().any(|red| super::red_item_name(red) == item.as_str());
            if !have.iter().any(|h| h == item) && !not_run.iter().any(|h| h == item) && !carried {
                problems.push(format!("no green verification row for item {item:?} on tree {} in this workflow run", short(q.tree)));
            }
        }
        let fingerprints: Vec<String> = rows.iter().filter(|r| r.result.as_ref().and_then(|v| v.get("builtin")).and_then(Value::as_bool) != Some(true)).filter_map(|r| r.result.as_ref().and_then(|v| v.get("fingerprint")).and_then(Value::as_str).map(str::to_owned)).collect();
        if !q.expected_items.is_empty() && !have.is_empty() && q.reds.is_empty() {
            if q.receipt.get("verdict").and_then(Value::as_str) != Some("green") {
                problems.push(format!("receipt verdict is {:?}, not green", q.receipt.get("verdict").and_then(Value::as_str).unwrap_or("missing")));
            }
            if q.receipt.get("ticket").and_then(Value::as_str) != Some(q.task) {
                problems.push(format!("receipt ticket is {:?}", q.receipt.get("ticket").and_then(Value::as_str).unwrap_or("missing")));
            }
            if q.receipt.get("tree").and_then(Value::as_str) != Some(q.tree) {
                problems.push(format!("receipt tree {} is not the tree the checks were earned on ({})", q.receipt.get("tree").and_then(Value::as_str).unwrap_or("missing"), short(q.tree)));
            }
            let rf = q.receipt.pointer("/env/fingerprint").and_then(Value::as_str).unwrap_or("");
            if !fingerprints.is_empty() && fingerprints.iter().any(|f| f != rf) {
                problems.push("receipt env.fingerprint does not match the recorded verification row(s)".to_owned());
            }
        }
        if !problems.is_empty() {
            bail!("land refused: {}", problems.join("; "));
        }
        Ok(Checked { fingerprints, measured: q.tree.to_owned() })
    }

    pub const DECLARATION_UNKNOWN: &str = "which this control plane does not know; land the control change first or in the same task";

    pub fn declaration_names_added(worktree: &Path, branch: &str, commit: &str) -> anyhow::Result<Vec<String>> {
        let changed = crate::project::git_clean(worktree, &["diff", "--name-only", "--no-renames", &format!("{branch}..{commit}")])?;
        let mut out = Vec::new();
        for path in changed.lines().map(str::trim).filter(|p| Path::new(p).file_name().is_some_and(|n| n == "sandbar.project")) {
            let before = crate::project::git_clean(worktree, &["show", &format!("{branch}:{path}")]).unwrap_or_default();
            let after = crate::project::git_clean(worktree, &["show", &format!("{commit}:{path}")]).unwrap_or_default();
            let known = |text: &str| crate::project::parse_project(text).map(|p| declaration_names(&p)).unwrap_or_default();
            let old = known(&before);
            out.extend(known(&after).into_iter().filter(|n| !old.contains(n)));
        }
        Ok(out)
    }

    pub fn declaration_names(p: &crate::project::ProjectFile) -> Vec<String> {
        let mut names: Vec<String> = p.workflows.values().map(|w| w.definition.trim().to_owned()).filter(|d| d.starts_with("builtin.")).collect();
        names.extend(p.verifications.iter().filter_map(|v| v.tool.as_deref().map(str::trim)).filter(|t| t.starts_with("builtin.")).map(str::to_owned));
        names.sort();
        names.dedup();
        names
    }

    pub fn defined_by_task(store: &Store, task: &str, name: &str) -> anyhow::Result<bool> {
        let Some(t) = store.task(task)? else { return Ok(false) };
        let Some(p) = store.project(&t.project)? else { return Ok(false) };
        let runs = Path::new(&p.workspace).join(".sandbar/runs");
        for wt in t.worktrees.as_array().map(Vec::as_slice).unwrap_or_default() {
            let Some(repo) = wt.get("repo").and_then(Value::as_str) else { continue };
            let Some(base) = wt.get("base_commit").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else { continue };
            let dir = crate::types::task_worktree_dir(&runs.join(&t.id), &t.id, repo);
            if crate::project::git_clean(&dir, &["rev-parse", "--verify", &format!("{base}^{{commit}}")]).is_err() {
                continue;
            }
            for (file, const_name) in [("control/src/builtin.rs", "BUILTIN_TOOLS"), ("control/src/project.rs", "BUILTIN_WORKFLOWS")] {
                let Ok(after) = crate::project::git_clean(&dir, &["show", &format!("HEAD:{file}")]) else { continue };
                if !crate::builtin::registry_names(&after, const_name).iter().any(|n| n == name) {
                    continue;
                }
                let before = crate::project::git_clean(&dir, &["show", &format!("{base}:{file}")]).unwrap_or_default();
                if !crate::builtin::registry_names(&before, const_name).iter().any(|n| n == name) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub fn declaration_check(store: &Store, task: &str, worktree: &Path, branch: &str, commit: &str) -> anyhow::Result<()> {
        let mut refused = Vec::new();
        for name in declaration_names_added(worktree, branch, commit)? {
            let running = crate::builtin::is_builtin(&name) || crate::project::known_workflow(&name);
            if !running && !defined_by_task(store, task, &name)? {
                refused.push(format!("this declaration names {name}, {DECLARATION_UNKNOWN}"));
            }
        }
        if !refused.is_empty() {
            bail!("{}", refused.join("; "));
        }
        Ok(())
    }

    fn short(s: &str) -> &str {
        s.get(..12.min(s.len())).unwrap_or(s)
    }

    #[cfg(test)]
    mod tests;
