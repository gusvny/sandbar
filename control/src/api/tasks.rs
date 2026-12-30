use super::*;



#[derive(Deserialize)]
pub(super) struct PostTask {
    project: String,
    title: String,
    #[serde(default)]
    desc: String,
    #[serde(default)]
    spec_files: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    model_overrides: Value,
    #[serde(default)]
    workflow: Option<String>,
    #[serde(default)]
    repos: Vec<String>,
    #[serde(default)]
    jira: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct PostNote {
    #[serde(default)]
pub(super)     text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct NewTask {
    pub(crate) project: String,
    pub(crate) title: String,
    pub(crate) desc: String,
    pub(crate) spec_files: Vec<String>,
    pub(crate) tags: Vec<String>,
    pub(crate) model_overrides: Value,
    pub(crate) workflow: Option<String>,
    pub(crate) repos: Vec<String>,
    pub(crate) created_by: String,
    pub(crate) owner: Option<String>,
    pub(crate) jira: Option<String>,
}

pub(super) async fn post_task(State(s): State<Arc<ApiState>>, headers: HeaderMap, Json(b): Json<PostTask>) -> Response {
    let actor = actor_from_headers(&headers);
    let (created_by, owner) = if actor == "host" { ("host".to_owned(), None) } else { (actor.clone(), Some(actor)) };
    match create_task(&s, NewTask { jira: b.jira,
        project: b.project,
        title: b.title,
        desc: b.desc,
        spec_files: b.spec_files,
        tags: b.tags,
        model_overrides: b.model_overrides,
        workflow: b.workflow,
        repos: b.repos,
        created_by,
        owner,
    }).await {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => e.response(),
    }
}

pub(crate) async fn create_task(s: &Arc<ApiState>, n: NewTask) -> Result<Value, ApiFault> {
    let prepared = match s.store.blocking().run(move |store| prepare_task(store, n)).await {
        Ok(r) => r,
        Err(e) => return Err(ApiFault::new(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string())),
    };
    let PreparedTask { row: t, input, land_only } = prepared?;
    let wf_id = format!("task-{}", t.id);
    let started: Result<(), String> = if land_only {
        s.temporal.start_workflow(LandOnly::run, input, temporalio_client::WorkflowStartOptions::new(crate::types::QUEUE, wf_id.as_str()).build()).await.map(|_| ()).map_err(|e| e.to_string())
    } else {
        s.temporal.start_workflow(Quickdev::run, input, temporalio_client::WorkflowStartOptions::new(crate::types::QUEUE, wf_id.as_str()).build()).await.map(|_| ()).map_err(|e| e.to_string())
    };
    if let Err(e) = started {
        api_fail!(StatusCode::INTERNAL_SERVER_ERROR, "temporal", format!("task {} stored but the workflow could not be started: {e}", t.id));
    }
    if let Err(e) = s.store.blocking().set_workflow_id(&t.id, &wf_id).await {
        api_fail!(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string());
    }
    s.events.push(&t.id, "task", json!({"state": "pending", "workflow_id": wf_id}));
    Ok(task_view(&s, &t, Some("pending"), None, None, &mut Projects::default(), false).await.view)
}

pub(crate) struct PreparedTask {
    pub(crate) row: TaskRow,
    pub(crate) input: TaskInput,
    pub(crate) land_only: bool,
}

pub(crate) fn quickdev_key(loaded: &LoadedProject) -> Result<String, ApiFault> {
    let mut keys: Vec<String> = loaded.project.workflows.iter().filter(|(_, w)| w.definition == "builtin.quickdev").map(|(k, _)| k.clone()).collect();
    match keys.len() {
        1 => Ok(keys.remove(0)),
        0 => Err(ApiFault::new(StatusCode::CONFLICT, "no-quickdev-workflow", format!("project {:?} declares no quickdev workflow, so a red merge candidate has no task to be fixed by", loaded.name))),
        _ => Err(ApiFault::new(StatusCode::CONFLICT, "several-quickdev-workflows", format!("project {:?} declares several quickdev workflows ({}); a fix task cannot choose between them", loaded.name, keys.join(", ")))),
    }
}

pub(crate) fn prepare_task(store: &Store, n: NewTask) -> Result<PreparedTask, ApiFault> {
    let NewTask { project: project_id, title, desc, spec_files, tags, model_overrides, workflow, repos: requested_repos, created_by, owner, jira: requested_jira } = n;
    let jira = crate::pr_tracking::resolve_new_task_jira(requested_jira.as_deref(), &title, &desc).map_err(|e| ApiFault::new(StatusCode::BAD_REQUEST, "task-refused", e))?;
    if title.trim().is_empty() {
        api_fail!(StatusCode::BAD_REQUEST, "task-refused", "title is required");
    }
    let Some(p) = store.project(&project_id).ok().flatten() else {
        api_fail!(StatusCode::NOT_FOUND, "project-not-found", format!("project {:?} is not registered", project_id));
    };
    let loaded = match project::load_workspace(Path::new(&p.workspace)) {
        Ok(l) => l,
        Err(r) => api_fail!(StatusCode::BAD_REQUEST, "project-refused", r.to_string()),
    };
    if let Err(r) = project::admit(store, &loaded) {
        return Err(admit_fault(r));
    }
    if let Some(name) = owner.as_deref() {
        match store.bot_by_name(&loaded.name, name) {
            Ok(Some(bot)) if bot.kind == "bot" => {}
            Ok(_) => api_fail!(StatusCode::FORBIDDEN, "unknown-bot", format!("bot {name:?} does not exist in project {:?}; a person's task has no --as", loaded.name)),
            Err(e) => api_fail!(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
        }
    }
    let roles = task_roles(&loaded, &model_overrides)?;
    let ws = PathBuf::from(&loaded.workspace);
    let (wf_key, wf_def) = choose_workflow(&loaded, workflow.as_deref())?;
    if let Some(r) = creation_refusal(&loaded, &wf_key, &wf_def, owner.as_deref(), &desc) {
        return Err(r);
    }
    let land_only = wf_def.definition == "builtin.land-only";
    let mut specs = Vec::new();
    for f in &spec_files {
        let rel = match project::relative_under_workspace(&ws, f) {
            Ok(r) => r,
            Err(r) => api_fail!(StatusCode::BAD_REQUEST, "task-refused", r.to_string()),
        };
        if !ws.join(&rel).is_file() {
            api_fail!(StatusCode::BAD_REQUEST, "task-refused", format!("spec file {f:?} does not exist under the workspace {}", ws.display()));
        }
        specs.push(f.clone());
    }
    let selected = select_repositories(&loaded, &requested_repos)?;
    let mut bases = crate::repo_open::opening_bases(&loaded, &ws, owner.as_deref()).map_err(|e| ApiFault::new(StatusCode::BAD_REQUEST, "task-refused", e.to_string()))?;
    let owner_delivery_mode = owner.as_deref().map(|o| crate::pr_tracking::bot_pr_delivery_mode(store, &loaded.name, o)).unwrap_or_default();
    let pr_delivery = !land_only && owner_delivery_mode == "task-pr";
    let runs_root = ws.join(".sandbar/runs");
    let mut repos = Vec::new();
    let mut task_id = String::new();
    let mut row: Option<TaskRow> = None;
    for _ in 0..8 {
        task_id = crate::ids::new_task_id();
        let made = if land_only { main_checkouts(&loaded, &ws, &selected, owner.as_deref(), &bases) } else { create_worktrees_inner(&loaded, &ws, &runs_root, &task_id, owner.as_deref(), &selected, Some(&bases), pr_delivery) };
        match made {
            Ok((r, _)) => {
                repos = r;
                break;
            }
            Err(e) => api_fail!(StatusCode::BAD_REQUEST, "task-refused", e.to_string()),
        }
    }
    if task_id.is_empty() {
        api_fail!(StatusCode::INTERNAL_SERVER_ERROR, "task-refused", "could not draw a task id");
    }
    if pr_delivery {
        let mut map = serde_json::Map::new();
        for r in &repos {
            let base_branch = loaded.project.repositories.iter().find(|p| p.id == r.id).map(|p| p.branch.clone()).unwrap_or_else(|| "main".to_owned());
            map.insert(r.id.clone(), json!({ "branch": r.branch, "base_commit": r.base_commit, "base_branch": base_branch }));
        }
        bases = Value::Object(map);
    }
    for _ in 0..8 {
        let worktrees: Vec<Value> = repos.iter().map(|r| json!({"repo": r.id, "branch": r.branch, "base_commit": r.base_commit, "commit": null, "merge_request": null})).collect();
        let t = TaskRow {
            id: task_id.clone(),
            project: loaded.name.clone(),
            created_by: created_by.clone(),
            created_at: crate::store::now(),
            tags: json!(tags.clone()),
            title: title.clone(),
            desc: desc.clone(),
            spec_files: json!(specs),
            model_overrides: model_overrides.clone(),
            workflow: wf_key.clone(),
            workflow_id: None,
            owner: owner.clone(),
            worktrees: json!(worktrees),
            rounds: 0,
            close_state: None,
            modified_at: crate::store::now(), interrupts: 0, bases: bases.clone(),
        };
        match store.insert_task(&t) {
            Ok(()) => {
                row = Some(t);
                break;
            }
            Err(e) => {
                let msg = e.to_string();
                if msg.contains("UNIQUE") {
                    task_id = crate::ids::new_task_id();
                    let _ = std::fs::remove_dir_all(runs_root.join(&task_id));
                    continue;
                }
                let _ = std::fs::remove_dir_all(runs_root.join(&task_id));
                api_fail!(StatusCode::INTERNAL_SERVER_ERROR, "store", msg);
            }
        }
    }
    let Some(t) = row else { api_fail!(StatusCode::INTERNAL_SERVER_ERROR, "store", "could not insert the task") };
    store.set_task_jira(&task_id, jira.as_deref()).map_err(|e| ApiFault::new(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()))?;
    let run_dir = runs_root.join(&task_id).join("run");
    let _ = std::fs::create_dir_all(&run_dir);
    let history = history_location(&loaded, &run_dir);
    let input = task_input(&loaded, &task_id, title, desc, specs, repos, roles, &wf_def, history, &run_dir);
    Ok(PreparedTask { row: t, input, land_only })
}

fn task_input(loaded: &LoadedProject, task_id: &str, title: String, desc: String, specs: Vec<String>, repos: Vec<crate::types::RepoTarget>, roles: TaskRoles, wf_def: &project::WorkflowDef, history: Value, run_dir: &Path) -> TaskInput {
    let home = repos.first().map(|r| r.id.clone()).unwrap_or_default();
    TaskInput {
        task: task_id.to_owned(),
        project: loaded.name.clone(),
        workspace: loaded.workspace.clone(),
        title,
        desc,
        spec_files: specs,
        repos,
        base_branches: loaded.project.repositories.iter().map(|r| (r.id.clone(), r.branch.clone())).collect(),
        merge_sources: std::collections::BTreeMap::new(),
        merge_commits: std::collections::BTreeMap::new(),
        verifications: loaded.project.verifications.iter().map(|v| (v.id.clone(), v.repo.clone().unwrap_or_else(|| home.clone()), v.run.clone().unwrap_or_default())).collect(),
        verification_tools: loaded.project.verifications.iter().filter_map(|v| v.tool.clone().map(|t| (v.id.clone(), t))).collect(),
        verification_timeouts: loaded.project.verifications.iter().filter_map(|v| v.timeout.map(|t| (v.id.clone(), t))).collect(),
        verification_runtimes: loaded.project.verifications.iter().filter_map(|v| v.runtime.clone().map(|r| (v.id.clone(), r))).collect(),
        history,
        run_dir: run_dir.to_string_lossy().into_owned(),
        approve: wf_def.approve.clone(),
        role: roles.role,
        role_prompt: roles.role_prompt,
        model: roles.model,
        fallback: roles.fallback,
        thinking: roles.thinking,
        permission: roles.permission,
        reviewer: roles.reviewer,
        rework_limit: crate::types::rework_limit(wf_def),
        review_timeout: crate::types::review_timeout(wf_def),
        review_stall_s: crate::types::review_stall_s(wf_def),
        review_token_budget: crate::types::review_token_budget(wf_def),
        review_turn_budget: crate::types::review_turn_budget(wf_def),
        agent_timeout: crate::types::agent_timeout(wf_def),
        agent_stall_s: crate::types::agent_stall_s(wf_def),
        agent_token_budget: crate::types::agent_token_budget(wf_def),
        agent_turn_budget: crate::types::agent_turn_budget(wf_def),
        review_note: None,
        reattach: None,
    }
}

pub async fn reattach_input(c: &crate::activities::Ctx, t: &TaskRow, report: crate::types::AgentOut, approved: bool, line: String) -> anyhow::Result<TaskInput> {
    let p = c.store.blocking().project(&t.project).await?.with_context(|| format!("project {:?} is not registered", t.project))?;
    let loaded = project::load_workspace(Path::new(&p.workspace)).map_err(|r| anyhow::anyhow!("{r}"))?;
    let wf_def = loaded.project.workflows.get(&t.workflow).with_context(|| format!("the project file no longer defines workflow {:?}", t.workflow))?;
    anyhow::ensure!(wf_def.definition == "builtin.quickdev", "workflow {:?} is defined as {:?}, which cannot take a task back", t.workflow, wf_def.definition);
    let roles = task_roles(&loaded, &t.model_overrides).map_err(|e| anyhow::anyhow!("{}", e.message))?;
    let runs = PathBuf::from(&loaded.workspace).join(".sandbar/runs").join(&t.id);
    let mut repos: Vec<crate::types::RepoTarget> = Vec::new();
    for w in t.worktrees.as_array().map(Vec::as_slice).unwrap_or_default() {
        let (Some(id), Some(branch), Some(base)) = (w.get("repo").and_then(Value::as_str), w.get("branch").and_then(Value::as_str), w.get("base_commit").and_then(Value::as_str)) else { continue };
        let mode = loaded.project.repositories.iter().find(|r| r.id == id).map(|r| r.mode.clone()).unwrap_or_default();
        let worktree = crate::types::task_worktree_dir(&runs, &t.id, id);
        repos.push(crate::types::RepoTarget { id: id.to_owned(), branch: branch.to_owned(), mode, base_commit: base.to_owned(), worktree: worktree.to_string_lossy().into_owned() });
    }
    anyhow::ensure!(!repos.is_empty(), "task {} records no worktree", t.id);
    let run_dir = runs.join("run");
    let _ = std::fs::create_dir_all(&run_dir);
    let history = history_location(&loaded, &run_dir);
    let specs = t.spec_files.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect::<Vec<_>>()).unwrap_or_default();
    let mut input = task_input(&loaded, &t.id, t.title.clone(), t.desc.clone(), specs, repos, roles, wf_def, history, &run_dir);
    input.reattach = Some(crate::types::Reattach { report, approved, line });
    Ok(input)
}

pub(super) fn creation_refusal(loaded: &LoadedProject, wf_key: &str, wf_def: &project::WorkflowDef, owner: Option<&str>, desc: &str) -> Option<ApiFault> {
    if wf_def.definition == "builtin.merge" {
        return Some(ApiFault::new(
            StatusCode::BAD_REQUEST,
            "task-refused",
            format!("workflow {wf_key:?} is a merge ticket: its candidate is a bot's branch and its landing fast-forwards the project branch to it, not the checkouts' changes, so it is opened with `sandbar merge new --project {} --owner <bot>`, never as an ordinary task", loaded.name),
        ));
    }
    if wf_def.definition == "builtin.land-only" {
        if let Some(bot) = owner {
            let onto_the_declared_branch = loaded.project.repositories.iter().filter(|r| land_only_branch(Some(bot), &r.branch) == r.branch).map(|r| r.id.as_str()).collect::<Vec<_>>().join(", ");
            if !onto_the_declared_branch.is_empty() {
                return Some(ApiFault::new(
                    StatusCode::FORBIDDEN,
                    "bot-lands-on-its-branch",
                    format!("workflow {wf_key:?} writes the project's declared branch in {onto_the_declared_branch}; bot {bot}'s task lands on bot/{bot}"),
                ));
            }
        }
    }
    empty_desc_refusal(&wf_def.definition, desc)
}

#[derive(Debug, Clone)]
#[cfg_attr(test, derive(serde::Serialize))]
pub(super) struct TaskRoles {
    role: String,
pub(super)     role_prompt: String,
pub(super)     model: String,
    fallback: Vec<String>,
    thinking: String,
pub(super)     permission: String,
    reviewer: Option<crate::types::ReviewerRole>,
}

pub(super) fn task_roles(loaded: &LoadedProject, model_overrides: &Value) -> Result<TaskRoles, ApiFault> {
    let role = match crate::roles::resolve_role(loaded, crate::roles::TASK_ROLE) {
        Ok(r) => r,
        Err(m) => api_fail!(StatusCode::BAD_REQUEST, "task-refused", m),
    };
    let model = crate::roles::model_override(model_overrides, &role.id).or_else(|| role.model.clone()).unwrap_or_default();
    if model.trim().is_empty() {
        api_fail!(StatusCode::BAD_REQUEST, "task-refused", format!("role {:?} has no model", role.id));
    }
    let reviewer = if loaded.project.roles.as_object().is_some_and(|o| o.contains_key("reviewer")) {
        match crate::roles::resolve_role(loaded, "reviewer") {
            Ok(r) => Some(crate::types::ReviewerRole {
                id: r.id,
                prompt: r.prompt.unwrap_or_default(),
                model: r.model.unwrap_or_default(),
                fallback: r.fallback,
                thinking: r.thinking.unwrap_or_else(|| sandbar_agent::model::DEFAULT_THINKING.to_owned()),
                permission: r.permission.unwrap_or_else(|| "read-only".into()),
                agent: r.agent.unwrap_or_default(),
            }),
            Err(m) => api_fail!(StatusCode::BAD_REQUEST, "task-refused", m),
        }
    } else {
        None
    };
    Ok(TaskRoles {
        role: role.id,
        role_prompt: role.prompt.unwrap_or_default(),
        model,
        fallback: role.fallback,
        thinking: role.thinking.unwrap_or_else(|| sandbar_agent::model::DEFAULT_THINKING.to_owned()),
        permission: role.permission.unwrap_or_else(|| "workspace-write".into()),
        reviewer,
    })
}

pub(super) fn empty_desc_refusal(definition: &str, desc: &str) -> Option<ApiFault> {
    (definition == "builtin.quickdev" && desc.trim().is_empty())
        .then(|| ApiFault::new(StatusCode::BAD_REQUEST, "task-refused", "description must not be empty for workflow quickdev"))
}

pub(super) fn choose_workflow(loaded: &LoadedProject, asked: Option<&str>) -> Result<(String, project::WorkflowDef), ApiFault> {
    let workflows = &loaded.project.workflows;
    let unknown = |k: &str, w: &project::WorkflowDef| ApiFault::new(StatusCode::BAD_REQUEST, "task-refused", format!("workflow {k:?} is defined as {:?}, which this control plane ({}) does not know; it needs a newer release", w.definition, crate::version()));
    let key = match (asked, workflows.len()) {
        (Some(k), _) => match workflows.get(k) {
            Some(w) if w.disabled => return Err(unknown(k, w)),
            Some(w) if !project::known_workflow(&w.definition) => {
                api_fail!(StatusCode::BAD_REQUEST, "task-refused", format!("workflow {k:?} is defined as {:?}; the built-in workflows are {}", w.definition, project::BUILTIN_WORKFLOWS.join(", ")))
            }
            Some(_) => k.to_owned(),
            None => api_fail!(StatusCode::BAD_REQUEST, "task-refused", format!("workflow {k:?} is not defined in the project file")),
        },
        (None, 1) => {
            let (k, w) = workflows.iter().next().unwrap();
            if w.disabled {
                return Err(ApiFault::new(StatusCode::BAD_REQUEST, "task-refused", format!("the project's only workflow {k:?} is defined as {:?}, which this control plane ({}) does not know; it needs a newer release", w.definition, crate::version())));
            }
            k.clone()
        }
        (None, 0) => api_fail!(StatusCode::BAD_REQUEST, "task-refused", "the project defines no workflow; name one in the request"),
        (None, _) => api_fail!(StatusCode::BAD_REQUEST, "task-refused", "the project defines several workflows; name one in the request"),
    };
    Ok((key.clone(), workflows[&key].clone()))
}

pub(crate) fn history_location(loaded: &LoadedProject, run_dir: &Path) -> Value {
    let ws = Path::new(&loaded.workspace);
    match &loaded.project.history_as_knowledge {
        Some(h) => {
            let repo = loaded.history_repo();
            let repo_dir = ws.join(&repo);
            json!({"kind": "knowledge", "repo": repo, "repo_dir": repo_dir.to_string_lossy(), "sub_dir": repo_dir.join(&h.path).to_string_lossy(), "run_dir": run_dir.to_string_lossy()})
        }
        None => json!({"kind": "local", "dir": ws.join(".sandbar/history").to_string_lossy(), "run_dir": run_dir.to_string_lossy()}),
    }
}

pub async fn history_for_task(c: &crate::activities::Ctx, t: &TaskRow) -> anyhow::Result<(Value, bool)> {
    let p = c.store.blocking().project(&t.project).await?.with_context(|| format!("project {:?} is not registered", t.project))?;
    let loaded = project::load_workspace(Path::new(&p.workspace)).map_err(|r| anyhow::anyhow!("{r}"))?;
    let ws = PathBuf::from(&loaded.workspace);
    let run_dir = ws.join(".sandbar/runs").join(&t.id).join("run");
    let no_checks = loaded.project.workflows.get(&t.workflow).is_some_and(|w| w.definition == "builtin.land-only");
    Ok((history_location(&loaded, &run_dir), no_checks))
}

pub(crate) fn select_repositories(loaded: &LoadedProject, asked: &[String]) -> Result<Vec<project::Repository>, ApiFault> {
    let declared: Vec<&str> = loaded.project.repositories.iter().map(|r| r.id.as_str()).collect();
    let Some(home) = declared.first().copied() else {
        api_fail!(StatusCode::BAD_REQUEST, "project-file-repositories", format!("project {:?} declares no repository", loaded.name));
    };
    let mut wanted: std::collections::BTreeSet<&str> = asked.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
    if let Some(unknown) = wanted.iter().find(|id| !declared.contains(id)) {
        api_fail!(StatusCode::BAD_REQUEST, "repo-not-in-project", format!("repository {unknown:?} is not declared in the project file; the project's repositories are {}", declared.join(", ")));
    }
    wanted.insert(home);
    Ok(loaded.project.repositories.iter().filter(|r| wanted.contains(r.id.as_str())).cloned().collect())
}

fn land_only_branch(owner: Option<&str>, declared: &str) -> String {
    owner.map(crate::types::bot_branch).unwrap_or_else(|| declared.to_owned())
}

fn main_checkouts(_loaded: &LoadedProject, ws: &Path, repositories: &[project::Repository], owner: Option<&str>, bases: &Value) -> anyhow::Result<(Vec<crate::types::RepoTarget>, BTreeMap<String, String>)> {
    let mut out = Vec::new();
    let mut commits = BTreeMap::new();
    for r in repositories {
        let dir = ws.join(&r.id);
        let head = project::git(&dir, &["rev-parse", "--verify", "HEAD"]).with_context(|| format!("repository {:?} at {} has no commits", r.id, dir.display()))?;
        let branch = land_only_branch(owner, &r.branch);
        let base = match owner {
            Some(_) => bases.get(&r.id).and_then(crate::repo_open::recorded_base_of).filter(|(target, _)| *target == branch).map(|(_, tip)| tip).unwrap_or_else(|| head.clone()),
            None => head.clone(),
        };
        out.push(crate::types::RepoTarget { id: r.id.clone(), branch, mode: r.mode.clone(), base_commit: base.clone(), worktree: dir.to_string_lossy().into_owned() });
        commits.insert(r.id.clone(), base);
    }
    Ok((out, commits))
}

#[cfg(test)]
pub(super) fn create_worktrees(_loaded: &LoadedProject, ws: &Path, runs_root: &Path, task_id: &str, owner: Option<&str>, repositories: &[project::Repository], bases: Option<&Value>) -> anyhow::Result<(Vec<crate::types::RepoTarget>, BTreeMap<String, String>)> {
    create_worktrees_inner(_loaded, ws, runs_root, task_id, owner, repositories, bases, false)
}

pub(super) fn create_worktrees_inner(_loaded: &LoadedProject, ws: &Path, runs_root: &Path, task_id: &str, owner: Option<&str>, repositories: &[project::Repository], bases: Option<&Value>, pr_delivery: bool) -> anyhow::Result<(Vec<crate::types::RepoTarget>, BTreeMap<String, String>)> {
    let mut out: Vec<crate::types::RepoTarget> = Vec::new();
    let mut commits = BTreeMap::new();
    for r in repositories {
        let repo_dir = ws.join(&r.id);
        let (target, tip) = if pr_delivery {
            let base_branch = r.branch.clone();
            project::git(&repo_dir, &["fetch", "origin", &base_branch]).with_context(|| format!("repository {:?}: git fetch origin {base_branch} failed", r.id))?;
            let origin_ref = format!("origin/{base_branch}");
            let tip = project::git(&repo_dir, &["rev-parse", "--verify", &origin_ref]).or_else(|_| project::git(&repo_dir, &["rev-parse", "--verify", &base_branch])).with_context(|| format!("repository {:?}: cannot resolve origin/{base_branch}", r.id))?;
            (format!("task/{task_id}"), tip)
        } else { match bases.and_then(|b| b.get(&r.id)).and_then(crate::repo_open::recorded_base_of) {
            Some(recorded) => recorded,
            None => {
                let target = owner.map(crate::types::bot_branch).unwrap_or_else(|| r.branch.clone());
                let target_tip = project::git(&repo_dir, &["rev-parse", "--verify", &format!("refs/heads/{target}")]).ok();
                let tip = match target_tip {
                    Some(t) => t,
                    None => project::git(&repo_dir, &["rev-parse", "--verify", &format!("refs/heads/{}", r.branch)])
                        .with_context(|| format!("repository {:?}: branch {:?} does not exist", r.id, r.branch))?,
                };
                (target, tip)
            }
        } };
        let wt = crate::types::task_worktree_dir(&runs_root.join(task_id), task_id, &r.id);
        let created = if pr_delivery { crate::worktrees::create_branch(&repo_dir, &wt, &target, &tip) } else { crate::worktrees::create(&repo_dir, &wt, &tip) };
        if let Err(e) = created {
            for made in &out {
                let made_repo = ws.join(&made.id);
                let _ = crate::worktrees::remove(&made_repo, Path::new(&made.worktree));
            }
            let _ = std::fs::remove_dir(runs_root.join(task_id));
            return Err(e).with_context(|| format!("repository {:?}", r.id));
        }
        out.push(crate::types::RepoTarget { id: r.id.clone(), branch: target, mode: r.mode.clone(), base_commit: tip.clone(), worktree: wt.to_string_lossy().into_owned() });
        commits.insert(r.id.clone(), tip);
    }
    Ok((out, commits))
}

#[derive(Deserialize)]
pub(super) struct ListQuery {
    #[serde(default)]
pub(super)     project: Option<String>,
    #[serde(default)]
pub(super)     state: Option<String>,
    #[serde(default)]
pub(super)     tags: Option<String>,
    #[serde(default)]
pub(super)     limit: Option<usize>,
}

pub(super) async fn list_tasks(State(s): State<Arc<ApiState>>, Query(q): Query<ListQuery>) -> Response {
    let tags: Vec<String> = q.tags.as_deref().map(|t| t.split(',').map(str::trim).filter(|x| !x.is_empty()).map(str::to_owned).collect()).unwrap_or_default();
    let rows = match s.store.blocking().tasks(q.project.as_deref(), if tags.is_empty() { None } else { Some(&tags) }, q.limit.unwrap_or(100)).await {
        Ok(r) => r,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    };
    let ids: Vec<String> = rows.iter().map(|t| t.id.clone()).collect();
    let mut acts_by_task = match s.store.blocking().activities_of_tasks(&ids).await {
        Ok(m) => m,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    };
    let mut filtered = Vec::new();
    for t in rows {
        let acts = acts_by_task.remove(&t.id).unwrap_or_default();
        let (state, wf) = derive_state_acts(&s, &t, Some(&acts)).await;
        if let Some(want) = &q.state {
            if want != &state {
                continue;
            }
        }
        filtered.push((t, state, wf, acts));
    }
    let task_ids: Vec<String> = filtered.iter().map(|(t, _, _, _)| t.id.clone()).collect();
    let prs_rows = s.store.blocking().run(move |store| store.pr_tracks_for_tasks(&task_ids)).await.ok().and_then(|r| r.ok()).unwrap_or_default();
    let mut out = Vec::new();
    let mut projects = Projects::default();
    for (t, state, wf, acts) in filtered {
        let preloaded = Some(prs_rows.get(&t.id).map(|rows| crate::pr_tracking::prs_rows_json(rows)).unwrap_or_else(|| json!([])));
        out.push(task_view_acts_with_prs(&s, &t, Some(&state), None, wf.as_ref(), &mut projects, false, acts, preloaded).await.view);
    }
    Json(json!(out)).into_response()
}
