use super::*;



#[derive(Deserialize)]
pub(super) struct PostMerge {
    project: String,
    owner: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    jira: Option<String>,
}

pub(super) fn merge_branches(t: &TaskRow) -> (Option<String>, Option<String>) {
    let entries = t.worktrees.as_array().cloned().unwrap_or_default();
    let mut sources: Vec<String> = entries.iter().filter_map(|w| w.get("merge_source").and_then(Value::as_str).map(str::to_owned)).collect();
    let mut targets: Vec<String> = entries.iter().filter_map(|w| w.get("branch").and_then(Value::as_str).map(str::to_owned)).collect();
    sources.sort();
    sources.dedup();
    targets.sort();
    targets.dedup();
    (sources.first().cloned(), targets.first().cloned())
}

#[derive(Debug, Default)]
pub(crate) struct MergeLoad {
    pub commits: Vec<String>,
    pub distance: Vec<Value>,
}

pub(crate) fn merge_load(store: &Store, t: &TaskRow) -> MergeLoad {
    let Some(p) = store.project(&t.project).ok().flatten() else { return MergeLoad::default() };
    let Ok(loaded) = project::load_workspace(Path::new(&p.workspace)) else { return MergeLoad::default() };
    merge_load_at(Path::new(&loaded.workspace), t)
}

pub(crate) fn merge_load_at(ws: &Path, t: &TaskRow) -> MergeLoad {
    let worktrees = t.worktrees.as_array().cloned().unwrap_or_default();
    let multi = worktrees.len() > 1;
    let counts = |text: &str| -> Option<(u64, u64)> {
        let mut n = text.split_whitespace().map(|w| w.parse::<u64>().ok());
        Some((n.next()??, n.next()??))
    };
    let mut out = MergeLoad::default();
    for w in worktrees {
        let (Some(repo), Some(source), Some(target)) = (w.get("repo").and_then(Value::as_str), w.get("merge_source").and_then(Value::as_str), w.get("branch").and_then(Value::as_str)) else { continue };
        let dir = ws.join(repo);
        let log = ["log", "--oneline", &format!("{target}..{source}")];
        if let Ok(text) = crate::git_reads::refs_text(&dir, &log, || project::git(&dir, &log)) {
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                out.commits.push(if multi { format!("{repo}: {line}") } else { line.to_owned() });
            }
        }
        let count = ["rev-list", "--left-right", "--count", &format!("{target}...{source}")];
        if let Some((behind, ahead)) = crate::git_reads::refs_text(&dir, &count, || project::git(&dir, &count)).ok().and_then(|text| counts(&text)) {
            out.distance.push(json!({"repo": repo, "target": target, "source": source, "ahead": ahead, "behind": behind}));
        }
    }
    out
}

fn fix_tasks_opened(store: &Store, ticket: &str) -> Vec<(TaskRow, Value, Option<String>)> {
    let mut out: Vec<(TaskRow, Value, Option<String>)> = Vec::new();
    for row in store.activities_of(ticket).unwrap_or_default().into_iter().filter(|r| r.kind == "fix") {
        let Some(result) = row.result.as_ref().filter(|r| r.get("task").and_then(Value::as_str).is_some()) else { continue };
        let Some(fix) = result.get("task").and_then(Value::as_str).and_then(|id| store.task(id).ok().flatten()) else { continue };
        let opened_by = result.get("owner").and_then(Value::as_str).map(str::trim).filter(|o| !o.is_empty()).map(str::to_owned);
        out.push((fix, result.get("reds").cloned().unwrap_or_else(|| json!([])), opened_by));
    }
    out
}

fn fix_task_view(fix: &TaskRow, state: &str, acts: &[crate::store::ActivityRow], reds: Value, opened_by: Option<&str>) -> Value {
    json!({
        "task": fix.id, "title": fix.title, "state": state, "owner": fix.owner, "close_state": fix.close_state,
        "waiting_for": waiting_for(acts, None).map(WaitKind::as_str), "reason": task_reason(acts),
        "reds": reds, "opened_by": opened_by,
    })
}

async fn merge_fix_tasks(s: &Arc<ApiState>, t: &TaskRow) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let (fix_store, ticket) = (s.store.clone(), t.id.clone());
    for (fix, reds, opened_by) in fix_store.blocking().run(move |store| fix_tasks_opened(store, &ticket)).await.unwrap_or_default() {
        let (state, _) = derive_state(s, &fix).await;
        let acts = s.store.blocking().activities_of(&fix.id).await.unwrap_or_default();
        out.push(fix_task_view(&fix, &state, &acts, reds, opened_by.as_deref().or(t.owner.as_deref())));
    }
    out
}

pub(super) fn landing_reds(store: &Store, t: &TaskRow) -> Vec<Value> {
    let Some(p) = store.project(&t.project).ok().flatten() else { return Vec::new() };
    let Ok(loaded) = project::load_workspace(Path::new(&p.workspace)) else { return Vec::new() };
    let ws = PathBuf::from(&loaded.workspace);
    let mut brought: BTreeMap<(String, String), ()> = BTreeMap::new();
    for w in t.worktrees.as_array().cloned().unwrap_or_default() {
        let (Some(repo), Some(source), Some(target)) = (w.get("repo").and_then(Value::as_str), w.get("merge_source").and_then(Value::as_str), w.get("branch").and_then(Value::as_str)) else { continue };
        let dir = ws.join(repo);
        if let Ok(text) = project::git(&dir, &["log", "--format=%H", &format!("{target}..{source}")]) {
            for sha in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
                brought.insert((repo.to_owned(), sha.to_owned()), ());
            }
        }
    }
    if brought.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for task in store.tasks(Some(&t.project), None, 1000).unwrap_or_default() {
        let landed: Vec<(String, String)> = task.worktrees.as_array().map(|a| a.iter().filter_map(|w| Some((w.get("repo")?.as_str()?.to_owned(), w.get("commit")?.as_str()?.to_owned()))).collect()).unwrap_or_default();
        let Some((repo, commit)) = landed.into_iter().find(|(repo, commit)| brought.contains_key(&(repo.clone(), commit.clone()))) else { continue };
        for row in store.activities_of(&task.id).unwrap_or_default().into_iter().filter(|r| r.kind == "land" && r.status.as_deref() == Some("red")) {
            let Some(result) = row.result.as_ref().filter(|r| r.get("commit").and_then(Value::as_str) == Some(commit.as_str())) else { continue };
            out.push(json!({"task": task.id, "title": task.title, "repo": repo, "commit": commit, "branch": result.get("branch"), "reds": result.get("reds").cloned().unwrap_or_else(|| json!([])), "reason": row.reason}));
        }
    }
    out
}

pub(crate) fn merge_owner_line(owner: Option<&str>) -> String {
    match owner.map(str::trim).filter(|o| !o.is_empty()) {
        Some(bot) => format!("owner {bot} (approve: a person)"),
        None => "owner a person (approve: a person)".to_owned(),
    }
}

pub(super) async fn merge_view(s: &Arc<ApiState>, t: &TaskRow) -> Value {
    let (state, wf) = derive_state(s, t).await;
    let mut v = task_view(s, t, Some(&state), None, wf.as_ref(), &mut Projects::default(), true).await.view;
    let (source, target) = merge_branches(t);
    v["branch"] = json!(source);
    v["target"] = json!(target);
    let (load_store, load_task) = (s.store.clone(), t.clone());
    let load = load_store.blocking().run(move |store| merge_load(store, &load_task)).await.unwrap_or_default();
    v["commits"] = json!(load.commits);
    v["distance"] = json!(load.distance);
    v["fix_tasks"] = json!(merge_fix_tasks(s, t).await);
    let (reds_store, reds_task) = (s.store.clone(), t.clone());
    v["landing_reds"] = json!(reds_store.blocking().run(move |store| landing_reds(store, &reds_task)).await.unwrap_or_default());
    v["owner_line"] = json!(merge_owner_line(t.owner.as_deref()));
    v["candidate"] = json!(merge_candidate(t));
    v
}

pub(crate) struct Candidate<'a> {
    pub repo: &'a str,
    pub source: &'a str,
    pub target: &'a str,
    pub commit: Option<&'a str>,
}

pub(crate) fn recorded_candidates(worktrees: &Value) -> Vec<Candidate<'_>> {
    worktrees
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|w| {
                    let (repo, source, target) = (w.get("repo").and_then(Value::as_str)?, w.get("merge_source").and_then(Value::as_str)?, w.get("branch").and_then(Value::as_str)?);
                    let commit = w.get("merge_source_commit").and_then(Value::as_str).map(str::trim).filter(|c| !c.is_empty());
                    Some(Candidate { repo, source, target, commit })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn merge_candidate(t: &TaskRow) -> Vec<Value> {
    recorded_candidates(&t.worktrees).into_iter().map(|c| json!({"repo": c.repo, "source": c.source, "target": c.target, "commit": c.commit})).collect()
}

pub(crate) fn merge_rule(source: &str) -> String {
    format!("Merge ticket for {source}: the ticket brings the branch up to date and pins that tip as its candidate, the project's verifications run on that commit (a red candidate is the bot's to fix), a person approves it and the project branch fast-forwards to it, never to a later tip; when the project's branch has moved by then, the ticket brings the candidate up to date again and verifies it before it lands, and refuses only where that rebase stops on a conflict; while the ticket is open, other landings on the branch wait for it. The bot never approves it.")
}

pub(crate) fn ticket_of_subject(subject: &str) -> Option<(&str, &str)> {
    let (id, text) = subject.strip_prefix("ticket ")?.split_once(':')?;
    let id = id.trim();
    crate::ids::is_valid_id(id).then(|| (id, text.trim()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CarriedTask {
    pub id: String,
    pub title: String,
}

pub(crate) fn carried_tasks(ws: &Path, store: &Store, worktrees: &Value) -> Result<Vec<CarriedTask>, String> {
    let mut out: Vec<CarriedTask> = Vec::new();
    for c in recorded_candidates(worktrees) {
        let Some(commit) = c.commit else { continue };
        let range = format!("{}..{commit}", c.target);
        let subjects = project::git(&ws.join(c.repo), &["log", "--reverse", "--format=%s", &range]).map_err(|e| format!("{}: {e}", c.repo))?;
        for subject in subjects.lines().map(str::trim).filter(|s| !s.is_empty()) {
            let Some((id, commit_subject)) = ticket_of_subject(subject) else { continue };
            if out.iter().any(|t| t.id == id) {
                continue;
            }
            let row = store.task(id).map_err(|e| format!("task {id}: {e}"))?;
            let title = row.as_ref().map(|r| r.title.trim()).filter(|t| !t.is_empty()).map(|t| t.replace('\n', " ")).unwrap_or_else(|| commit_subject.to_owned());
            out.push(CarriedTask { id: id.to_owned(), title });
        }
    }
    Ok(out)
}

pub(crate) fn inherit_merge_jira(store: &Store, ws: &Path, worktrees: &Value) -> Option<String> {
    let mut best: Option<(String, String, String)> = None;
    for c in carried_tasks(ws, store, worktrees).unwrap_or_default() {
        let Some(jira) = store.task_jira(&c.id).ok().flatten().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()) else { continue };
        let modified = store.task(&c.id).ok().flatten().map(|t| t.modified_at).unwrap_or_default();
        let key = (modified, c.id, jira);
        if best.as_ref().is_none_or(|cur| key.0 > cur.0 || (key.0 == cur.0 && key.1 > cur.1)) {
            best = Some(key);
        }
    }
    best.map(|(_, _, j)| j)
}

pub(crate) fn merge_description(tasks: Result<Vec<CarriedTask>, String>, worktrees: &Value) -> String {
    let recorded = recorded_candidates(worktrees);
    let mut out = String::from("Tasks the candidate carries:");
    match tasks {
        Ok(tasks) if tasks.is_empty() => out.push_str(" none — no commit between the project's branch and the candidate names a ticket.\n"),
        Ok(tasks) => {
            for t in &tasks {
                out.push_str(&format!("\n- {}: {}", t.id, t.title));
            }
            out.push('\n');
        }
        Err(why) => out.push_str(&format!(" not read ({why}).\n")),
    }
    out.push_str("\nCandidate commit per repository:\n");
    for c in &recorded {
        out.push_str(&format!("- {}: {} {} -> {}\n", c.repo, c.commit.unwrap_or("no commit recorded"), c.source, c.target));
    }
    let source = recorded.first().map(|c| c.source.trim()).filter(|s| !s.is_empty()).unwrap_or("");
    out.push('\n');
    out.push_str(&merge_rule(source));
    out
}

pub(crate) fn merge_description_of(store: &Store, project_id: &str, worktrees: &Value) -> String {
    let tasks = match store.project(project_id).ok().flatten() {
        Some(p) => match project::load_workspace(Path::new(&p.workspace)) {
            Ok(loaded) => carried_tasks(Path::new(&loaded.workspace), store, worktrees),
            Err(r) => Err(format!("the project's declaration is not read: {r}")),
        },
        None => Err(format!("project {project_id:?} is not registered")),
    };
    merge_description(tasks, worktrees)
}

pub(crate) fn merge_ticket_sources(t: &TaskRow) -> Vec<(String, String)> {
    t.worktrees.as_array().map(|a| a.iter().filter_map(|w| Some((w.get("repo").and_then(Value::as_str)?.to_owned(), w.get("merge_source").and_then(Value::as_str)?.trim().to_owned()))).filter(|(_, s)| !s.is_empty()).collect()).unwrap_or_default()
}

pub(crate) fn merge_tickets_open(store: &Store, project: &str) -> Vec<TaskRow> {
    store
        .tasks(Some(project), None, 1000)
        .unwrap_or_default()
        .into_iter()
        .filter(|t| t.close_state.is_none() && t.workflow == crate::types::MERGE_WORKFLOW_NAME)
        .collect()
}

pub(crate) fn merge_tickets_for_branch(store: &Store, project: &str, branch: &str) -> Vec<TaskRow> {
    merge_tickets_open(store, project).into_iter().filter(|t| merge_ticket_sources(t).iter().any(|(_, source)| source == branch)).collect()
}

pub(crate) fn merge_tickets_on(store: &Store, project: &str, repo: &str, branch: &str) -> Vec<TaskRow> {
    merge_tickets_open(store, project).into_iter().filter(|t| merge_ticket_sources(t).iter().any(|(r, source)| r == repo && source == branch)).collect()
}

pub(crate) fn fix_tasks_of(store: &Store, ticket: &str) -> Vec<String> {
    store
        .activities_of(ticket)
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.kind == "fix")
        .filter_map(|r| r.result.as_ref().and_then(|v| v.get("task")).and_then(Value::as_str).filter(|t| !t.trim().is_empty()).map(str::to_owned))
        .collect()
}

pub(crate) fn branch_is_ahead(dir: &Path, target: &str, source: &str) -> anyhow::Result<bool> {
    let count = crate::project::git_clean(dir, &["rev-list", "--count", &format!("{target}..{source}")])?;
    Ok(count.trim().parse::<u64>().unwrap_or(0) > 0)
}

pub(crate) fn open_merge_ticket_plan(store: &Store, loaded: &LoadedProject, bot: &str, branch: &str) -> Result<(), ApiFault> {
    if crate::pr_tracking::bot_pr_delivery_mode(store, &loaded.name, bot) == "task-pr" {
        return Err(ApiFault::new(
            StatusCode::CONFLICT,
            "merge-refused",
            format!("open_merge_ticket refused for bot {bot}: delivery_mode=task-pr opens GitHub pull requests from task/<id> branches instead of merging bot/<name>"),
        ));
    }
    let own = crate::types::bot_branch(bot);
    if branch.trim() != own {
        return Err(ApiFault::new(
            StatusCode::FORBIDDEN,
            "merge-ticket-not-your-branch",
            format!("open_merge_ticket refused for bot {bot}: branch {branch:?} is not its own ({own}); a bot opens a merge ticket for its own branch only"),
        ));
    }
    let ws = PathBuf::from(&loaded.workspace);
    let mut ahead = false;
    let mut found = false;
    for r in &loaded.project.repositories {
        let dir = ws.join(&r.id);
        if crate::activities::rebase::branch_exists(&dir, &own).unwrap_or(false) {
            found = true;
            if branch_is_ahead(&dir, &r.branch, &own).unwrap_or(false) {
                ahead = true;
            }
        }
    }
    if found && !ahead {
        return Err(ApiFault::new(
            StatusCode::CONFLICT,
            "merge-nothing-ahead",
            format!("open_merge_ticket refused for bot {bot}: {own} has nothing the project's branch lacks; there is nothing to merge"),
        ));
    }
    if let Some(t) = merge_tickets_for_branch(store, &loaded.name, &own).into_iter().next() {
        return Err(ApiFault::new(StatusCode::CONFLICT, "merge-ticket-open", format!("open_merge_ticket refused for bot {bot}: merge ticket {} is already open for {own}; a person decides that one", t.id)));
    }
    Ok(())
}

pub(super) async fn post_merge(State(s): State<Arc<ApiState>>, headers: HeaderMap, Json(b): Json<PostMerge>) -> Response {
    let actor = actor_from_headers(&headers);
    match open_merge(&s, &b.project, &b.owner, b.title.as_deref(), &actor, b.jira.as_deref()).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.response(),
    }
}

pub(crate) fn merge_candidates(loaded: &LoadedProject, ws: &Path, source: &str) -> Result<Vec<(crate::project::Repository, String, String)>, ApiFault> {
    let mut candidates: Vec<(crate::project::Repository, String, String)> = Vec::new();
    for r in &loaded.project.repositories {
        let dir = ws.join(&r.id);
        let Ok(src) = project::git(&dir, &["rev-parse", "--verify", &format!("refs/heads/{source}")]) else { continue };
        let Ok(target_tip) = project::git(&dir, &["rev-parse", "--verify", &format!("refs/heads/{}", r.branch)]) else {
            api_fail!(StatusCode::CONFLICT, "merge-refused", format!("repository {:?} has no branch {:?}", r.id, r.branch));
        };
        candidates.push((r.clone(), src, target_tip));
    }
    Ok(candidates)
}

pub(crate) async fn open_merge(s: &Arc<ApiState>, project: &str, owner: &str, title: Option<&str>, actor: &str, jira: Option<&str>) -> Result<Value, ApiFault> {
    let owner = owner.trim().to_owned();
    if crate::pr_tracking::bot_pr_delivery_mode(&s.store, project, &owner) == "task-pr" {
        api_fail!(StatusCode::CONFLICT, "merge-refused", format!("open_merge_ticket refused for bot {owner}: delivery_mode=task-pr opens GitHub pull requests from task/<id> branches instead of merging bot/<name>"));
    }
    let explicit_jira = crate::pr_tracking::validate_jira(jira.unwrap_or("")).map_err(|e| ApiFault::new(StatusCode::BAD_REQUEST, "task-refused", e))?;
    let Some(p) = s.store.blocking().project(project).await.ok().flatten() else {
        api_fail!(StatusCode::NOT_FOUND, "project-not-found", format!("project {project:?} is not registered"));
    };
    let loaded = match project::load_workspace(Path::new(&p.workspace)) {
        Ok(l) => l,
        Err(r) => api_fail!(StatusCode::BAD_REQUEST, "project-refused", r.to_string()),
    };
    if let Err(f) = admitted(&s, &loaded).await {
        return Err(f);
    }
    let bot = match s.store.blocking().bot_by_name(&loaded.name, &owner).await {
        Ok(Some(b)) => b,
        Ok(None) => api_fail!(StatusCode::NOT_FOUND, "bot-not-found", format!("bot {owner:?} does not exist in project {:?}", loaded.name)),
        Err(e) => api_fail!(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    };
    let role = crate::roles::resolve_role(&loaded, &bot.role).ok();
    let model = [bot.model.as_str(), role.as_ref().and_then(|r| r.model.as_deref()).unwrap_or("")].into_iter().map(str::trim).find(|m| !m.is_empty()).unwrap_or("").to_owned();
    if model.is_empty() {
        api_fail!(StatusCode::BAD_REQUEST, "task-refused", format!("bot {owner:?} has no model, so the round that resolves a conflicting rebase could not run"));
    }
    let thinking = if bot.thinking.trim().is_empty() { role.as_ref().and_then(|r| r.thinking.clone()).unwrap_or_else(|| sandbar_agent::model::DEFAULT_THINKING.to_owned()) } else { bot.thinking.clone() };
    let permission = if bot.permission.trim().is_empty() { role.as_ref().and_then(|r| r.permission.clone()).unwrap_or_else(|| "workspace-write".into()) } else { bot.permission.clone() };
    let source = crate::types::bot_branch(&owner);
    let ws = PathBuf::from(&loaded.workspace);
    let runs_root = ws.join(".sandbar/runs");
    let bases = crate::repo_open::opening_bases(&loaded, &ws, None).map_err(|e| ApiFault::new(StatusCode::BAD_REQUEST, "task-refused", e.to_string()))?;
    let candidates = merge_candidates(&loaded, &ws, &source)?;
    if candidates.is_empty() {
        api_fail!(StatusCode::BAD_REQUEST, "no-bot-branch", format!("bot {owner:?} has no branch {source} in any repository of project {:?}", loaded.name));
    }
    let mut task_id = String::new();
    let mut worktrees: Vec<Value> = Vec::new();
    let mut repos: Vec<crate::types::RepoTarget> = Vec::new();
    let mut merge_sources = BTreeMap::new();
    let mut merge_commits = BTreeMap::new();
    for _ in 0..8 {
        task_id = crate::ids::new_task_id();
        worktrees.clear();
        repos.clear();
        merge_sources.clear();
        merge_commits.clear();
        let mut ok = true;
        for (r, src, target_tip) in &candidates {
            let repo_dir = ws.join(&r.id);
            let wt = crate::types::task_worktree_dir(&runs_root.join(&task_id), &task_id, &r.id);
            if let Err(e) = crate::worktrees::create(&repo_dir, &wt, src) {
                ok = false;
                let _ = std::fs::remove_dir(runs_root.join(&task_id));
                if e.to_string().contains("already exists") {
                    break;
                }
                api_fail!(StatusCode::BAD_REQUEST, "task-refused", format!("cannot make the merge candidate for {:?}: {e}", r.id));
            }
            repos.push(crate::types::RepoTarget { id: r.id.clone(), branch: r.branch.clone(), mode: r.mode.clone(), base_commit: target_tip.clone(), worktree: wt.to_string_lossy().into_owned() });
            merge_sources.insert(r.id.clone(), source.clone());
            merge_commits.insert(r.id.clone(), src.clone());
            worktrees.push(json!({"repo": r.id, "branch": r.branch, "base_commit": target_tip, "commit": null, "merge_source": source, "merge_source_commit": src}));
        }
        if ok {
            break;
        }
        task_id.clear();
    }
    if task_id.is_empty() {
        api_fail!(StatusCode::INTERNAL_SERVER_ERROR, "task-refused", "could not draw a free merge ticket id");
    }
    let title = title.map(str::trim).filter(|t| !t.is_empty()).map(str::to_owned).unwrap_or_else(|| format!("merge {source}"));
    let (desc_ws, desc_worktrees) = (ws.clone(), json!(worktrees));
    let desc = match s.store.blocking().run(move |store| merge_description(carried_tasks(&desc_ws, store, &desc_worktrees), &desc_worktrees)).await {
        Ok(desc) => desc,
        Err(e) => {
            let _ = std::fs::remove_dir_all(runs_root.join(&task_id));
            api_fail!(StatusCode::INTERNAL_SERVER_ERROR, "store", format!("the merge ticket's description was not written: {e}"));
        }
    };
    let t = TaskRow {
        id: task_id.clone(), project: loaded.name.clone(), created_by: actor.to_owned(), owner: Some(owner.clone()),
        created_at: crate::store::now(), tags: json!(["merge"]), title: title.clone(), desc,
        spec_files: json!([]), model_overrides: Value::Null, workflow: crate::types::MERGE_WORKFLOW_NAME.into(),
        workflow_id: None, worktrees: json!(worktrees), rounds: 0, close_state: None, modified_at: crate::store::now(), interrupts: 0,
        bases,
    };
    if let Err(e) = s.store.blocking().insert_task(&t).await {
        let _ = std::fs::remove_dir_all(runs_root.join(&task_id));
        api_fail!(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string());
    }
    let merge_jira = explicit_jira.or_else(|| inherit_merge_jira(&s.store, &ws, &json!(worktrees)));
    let delivery_mode = crate::pr_tracking::bot_pr_delivery_mode(&s.store, project, &owner);
    if let Err(e) = s.store.set_task_jira(&task_id, merge_jira.as_deref()).and_then(|_| s.store.set_task_delivery_mode(&task_id, &delivery_mode)) {
        api_fail!(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string());
    }
    let run_dir = runs_root.join(&task_id).join("run");
    let _ = std::fs::create_dir_all(&run_dir);
    let history = history_location(&loaded, &run_dir);
    let verifications: Vec<(String, String, String)> = loaded.project.verifications.iter().map(|v| (v.id.clone(), v.repo.clone().unwrap_or_else(|| repos[0].id.clone()), v.run.clone().unwrap_or_default())).collect();
    let verification_tools: BTreeMap<String, String> = loaded.project.verifications.iter().filter_map(|v| v.tool.clone().map(|t| (v.id.clone(), t))).collect();
    let verification_timeouts: BTreeMap<String, u64> = loaded.project.verifications.iter().filter_map(|v| v.timeout.map(|t| (v.id.clone(), t))).collect();
    let verification_runtimes: BTreeMap<String, String> = loaded.project.verifications.iter().filter_map(|v| v.runtime.clone().map(|r| (v.id.clone(), r))).collect();
    let base_branches: BTreeMap<String, String> = loaded.project.repositories.iter().map(|r| (r.id.clone(), r.branch.clone())).collect();
    let fix_workflow = loaded.project.workflows.iter().find(|(_, w)| w.definition == "builtin.quickdev").map(|(k, _)| k.clone());
    let fix_limit = fix_workflow.as_deref().and_then(|k| loaded.project.workflows.get(k)).map(crate::types::rework_limit).unwrap_or(crate::types::DEFAULT_REWORK_LIMIT);
    let input = TaskInput {
        task: task_id.clone(), project: loaded.name.clone(), workspace: loaded.workspace.clone(),
        title, desc: t.desc.clone(), spec_files: Vec::new(), repos,
        base_branches, merge_sources, merge_commits, verifications, verification_tools, verification_timeouts, verification_runtimes,
        history, run_dir: run_dir.to_string_lossy().into_owned(), approve: Some("landing".into()),
        role: role.as_ref().map(|r| r.id.clone()).unwrap_or_else(|| bot.role.clone()),
        role_prompt: role.as_ref().and_then(|r| r.prompt.clone()).unwrap_or_default(),
        model,
        fallback: role.as_ref().map(|r| r.fallback.clone()).unwrap_or_default(),
        thinking,
        permission,
        reviewer: None,
        rework_limit: fix_limit,
        review_timeout: None,
        review_stall_s: crate::types::DEFAULT_REVIEW_STALL_S,
        review_token_budget: crate::types::DEFAULT_REVIEW_TOKEN_BUDGET,
        review_turn_budget: crate::types::DEFAULT_REVIEW_TURN_BUDGET,
        agent_timeout: None,
        agent_stall_s: crate::types::DEFAULT_AGENT_STALL_S,
        agent_token_budget: crate::types::DEFAULT_AGENT_TOKEN_BUDGET,
        agent_turn_budget: crate::types::DEFAULT_AGENT_TURN_BUDGET,
        review_note: None,
        reattach: None,
    };
    let wf_id = format!("task-{task_id}");
    if let Err(e) = s.temporal.start_workflow(Merge::run, input, temporalio_client::WorkflowStartOptions::new(crate::types::QUEUE, wf_id.as_str()).build()).await {
        api_fail!(StatusCode::INTERNAL_SERVER_ERROR, "temporal", format!("merge ticket {task_id} stored but the workflow could not be started: {e}"));
    }
    if let Err(e) = s.store.blocking().set_workflow_id(&task_id, &wf_id).await {
        api_fail!(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string());
    }
    s.events.push(&task_id, "task", json!({"state": "pending", "workflow_id": wf_id}));
    let Some(t) = s.store.blocking().task(&task_id).await.ok().flatten() else { api_fail!(StatusCode::INTERNAL_SERVER_ERROR, "store", "merge ticket vanished after insert") };
    Ok(merge_view(&s, &t).await)
}

pub(crate) async fn merge_rebase_resolved(s: &Arc<ApiState>, id: &str, resolved: &RebaseResolved) -> Result<(), ApiFault> {
    let Some(t) = s.store.blocking().task(id).await.ok().flatten() else {
        api_fail!(StatusCode::NOT_FOUND, "task-not-found", format!("task {id:?} does not exist"));
    };
    if t.workflow != crate::types::MERGE_WORKFLOW_NAME {
        return Ok(());
    }
    let Some(w) = t.workflow_id.clone() else {
        api_fail!(StatusCode::CONFLICT, "task-not-started", format!("merge ticket {id} has no workflow yet, so its rebase cannot be told"));
    };
    let payload = temporalio_common::data_converters::RawValue::from_value(resolved, &temporalio_common::data_converters::PayloadConverter::default());
    if let Err(e) = handle(&s.temporal, &w).signal(UntypedSignal::new(crate::types::SIGNAL_MERGE_REBASE_RESOLVED), payload, temporalio_client::WorkflowSignalOptions::default()).await {
        api_fail!(StatusCode::INTERNAL_SERVER_ERROR, "temporal", format!("the rebase is finished but its outcome could not be told to workflow {w}: {e}"));
    }
    s.events.push(id, "rebase-resolved", json!({"outcome": resolved.outcome, "repos": resolved.repos, "actor": t.owner}));
    Ok(())
}

pub(super) async fn list_merges(State(s): State<Arc<ApiState>>, Query(q): Query<BotQuery>) -> Response {
    let rows = match s.store.blocking().tasks(q.project.as_deref(), None, 200).await {
        Ok(r) => r,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    };
    let mut out = Vec::new();
    for t in rows.into_iter().filter(|t| t.workflow == crate::types::MERGE_WORKFLOW_NAME) {
        out.push(merge_view(&s, &t).await);
    }
    Json(json!(out)).into_response()
}

pub(super) async fn get_merge(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>) -> Response {
    let Some(t) = s.store.blocking().task(&id).await.ok().flatten().filter(|t| t.workflow == crate::types::MERGE_WORKFLOW_NAME) else {
        return err(StatusCode::NOT_FOUND, "merge-not-found", format!("merge ticket {id:?} does not exist"));
    };
    Json(merge_view(&s, &t).await).into_response()
}
