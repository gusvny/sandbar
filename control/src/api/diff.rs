use super::*;


#[derive(Deserialize)]
pub(super) struct DiffQuery {
    #[serde(default)]
    pub(super) repo: Option<String>,
    #[serde(default)]
    pub(super) path: Option<String>,
}

pub(super) async fn get_diff(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>, Query(q): Query<DiffQuery>) -> Response {
    let Some(t) = s.store.blocking().task(&id).await.ok().flatten() else {
        return err(StatusCode::NOT_FOUND, "task-not-found", format!("task {id:?} does not exist"));
    };
    let entries: Vec<Value> = t.worktrees.as_array().cloned().unwrap_or_default();
    let found = match q.repo.as_deref() {
        Some(r) => entries.iter().find(|w| w.get("repo").and_then(Value::as_str) == Some(r)).cloned(),
        None if entries.len() == 1 => Some(entries[0].clone()),
        None => None,
    };
    let Some(w) = found else {
        return err(StatusCode::NOT_FOUND, "repo-not-in-task", format!("task {id} has no worktree for repository {:?}; its worktrees are {}", q.repo, entries.iter().map(|w| w["repo"].as_str().unwrap_or("")).collect::<Vec<_>>().join(", ")));
    };
    let (Some(repo), Some(base)) = (w["repo"].as_str(), w["base_commit"].as_str()) else {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "store", format!("worktree entry of task {id} has no repo or base_commit"));
    };
    let (repo, base) = (repo.to_owned(), base.to_owned());
    let path = q.path.clone().filter(|p| !p.trim().is_empty());
    let loaded = s.store.blocking().project(&t.project).await.ok().flatten().and_then(|p| project::load_workspace(Path::new(&p.workspace)).ok());
    let Some(loaded) = loaded else { return err(StatusCode::CONFLICT, "project-refused", format!("the project of task {id} can no longer be loaded")) };
    let ws = PathBuf::from(&loaded.workspace);
    let wt = crate::types::task_worktree_dir(&ws.join(".sandbar/runs").join(&id), &id, &repo);
    let (dir, against) = if wt.join(".git").exists() {
        (wt, if t.close_state.is_none() { None } else { Some("HEAD".to_owned()) })
    } else if let Some(c) = w["commit"].as_str().filter(|c| !c.is_empty()) {
        (ws.join(&repo), Some(c.to_owned()))
    } else {
        return err(StatusCode::CONFLICT, "worktree-gone", format!("the worktree of repository {repo} is gone and nothing was landed; there is no diff to show"));
    };
    if let Some(p) = path.as_deref() {
        if project::relative_under_workspace(&ws, p).is_err() {
            return err(StatusCode::BAD_REQUEST, "task-refused", format!("path {p:?} must be a relative path inside the repository"));
        }
    }
    let between = format!("between {base} and {}", against.as_deref().unwrap_or("the worktree"));
    let busy = t.close_state.is_none() && crate::live::work_in_flight(&s.store.blocking().activities_of(&id).await.unwrap_or_default());
    let diff = tokio::task::spawn_blocking(move || match &against {
        None => crate::live::standing_diff(&dir, &base, path.as_deref(), busy),
        Some(head) => {
            let mut args = vec!["diff".to_owned(), base.clone(), head.clone()];
            if let Some(p) = path.as_deref() {
                args.push("--".to_owned());
                args.push(p.to_owned());
            }
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            crate::git_reads::refs_raw(&dir, &refs, || project::git_raw(&dir, &refs))
        }
    }).await;
    match diff {
        Ok(Ok(text)) => (
            [(axum::http::header::CONTENT_TYPE, "text/plain; charset=utf-8")],
            text,
        ).into_response(),
        Ok(Err(e)) => err(StatusCode::CONFLICT, "diff-failed", format!("git diff in repository {repo} {between} failed: {e}")),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, "diff", format!("git diff did not run: {e}")),
    }
}
