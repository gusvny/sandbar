use super::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeasuredIn {
    pub task: String,
    pub repos: Vec<RepoTarget>,
    pub commits: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MeasuredOut {
    pub repos: Vec<RepoTarget>,
}

pub(crate) fn measured_tree_dir(task_dir: &Path, task_id: &str, repo_id: &str) -> PathBuf {
    task_dir.join(MEASURED_TREES_DIR).join(format!("{task_id}-{repo_id}.measured"))
}

fn measured_tree(r: &RepoTarget, task: &str, commit: &str) -> anyhow::Result<RepoTarget> {
    let worktree = PathBuf::from(&r.worktree);
    let task_dir = worktree
        .parent()
        .with_context(|| format!("the worktree {} has no task directory", r.worktree))?
        .to_path_buf();
    let repo_dir = main_checkout_of(&worktree).with_context(|| format!("{} is not a linked git worktree", r.worktree))?;
    let tree = measured_tree_dir(&task_dir, task, &r.id);
    crate::worktrees::create(&repo_dir, &tree, commit)?;
    let head = crate::project::git(&tree, &["rev-parse", "HEAD"])?;
    anyhow::ensure!(head == commit, "the measured tree {} is at {head}, not at the commit under test {commit}", tree.display());
    Ok(RepoTarget { worktree: tree.to_string_lossy().into_owned(), ..r.clone() })
}

pub(crate) fn measured_trees(input: &MeasuredIn) -> anyhow::Result<MeasuredOut> {
    let mut repos = Vec::new();
    for r in &input.repos {
        let Some(commit) = input.commits.get(&r.id) else { continue };
        repos.push(measured_tree(r, &input.task, commit)?);
    }
    Ok(MeasuredOut { repos })
}

pub(crate) fn measured_trees_of(store: &Store, input: &MeasuredIn) -> anyhow::Result<MeasuredOut> {
    let out = measured_trees(input)?;
    if input.repos.is_empty() {
        return Ok(out);
    }
    let Some(t) = store.task(&input.task)? else { return Ok(out) };
    let Some(p) = store.project(&t.project)? else { return Ok(out) };
    for line in user_documents_beside(input, &t, Path::new(&p.workspace)) {
        eprintln!("[measured] task {}: {line}", input.task);
    }
    Ok(out)
}

pub(crate) fn user_documents_beside(input: &MeasuredIn, t: &crate::store::TaskRow, workspace: &Path) -> Vec<String> {
    let Some(task_dir) = input.repos.iter().find_map(|r| Path::new(&r.worktree).parent().map(Path::to_path_buf)) else { return Vec::new() };
    let opened = worktree_repo_ids(t);
    let moved_on = opened.iter().any(|repo| {
        worktree_base(t, repo).is_some_and(|base| crate::repo_open::recorded_base(t, repo).is_some_and(|(_, opening)| opening != base))
    });
    let mut said = Vec::new();
    for (repo, _) in t.bases.as_object().into_iter().flatten() {
        if opened.iter().any(|o| o == repo) {
            continue;
        }
        let Some((branch, opening)) = crate::repo_open::recorded_base(t, repo) else { continue };
        if !declares_user_documents(&workspace.join(repo)) {
            continue;
        }
        let (commit, why) = match moved_on.then(|| branch_tip(workspace, repo, &branch)).flatten() {
            Some(tip) => (tip, "the tip of its branch now, the task's own tree having moved on since it opened"),
            None => (opening.clone(), "the commit the task opened at"),
        };
        let tree = measured_tree_dir(&task_dir, &input.task, repo);
        match crate::worktrees::create(&workspace.join(repo), &tree, &commit) {
            Ok(()) => said.push(format!("the user documents of repository {repo} stand beside the measured trees at {commit}: {why}")),
            Err(e) => said.push(format!("the user documents of repository {repo} are NOT put beside the measured trees at {commit}: {e:#}; a suite on the trees reads the workspace's checkout of it")),
        }
    }
    said
}

fn worktree_base(t: &crate::store::TaskRow, repo: &str) -> Option<String> {
    t.worktrees.as_array()?.iter().find(|w| w.get("repo").and_then(Value::as_str) == Some(repo)).and_then(|w| w.get("base_commit")).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned)
}

fn branch_tip(workspace: &Path, repo: &str, branch: &str) -> Option<String> {
    crate::project::git(&workspace.join(repo), &["rev-parse", "--verify", &format!("refs/heads/{branch}")]).ok()
}

pub(crate) fn remove_measured_trees_beside(task_dir: &Path, task: &str) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(task_dir.join(MEASURED_TREES_DIR)) else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|entry| Some(entry.file_name().to_str()?.strip_prefix(task)?.strip_prefix('-')?.strip_suffix(".measured")?.to_owned()))
        .filter_map(|repo| match remove_measured_tree(task_dir, task, &repo) {
            Ok(true) => Some(format!("measured tree {repo} removed, the user documents beside the task's trees")),
            Ok(false) => None,
            Err(e) => Some(format!("measured tree {repo} NOT removed: {e}")),
        })
        .collect()
}

pub(crate) fn remove_measured_tree(task_dir: &Path, task: &str, repo: &str) -> Result<bool, String> {
    let tree = measured_tree_dir(task_dir, task, repo);
    if !tree.join(".git").is_file() {
        return Ok(false);
    }
    let repo_dir = main_checkout_of(&tree).unwrap_or_else(|| tree.clone());
    crate::worktrees::remove(&repo_dir, &tree).map_err(|e| e.to_string())?;
    if let Some(dir) = tree.parent() {
        let _ = std::fs::remove_dir(dir);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn git(dir: &Path, args: &[&str]) -> String {
        crate::project::git(dir, args).unwrap()
    }

    fn commit(dir: &Path, text: &str) -> String {
        std::fs::write(dir.join("f"), text).unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", text]);
        git(dir, &["rev-parse", "HEAD"])
    }

    fn scene(tag: &str) -> (PathBuf, String, RepoTarget, RepoTarget, String) {
        let d = crate::test_dir(tag);
        let ws = d.join("ws");
        let task = "261213-meAs";
        let task_dir = ws.join(".sandbar/runs").join(task);
        let repo = ws.join("app");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        let base = commit(&repo, "one");
        let wt = crate::types::task_worktree_dir(&task_dir, task, "app");
        crate::worktrees::create(&repo, &wt, &base).unwrap();
        let target = RepoTarget { id: "app".into(), branch: "bot/Otter".into(), mode: String::new(), base_commit: base.clone(), worktree: wt.to_string_lossy().into_owned() };
        (d, task.to_owned(), target, RepoTarget { id: "app".into(), branch: "main".into(), mode: String::new(), base_commit: String::new(), worktree: repo.to_string_lossy().into_owned() }, base)
    }

    fn out_of(target: &RepoTarget, commits: &[(&str, &str)]) -> MeasuredOut {
        measured_trees(&MeasuredIn { task: "261213-meAs".into(), repos: vec![target.clone()], commits: commits.iter().map(|(r, c)| (r.to_string(), c.to_string())).collect() }).unwrap()
    }

    #[test]
    fn the_measured_tree_is_the_control_plane_s_commit_detached_and_clean_while_the_developer_s_worktree_changes() {
        let (d, _task, target, _main, base) = scene("measured-tree");
        let head = commit(Path::new(&target.worktree), "two");
        std::fs::write(Path::new(&target.worktree).join("f"), "the developer is already editing").unwrap();
        std::fs::write(Path::new(&target.worktree).join("new.rs"), "fn main() {}").unwrap();
        let out = out_of(&target, &[("app", &head)]);
        assert_eq!(out.repos.len(), 1);
        let task_dir = Path::new(&target.worktree).parent().unwrap();
        let tree = PathBuf::from(&out.repos[0].worktree);
        assert_eq!(tree, measured_tree_dir(task_dir, "261213-meAs", "app"), "under the task directory, so the close's build-output sweep and process sweep cover it");
        assert_eq!(tree.parent(), Some(task_dir.join(MEASURED_TREES_DIR).as_path()), "in the task directory's own directory of measured trees, where every tree of a measuring sits beside the others");
        assert_ne!(tree.parent(), Some(task_dir), "and not beside the task's worktrees: what the developer changes after the round begins is not a sibling of the tree that is measured");
        assert_ne!(tree, Path::new(&target.worktree), "the suite and the review read the control plane's tree, never the developer's worktree");
        assert_eq!((out.repos[0].id.as_str(), out.repos[0].branch.as_str(), out.repos[0].base_commit.as_str()), ("app", "bot/Otter", base.as_str()), "the target keeps everything of the repository but its path");
        assert_eq!(git(&tree, &["rev-parse", "HEAD"]), head, "HEAD is the commit the control plane made");
        assert_eq!(git(&tree, &["rev-parse", "--abbrev-ref", "HEAD"]), "HEAD", "detached: no branch is checked out twice");
        assert_eq!(git(&tree, &["status", "--porcelain", "--untracked-files=all"]), "", "clean, as a verification requires");
        assert_eq!(std::fs::read_to_string(tree.join("f")).unwrap(), "two", "it holds the commit's content, not the developer's edits");
        assert!(!tree.join("new.rs").exists(), "what the developer adds after the round began reaches the measuring tree");
        assert_eq!(git(Path::new(&target.worktree), &["rev-parse", "HEAD"]), head, "the developer's worktree keeps its HEAD");
        assert_eq!(std::fs::read_to_string(Path::new(&target.worktree).join("f")).unwrap(), "the developer is already editing", "and its uncommitted work");
        let listed = git(&main_checkout(&d), &["worktree", "list", "--porcelain"]);
        assert!(listed.contains(&format!("worktree {}", tree.display())) && listed.contains(&format!("worktree {}", target.worktree)), "both are worktrees of the one repository:\n{listed}");
        let _ = std::fs::remove_dir_all(d);
    }

    fn main_checkout(d: &Path) -> PathBuf {
        d.join("ws/app")
    }

    #[test]
    fn a_measuring_that_comes_again_gets_the_new_commit_in_the_same_tree_and_the_close_removes_it() {
        let (d, _task, target, _main, _base) = scene("measured-tree-again");
        let first = commit(Path::new(&target.worktree), "two");
        let one = out_of(&target, &[("app", &first)]);
        let second = commit(Path::new(&target.worktree), "three");
        let two = out_of(&target, &[("app", &second)]);
        assert_eq!(one.repos[0].worktree, two.repos[0].worktree, "one measured tree per task and repository: each measuring moves it");
        let tree = PathBuf::from(&two.repos[0].worktree);
        assert_eq!(git(&tree, &["rev-parse", "HEAD"]), second, "the tree that lands is the one measured: the rework's commit");
        assert_eq!(git(&tree, &["status", "--porcelain"]), "", "and it is clean");
        let task_dir = Path::new(&target.worktree).parent().unwrap();
        let listed = |needle: &str| git(&main_checkout(&d), &["worktree", "list", "--porcelain"]).matches(needle).count();
        assert_eq!(listed(&format!("worktree {}", tree.display())), 1, "no second administrative entry is left for the tree");
        let removed = remove_measured_tree(task_dir, "261213-meAs", "app").unwrap();
        assert!(removed, "the close removes the measured tree");
        assert!(!tree.exists(), "its directory is gone");
        assert!(!task_dir.join(MEASURED_TREES_DIR).exists(), "and the directory that held it, once it is empty: nothing of a measuring outlives the close");
        assert_eq!(listed(&format!("worktree {}", tree.display())), 0, "and its administrative entry with it");
        assert!(Path::new(&target.worktree).join(".git").is_file(), "the developer's worktree stays until the close takes it");
        assert!(!remove_measured_tree(task_dir, "261213-meAs", "app").unwrap(), "removing it again finds nothing and is no failure");
        assert!(!remove_measured_tree(task_dir, "261213-meAs", "lib").unwrap(), "a repository the task never measured has no tree to remove");
        assert!(task_dir.is_dir() && Path::new(&target.worktree).join(".git").is_file(), "only the measured trees' directory went: the task directory and the developer's worktree stay until the close takes them");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_measured_tree_refuses_to_stand_anywhere_but_the_commit_under_test() {
        let (d, _task, target, _main, _base) = scene("measured-tree-missing");
        let task_dir = Path::new(&target.worktree).parent().unwrap();
        let missing = measured_trees(&MeasuredIn { task: "261213-meAs".into(), repos: vec![target.clone()], commits: BTreeMap::from([("app".to_owned(), "0000000000000000000000000000000000000000".to_owned())]) });
        let why = missing.err().expect("a commit the repository does not hold").to_string();
        assert!(why.contains("git worktree add failed") || why.contains("not at the commit under test"), "{why}");
        assert!(!measured_tree_dir(task_dir, "261213-meAs", "app").exists(), "the refused tree leaves no directory behind");
        assert!(!task_dir.join(MEASURED_TREES_DIR).exists(), "nor an empty directory that was to hold it");
        let none = out_of(&target, &[]);
        assert!(none.repos.is_empty(), "a repository with no commit to measure gets no tree");
        let plain = RepoTarget { worktree: d.join("ws/not-a-worktree").to_string_lossy().into_owned(), ..target.clone() };
        std::fs::create_dir_all(&plain.worktree).unwrap();
        let why = measured_trees(&MeasuredIn { task: "261213-meAs".into(), repos: vec![plain], commits: BTreeMap::from([("app".to_owned(), "a".to_owned())]) }).err().expect("no repository, no tree").to_string();
        assert!(why.contains("is not a linked git worktree"), "{why}");
        let _ = std::fs::remove_dir_all(d);
    }

    const A_DECLARATION: &str = "version = 1\nname = \"sandbar\"\n\n[[knowledges]]\nid = \"user\"\npath = \"user\"\n";
    const GUIDE_AT_THE_COMMIT: &str = "# tasks\nthe text of the commit the control plane made\n";

    fn a_knowledge_repository(d: &Path, task: &str) -> RepoTarget {
        let ws = d.join("ws");
        let repo = ws.join("knowledge");
        std::fs::create_dir_all(repo.join("user/guide")).unwrap();
        std::fs::write(repo.join("sandbar.project"), A_DECLARATION).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("user/guide/tasks.md"), GUIDE_AT_THE_COMMIT).unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
        let head = git(&repo, &["rev-parse", "HEAD"]);
        let wt = crate::types::task_worktree_dir(&ws.join(".sandbar/runs").join(task), task, "knowledge");
        crate::worktrees::create(&repo, &wt, &head).unwrap();
        RepoTarget { id: "knowledge".into(), branch: "main".into(), mode: String::new(), base_commit: head, worktree: wt.to_string_lossy().into_owned() }
    }

    #[test]
    fn a_task_s_measured_trees_sit_together_apart_from_the_developer_s_worktrees_so_a_measured_suite_reads_the_control_plane_s_knowledge_commit_only() {
        let (d, task, app, _main, _base) = scene("measured-trees-apart");
        let knowledge = a_knowledge_repository(&d, &task);
        let app_commit = commit(Path::new(&app.worktree), "two");
        let commits = BTreeMap::from([("app".to_owned(), app_commit), ("knowledge".to_owned(), knowledge.base_commit.clone())]);
        let out = measured_trees(&MeasuredIn { task: task.clone(), repos: vec![app.clone(), knowledge.clone()], commits }).unwrap();
        let tree = PathBuf::from(&out.repos[0].worktree);
        let knowledge_tree = PathBuf::from(&out.repos[1].worktree);
        let task_dir = Path::new(&app.worktree).parent().unwrap();
        let developer_knowledge = PathBuf::from(&knowledge.worktree);
        std::fs::write(developer_knowledge.join("user/guide/tasks.md"), "the developer is already editing").unwrap();
        let workspace = d.join("ws");
        let ws = workspace.to_string_lossy().into_owned();
        assert_eq!(
            user_documents_dirs(&tree, &ws),
            vec![knowledge_tree.clone()],
            "a verification on the measured tree reads one copy of the user documents: the measured tree of the repository that declares them, never the developer's worktree beside the task's"
        );
        assert_eq!(std::fs::read_to_string(knowledge_tree.join("user/guide/tasks.md")).unwrap(), GUIDE_AT_THE_COMMIT, "so it reads the commit's text, not what the developer is writing while the measuring runs");
        assert_eq!(git(&knowledge_tree, &["rev-parse", "HEAD"]), knowledge.base_commit, "the user documents are the commit the control plane made for that repository");
        assert_eq!(
            user_documents_dirs(Path::new(&app.worktree), &ws),
            vec![developer_knowledge.clone()],
            "a verification on the developer's own worktree still reads the task's knowledge worktree beside it, as every run on a task worktree did"
        );
        assert_eq!(directories_declaring_user_documents(Some(task_dir)), vec![developer_knowledge.clone()], "exactly one directory beside a developer's worktree declares the user documents: the directory of the measured trees declares none");
        assert_eq!(tree.parent(), knowledge_tree.parent(), "the trees of one measuring sit beside each other, each at the commit the control plane made for its repository");
        assert_eq!(tree.parent(), Some(task_dir.join(MEASURED_TREES_DIR).as_path()), "in the task directory's own directory of measured trees");
        assert_ne!(tree.parent(), Some(task_dir), "and apart from the developer's worktrees: a suite finds the user documents by the directories beside the tree it measures, and a developer's worktree is never one of them");
        assert!(remove_measured_tree(task_dir, &task, "app").unwrap(), "the close removes a measured tree");
        assert!(knowledge_tree.join(".git").is_file() && task_dir.join(MEASURED_TREES_DIR).is_dir(), "and the directory of the measured trees stays while one is still in it");
        assert!(remove_measured_tree(task_dir, &task, "knowledge").unwrap());
        assert!(!task_dir.join(MEASURED_TREES_DIR).exists(), "and goes with the last of them: nothing of a measuring outlives the close");
        let _ = std::fs::remove_dir_all(d);
    }

    const GUIDE_OF_THE_OPENING: &str = "# refusals\n| refusal | when |\n| --- | --- |\n| a | one |\n| b | two |\n";
    const GUIDE_AFTER_A_REFUSAL_CHANGE: &str = "# refusals\n| refusal | when |\n| --- | --- |\n| a | one |\n| b | two |\n| c | three |\n";
    const REFUSALS_THE_CODE_EMITS: &str = "a\nb\n";

    fn a_knowledge_repository_that_moved_on(d: &Path) -> (String, String) {
        let repo = d.join("ws/knowledge");
        std::fs::create_dir_all(repo.join("user/guide")).unwrap();
        std::fs::write(repo.join("sandbar.project"), A_DECLARATION).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("user/guide/refusals.md"), GUIDE_OF_THE_OPENING).unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "the guide as the task opened"]);
        let opening = git(&repo, &["rev-parse", "HEAD"]);
        std::fs::write(repo.join("user/guide/refusals.md"), GUIDE_AFTER_A_REFUSAL_CHANGE).unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "a refusal change landed after the task opened"]);
        (opening, git(&repo, &["rev-parse", "HEAD"]))
    }

    fn a_task_tree(d: &Path, task: &str) -> (RepoTarget, String, String) {
        let repo = d.join("ws/app");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("f"), "one").unwrap();
        std::fs::write(repo.join("refusals.txt"), REFUSALS_THE_CODE_EMITS).unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
        let base = git(&repo, &["rev-parse", "HEAD"]);
        let wt = crate::types::task_worktree_dir(&d.join("ws/.sandbar/runs").join(task), task, "app");
        crate::worktrees::create(&repo, &wt, &base).unwrap();
        std::fs::write(wt.join("README"), "the task's own diff").unwrap();
        git(&wt, &["add", "-A"]);
        git(&wt, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "the task's diff"]);
        let head = git(&wt, &["rev-parse", "HEAD"]);
        let target = RepoTarget { id: "app".into(), branch: "bot/Otter".into(), mode: String::new(), base_commit: base.clone(), worktree: wt.to_string_lossy().into_owned() };
        (target, base, head)
    }

    fn a_task(task: &str, worktrees: Value, bases: Value) -> crate::store::TaskRow {
        crate::store::TaskRow {
            id: task.into(), project: "demo".into(), created_by: "Otter".into(), owner: None, created_at: crate::store::now(),
            tags: json!([]), title: "t".into(), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}),
            workflow: "quickdev".into(), workflow_id: Some("wf".into()), worktrees, rounds: 1,
            close_state: None, modified_at: crate::store::now(), interrupts: 0, bases,
        }
    }

    fn a_store(d: &Path, t: &crate::store::TaskRow) -> Store {
        let store = Store::open(&d.join("home")).unwrap();
        store.upsert_project("demo", d.join("ws").to_str().unwrap()).unwrap();
        store.insert_task(t).unwrap();
        store
    }

    fn the_guide_beside(tree: &Path) -> PathBuf {
        let declared = |dir: &Path| sandbar_agent::guide::declared_user_dir(dir).filter(|d| d.join("guide").is_dir());
        let found: Vec<PathBuf> = std::fs::read_dir(tree.parent().unwrap()).unwrap().flatten().map(|e| e.path()).filter(|p| p.is_dir()).filter_map(|p| declared(&p)).collect();
        assert_eq!(found.len(), 1, "one directory beside the tree declares the guide: {found:?}");
        found[0].clone()
    }

    fn drift(tree: &Path, documents: &Path) -> (Vec<String>, Vec<String>) {
        let rows = |text: String| text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with("| ---")).map(str::to_owned).collect::<BTreeSet<String>>();
        let emitted: BTreeSet<String> = rows(std::fs::read_to_string(tree.join("refusals.txt")).unwrap());
        let named: BTreeSet<String> = rows(std::fs::read_to_string(documents.join("guide/refusals.md")).unwrap()).into_iter().map(|row| row.trim_matches('|').split('|').next().unwrap_or("").trim().to_owned()).filter(|n| n != "refusal").collect();
        (named.difference(&emitted).cloned().collect(), emitted.difference(&named).cloned().collect())
    }

    fn measuring(task: &str, repos: Vec<RepoTarget>, commits: Vec<(&str, &str)>) -> MeasuredIn {
        MeasuredIn { task: task.into(), repos, commits: commits.into_iter().map(|(r, c)| (r.to_owned(), c.to_owned())).collect() }
    }

    fn trees_in(task_dir: &Path) -> Vec<String> {
        let dir = task_dir.join(MEASURED_TREES_DIR);
        std::fs::read_dir(&dir).map(|entries| entries.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default()
    }

    #[test]
    fn a_task_that_opened_no_knowledge_worktree_is_measured_against_the_knowledge_of_its_opening_however_far_the_workspace_s_has_moved_on() {
        let d = crate::test_dir("measured-knowledge-of-the-opening");
        let task = "261213-meAs";
        let (app, base, head) = a_task_tree(&d, task);
        let (opening, now) = a_knowledge_repository_that_moved_on(&d);
        assert_ne!(opening, now);
        let t = a_task(
            task,
            json!([{"repo": "app", "branch": "bot/Otter", "base_commit": base, "commit": head}]),
            json!({"app": {"branch": "bot/Otter", "base_commit": base}, "knowledge": {"branch": "main", "base_commit": opening}}),
        );
        let store = a_store(&d, &t);
        let out = measured_trees_of(&store, &measuring(task, vec![app.clone()], vec![("app", &head)])).unwrap();
        assert_eq!(out.repos.len(), 1, "the task's own measured trees are what the suites run on; the user documents beside them are not a repository of the task: {:?}", out.repos);
        let tree = PathBuf::from(&out.repos[0].worktree);
        let task_dir = tree.parent().unwrap().parent().unwrap();
        let beside = measured_tree_dir(task_dir, task, "knowledge");
        assert_eq!(git(&beside, &["rev-parse", "HEAD"]), opening, "the user documents stand at the commit the task recorded for their repository when it opened");
        assert_eq!(git(&d.join("ws/knowledge"), &["rev-parse", "HEAD"]), now, "while the workspace's checkout of it has moved on");
        assert_eq!(trees_in(task_dir), vec!["261213-meAs-app.measured", "261213-meAs-knowledge.measured"], "the task's tree and the user documents' tree, nothing more");
        let ws = d.join("ws").to_string_lossy().into_owned();
        let documents = UserDocumentsBeside::present(&tree, &ws);
        assert!(documents.links.is_empty(), "nothing is presented beside the tree: the directory of the measured trees already declares the user documents");
        assert_eq!(user_documents_dirs(&tree, &ws), vec![beside.clone()], "a host run reads the user documents there and nowhere else");
        let guide = the_guide_beside(&tree);
        assert_eq!(guide, beside.join("user"), "as the guide's own tests find them: the directory beside the tree that declares them");
        let (stale, missing) = drift(&tree, &guide);
        assert!(stale.is_empty() && missing.is_empty(), "the tree verifies green against the knowledge that belongs to it: stale {stale:?}, missing {missing:?}");
        let (stale, missing) = drift(&tree, &d.join("ws/knowledge/user"));
        assert_eq!((stale, missing), (vec!["c".to_owned()], vec![]), "which the workspace's checkout would not have let it: the refusal change that landed after the task opened is not the task's");
        assert_eq!(std::fs::read_to_string(tree.join("README")).unwrap(), "the task's own diff", "and the task's own diff is what it was");
        let listed = git(&d.join("ws/knowledge"), &["worktree", "list", "--porcelain"]);
        assert!(listed.contains(&format!("worktree {}", beside.display())), "the user documents are a worktree of their repository: {listed}");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_task_with_a_knowledge_worktree_keeps_its_own_knowledge_and_is_given_no_second_copy_beside_its_trees() {
        let d = crate::test_dir("measured-knowledge-own");
        let task = "261213-meAs";
        let (app, base, head) = a_task_tree(&d, task);
        let (opening, _now) = a_knowledge_repository_that_moved_on(&d);
        let knowledge = a_knowledge_repository_at(&d, task, &opening);
        let t = a_task(
            task,
            json!([{"repo": "app", "branch": "bot/Otter", "base_commit": base, "commit": head}, {"repo": "knowledge", "branch": "main", "base_commit": opening, "commit": null}]),
            json!({"app": {"branch": "bot/Otter", "base_commit": base}, "knowledge": {"branch": "main", "base_commit": opening}}),
        );
        let store = a_store(&d, &t);
        let out = measured_trees_of(&store, &measuring(task, vec![app, knowledge.clone()], vec![("app", &head), ("knowledge", &opening)])).unwrap();
        assert_eq!(out.repos.len(), 2, "the task's repositories, as it opened them");
        let tree = PathBuf::from(&out.repos[0].worktree);
        let task_dir = tree.parent().unwrap().parent().unwrap();
        assert_eq!(trees_in(task_dir), vec!["261213-meAs-app.measured", "261213-meAs-knowledge.measured"], "the measured tree of the task's own knowledge worktree, and no second copy beside it");
        let ws = d.join("ws").to_string_lossy().into_owned();
        let documents = UserDocumentsBeside::present(&tree, &ws);
        assert!(documents.links.is_empty(), "nothing more is presented");
        let _ = std::fs::remove_dir_all(d);
    }

    fn a_knowledge_repository_at(d: &Path, task: &str, at: &str) -> RepoTarget {
        let wt = crate::types::task_worktree_dir(&d.join("ws/.sandbar/runs").join(task), task, "knowledge");
        crate::worktrees::create(&d.join("ws/knowledge"), &wt, at).unwrap();
        RepoTarget { id: "knowledge".into(), branch: "main".into(), mode: String::new(), base_commit: at.into(), worktree: wt.to_string_lossy().into_owned() }
    }

    #[test]
    fn a_tree_rebased_onto_a_moved_tip_is_measured_against_the_knowledge_of_its_branch_now_not_of_the_opening() {
        let d = crate::test_dir("measured-knowledge-rebased");
        let task = "261213-meAs";
        let (app, base, head) = a_task_tree(&d, task);
        let (opening, now) = a_knowledge_repository_that_moved_on(&d);
        let t = a_task(
            task,
            json!([{"repo": "app", "branch": "bot/Otter", "base_commit": "a-tip-the-branch-moved-to", "commit": head}]),
            json!({"app": {"branch": "bot/Otter", "base_commit": base}, "knowledge": {"branch": "main", "base_commit": opening}}),
        );
        let store = a_store(&d, &t);
        let out = measured_trees_of(&store, &measuring(task, vec![app], vec![("app", &head)])).unwrap();
        let tree = PathBuf::from(&out.repos[0].worktree);
        let task_dir = tree.parent().unwrap().parent().unwrap();
        let beside = measured_tree_dir(task_dir, task, "knowledge");
        assert_eq!(git(&beside, &["rev-parse", "HEAD"]), now, "the task's tree no longer stands where it opened, so the user documents beside it are those of the moment it was brought up to date");
        assert_eq!(drift(&tree, &the_guide_beside(&tree)).0, vec!["c".to_owned()], "as the rebase's own verification would see it: a refusal the moved tip's knowledge names is the rebased tree's to answer for");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_task_that_records_no_base_for_the_knowledge_repository_is_given_the_workspace_s_checkout_as_before() {
        let d = crate::test_dir("measured-knowledge-no-base");
        let task = "261213-meAs";
        let (app, _base, head) = a_task_tree(&d, task);
        let _known = a_knowledge_repository_that_moved_on(&d);
        let store = a_store(&d, &a_task(task, json!([{"repo": "app", "branch": "bot/Otter", "base_commit": "", "commit": head}]), json!({})));
        let out = measured_trees_of(&store, &measuring(task, vec![app], vec![("app", &head)])).unwrap();
        let tree = PathBuf::from(&out.repos[0].worktree);
        let task_dir = tree.parent().unwrap().parent().unwrap();
        assert_eq!(trees_in(task_dir), vec!["261213-meAs-app.measured"], "a task from before bases were recorded gets no tree of the user documents");
        let ws = d.join("ws").to_string_lossy().into_owned();
        let documents = UserDocumentsBeside::present(&tree, &ws);
        assert_eq!(documents.links, vec![task_dir.join(MEASURED_TREES_DIR).join("knowledge")], "and a host run presents the workspace's checkout beside the tree, as it did");
        assert_eq!(std::fs::read_to_string(the_guide_beside(&tree).join("guide/refusals.md")).unwrap(), GUIDE_AFTER_A_REFUSAL_CHANGE, "which is the workspace's");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_task_whose_recorded_knowledge_commit_is_gone_from_the_repository_is_measured_all_the_same_and_the_workspace_s_checkout_is_presented() {
        let d = crate::test_dir("measured-knowledge-gone");
        let task = "261213-meAs";
        let (app, base, head) = a_task_tree(&d, task);
        let (_opening, _now) = a_knowledge_repository_that_moved_on(&d);
        let t = a_task(
            task,
            json!([{"repo": "app", "branch": "bot/Otter", "base_commit": base, "commit": head}]),
            json!({"app": {"branch": "bot/Otter", "base_commit": base}, "knowledge": {"branch": "main", "base_commit": "0000000000000000000000000000000000000001"}}),
        );
        let store = a_store(&d, &t);
        let out = measured_trees_of(&store, &measuring(task, vec![app], vec![("app", &head)])).unwrap();
        let tree = PathBuf::from(&out.repos[0].worktree);
        let task_dir = tree.parent().unwrap().parent().unwrap();
        assert_eq!(trees_in(task_dir), vec!["261213-meAs-app.measured"], "the task's own tree is measured; the user documents that cannot be made are not");
        let ws = d.join("ws").to_string_lossy().into_owned();
        let documents = UserDocumentsBeside::present(&tree, &ws);
        assert_eq!(documents.links.len(), 1, "and a host run presents the workspace's checkout");
        let _ = std::fs::remove_dir_all(d);
    }
}
