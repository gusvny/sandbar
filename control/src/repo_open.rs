#![allow(unreachable_pub)]
use anyhow::Context as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use rpi_agent::{AgentError, AgentTool, AgentToolResult, TextContentOrImage, ToolResultPartial};
use rpi_ai::types::{Schema, Tool};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::api::ApiFault;
use crate::store::{Store, TaskRow};
use crate::types::RepoTarget;

pub const REPO_NOT_IN_PROJECT: &str = "repo-not-in-project";

#[derive(Deserialize)]
struct RepoOpenArgs {
    repo: String,
}

struct RepoOpen {
    schema: Tool,
    store: Store,
    task: String,
}

fn declared_ids(loaded: &crate::project::LoadedProject) -> Vec<String> {
    loaded.project.repositories.iter().map(|r| r.id.clone()).collect()
}

fn task_worktree(task_dir: &Path, task: &str, repo: &str) -> PathBuf {
    crate::types::task_worktree_dir(task_dir, task, repo)
}

fn existing_entry(t: &TaskRow, repo: &str) -> Option<Value> {
    t.worktrees.as_array()?.iter().find(|w| w.get("repo").and_then(Value::as_str) == Some(repo)).cloned()
}

fn opener_landing_branch(t: &TaskRow, repo: &crate::project::Repository) -> String {
    let opener = t.created_by.trim();
    if opener.is_empty() || opener == "host" || opener.starts_with("session:") {
        repo.branch.clone()
    } else {
        crate::types::bot_branch(opener)
    }
}

fn target_branch(t: &TaskRow, repo: &crate::project::Repository) -> String {
    let recorded = crate::activities::landing_branches(t);
    match recorded.first() {
        Some((_, branch)) if crate::activities::lands_on_a_bot_branch(t) => branch.clone(),
        None => opener_landing_branch(t, repo),
        Some(_) => repo.branch.clone(),
    }
}

pub(crate) fn opening_bases(loaded: &crate::project::LoadedProject, ws: &Path, owner: Option<&str>) -> anyhow::Result<Value> {
    let mut out = serde_json::Map::new();
    for r in &loaded.project.repositories {
        let branch = owner.map(crate::types::bot_branch).unwrap_or_else(|| r.branch.clone());
        let tip = repository_tip(ws, r, &branch)?;
        out.insert(r.id.clone(), json!({"branch": branch, "base_commit": tip}));
    }
    Ok(Value::Object(out))
}

pub(crate) fn repository_tip(ws: &Path, repo: &crate::project::Repository, branch: &str) -> anyhow::Result<String> {
    let dir = ws.join(&repo.id);
    match crate::project::git(&dir, &["rev-parse", "--verify", &format!("refs/heads/{branch}")]) {
        Ok(t) => Ok(t),
        Err(_) => crate::project::git(&dir, &["rev-parse", "--verify", &format!("refs/heads/{}", repo.branch)])
            .with_context(|| format!("repository {:?}: branch {:?} does not exist", repo.id, repo.branch)),
    }
}

pub(crate) fn recorded_base(t: &TaskRow, repo: &str) -> Option<(String, String)> {
    recorded_base_of(t.bases.get(repo)?)
}

pub(crate) fn recorded_base_of(b: &Value) -> Option<(String, String)> {
    let branch = b.get("branch").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())?;
    let base = b.get("base_commit").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())?;
    Some((branch.to_owned(), base.to_owned()))
}

pub(crate) fn open_repo(store: &Store, task: &str, repo_id: &str) -> Result<Value, ApiFault> {
    let repo_id = repo_id.trim();
    if repo_id.is_empty() {
        return Err(ApiFault::new(axum::http::StatusCode::BAD_REQUEST, "task-refused", "repo_open needs a repository id"));
    }
    let Some(t) = store.task(task).map_err(|e| ApiFault::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()))? else {
        return Err(ApiFault::new(axum::http::StatusCode::NOT_FOUND, "task-not-found", format!("task {task:?} does not exist")));
    };
    if let Some(close) = &t.close_state {
        return Err(ApiFault::new(axum::http::StatusCode::CONFLICT, "task-closed", format!("task {task} is closed ({close}); no repository is opened on it")));
    }
    let Some(p) = store.project(&t.project).map_err(|e| ApiFault::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()))? else {
        return Err(ApiFault::new(axum::http::StatusCode::NOT_FOUND, "project-not-found", format!("project {:?} is not registered", t.project)));
    };
    let loaded = crate::project::load_workspace(Path::new(&p.workspace)).map_err(|r| ApiFault::new(axum::http::StatusCode::BAD_REQUEST, "project-refused", r.to_string()))?;
    let ids = declared_ids(&loaded);
    let Some(repo) = loaded.project.repositories.iter().find(|r| r.id == repo_id).cloned() else {
        return Err(ApiFault::new(axum::http::StatusCode::BAD_REQUEST, REPO_NOT_IN_PROJECT, format!("repository {repo_id:?} is not declared in the project file; the project's repositories are {}", ids.join(", "))));
    };
    let ws = PathBuf::from(&loaded.workspace);
    let task_dir = ws.join(".sandbar").join("runs").join(&t.id);
    let wt = task_worktree(&task_dir, &t.id, &repo.id);
    if let Some(entry) = existing_entry(&t, &repo.id) {
        let branch = entry.get("branch").and_then(Value::as_str).unwrap_or(&repo.branch).to_owned();
        let base = entry.get("base_commit").and_then(Value::as_str).unwrap_or("").to_owned();
        return Ok(json!({"repo": repo.id, "worktree": wt.to_string_lossy(), "branch": branch, "base_commit": base, "opened": false}));
    }
    let (mut branch, mut tip) = match recorded_base(&t, &repo.id) {
        Some(recorded) => recorded,
        None => {
            let branch = target_branch(&t, &repo);
            let tip = repository_tip(&ws, &repo, &branch).map_err(|e| ApiFault::new(axum::http::StatusCode::CONFLICT, "repository-git", e.to_string()))?;
            (branch, tip)
        }
    };
    let repo_dir = ws.join(&repo.id);
    let pr_branch_name = format!("task/{}", t.id);
    let is_pr_task = t.worktrees.as_array().into_iter().flatten().filter_map(|w| w.get("branch").and_then(Value::as_str)).any(|b| b == pr_branch_name.as_str());
    if is_pr_task {
        crate::project::git(&repo_dir, &["fetch", "origin", &repo.branch]).map_err(|e| ApiFault::new(axum::http::StatusCode::BAD_REQUEST, "task-refused", format!("cannot fetch origin {} for task-pr branch: {e}", repo.branch)))?;
        let origin_ref = format!("origin/{}", repo.branch);
        branch = pr_branch_name;
        tip = crate::project::git(&repo_dir, &["rev-parse", "--verify", &origin_ref]).unwrap_or(tip);
        crate::worktrees::create_branch(&repo_dir, &wt, &branch, &tip)
    } else {
        crate::worktrees::create(&repo_dir, &wt, &tip)
    }.map_err(|e| ApiFault::new(axum::http::StatusCode::CONFLICT, "task-refused", format!("cannot open repository {:?}: {e}", repo.id)))?;
    let entry = json!({"repo": repo.id, "branch": branch, "base_commit": tip, "commit": null, "merge_request": null});
    let mut wts = t.worktrees.as_array().cloned().unwrap_or_default();
    wts.push(entry);
    if let Err(e) = store.set_worktrees(&t.id, &wts) {
        let _ = crate::worktrees::remove(&repo_dir, &wt);
        return Err(ApiFault::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()));
    }
    let opened = RepoTarget { id: repo.id.clone(), branch: branch.clone(), mode: repo.mode.clone(), base_commit: tip.clone(), worktree: wt.to_string_lossy().into_owned() };
    remember_opened(&task_dir, &opened);
    Ok(json!({"repo": repo.id, "worktree": wt.to_string_lossy(), "branch": branch, "base_commit": tip, "opened": true}))
}

fn remember_opened(task_dir: &Path, opened: &RepoTarget) {
    let path = task_dir.join("run").join("repo-open.json");
    let mut all: Vec<RepoTarget> = std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
    if all.iter().any(|r| r.id == opened.id) {
        return;
    }
    all.push(opened.clone());
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string(&all) {
        let _ = std::fs::write(path, text);
    }
}

impl RepoOpen {
    fn new(store: Store, task: String) -> Self {
        Self {
            store,
            task,
            schema: Tool {
                name: "repo_open".into(),
                description: "Open one more repository of this task's project: it makes that repository's worktree and branch on this task, records it on the task, and answers the path. Call it when the work needs a repository the task did not open; a repository the project does not declare is refused with the list. Calling it again for the same repository changes nothing.".into(),
                parameters: Schema::new(json!({
                    "type": "object",
                    "properties": {
                        "repo": {"type": "string", "description": "The declared repository id to open."}
                    },
                    "required": ["repo"],
                    "additionalProperties": false
                })),
                constrained_sampling: None,
            },
        }
    }
}

#[async_trait]
impl AgentTool for RepoOpen {
    fn schema(&self) -> &Tool {
        &self.schema
    }

    fn label(&self) -> &str {
        "repo_open"
    }

    async fn execute(
        &self,
        _id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let args: RepoOpenArgs = serde_json::from_value(params).map_err(|e| AgentError::tool(format!("repo_open arguments do not match the schema: {e}")))?;
        let (store, task) = (self.store.clone(), self.task.clone());
        let value = tokio::task::spawn_blocking(move || open_repo(&store, &task, &args.repo))
            .await
            .map_err(|e| AgentError::tool(format!("repo_open did not finish: {e}")))?
            .map_err(|e| AgentError::tool(format!("{}: {}", e.code, e.message)))?;
        let text = serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
        Ok(AgentToolResult {
            content: vec![TextContentOrImage::text(text)],
            details: value,
            usage: None,
            added_tool_names: Vec::new(),
            terminate: false,
        })
    }
}

pub fn tool(store: Store, task: impl Into<String>) -> Arc<dyn AgentTool> {
    Arc::new(RepoOpen::new(store, task.into()))
}
