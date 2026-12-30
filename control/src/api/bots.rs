use super::*;
use crate::git_reads::{checkout_text, refs_text, worktree_text};



#[derive(Deserialize)]
pub(super) struct PostBot {
    project: String,
    #[serde(default)]
pub(super)     role: Option<String>,
pub(super)     name: String,
    #[serde(default)]
pub(super)     goal: Option<String>,
    #[serde(default)]
pub(super)     model: Option<String>,
}

pub(super) fn default_bot_role() -> String {
    "bot".into()
}

#[derive(Deserialize, Default)]
pub(super) struct BotQuery {
    #[serde(default)]
pub(super)     project: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct PostGoal {
    #[serde(default)]
    goal: String,
    #[serde(default)]
    by: Option<String>,
    #[serde(default)]
    project: Option<String>,
}

fn goal_asked(goal: Option<&str>) -> Option<String> {
    goal.map(str::trim).filter(|g| !g.is_empty()).map(str::to_owned)
}

pub(super) fn bot_view(store: &Store, r: &crate::store::SessionRow) -> Value {
    let bot_name = r.bot_name.clone().unwrap_or_else(|| r.title.clone());
    let tasks = store.tasks_owned_by(&r.project, &bot_name).unwrap_or(0);
    let delivery_mode = store.bot_delivery_mode_in(Some(&r.project), &bot_name).unwrap_or_else(|_| "off".to_owned());
    bot_view_row(r, tasks, &delivery_mode)
}

fn bot_view_row(r: &crate::store::SessionRow, tasks: i64, delivery_mode: &str) -> Value {
    json!({
        "id": r.id,
        "name": r.bot_name.clone().unwrap_or_else(|| r.title.clone()),
        "project": r.project,
        "delivery_mode": delivery_mode,
        "role": r.role,
        "model": r.model,
        "goal": r.bot_goal,
        "kind": r.kind,
        "ended": r.ended_at.is_some(),
        "open": r.ended_at.is_none(),
        "tasks_owned": tasks,
        "handover": r.handover,
    })
}

pub(super) const BOT_WORK_TTL: Duration = Duration::from_secs(10);

fn bot_name_fits_branch(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && !name.chars().any(char::is_whitespace)
        && !name.chars().any(|c| "~^:?*[\\@{}".contains(c))
        && !name.contains("..")
        && !name.contains("//")
        && !name.starts_with('-')
        && !name.starts_with('.')
        && !name.ends_with('.')
        && !name.ends_with(".lock")
}

fn declared_repositories(workspace: &Path) -> Vec<project::Repository> {
    if let Ok(loaded) = project::load_workspace(workspace) {
        return loaded.project.repositories;
    }
    let root = workspace.join("sandbar.project");
    let Ok(text) = std::fs::read_to_string(&root) else { return Vec::new() };
    if let Ok(parsed) = project::parse_project(&text) {
        return parsed.repositories;
    }
    #[derive(Deserialize, Default)]
    struct Decl {
        #[serde(default)]
        repositories: Vec<project::Repository>,
    }
    let Ok(value) = toml::from_str::<toml::Value>(&text) else { return Decl::default().repositories };
    let Some(includes) = value.get("include").and_then(toml::Value::as_array) else {
        return toml::from_str::<Decl>(&text).map(|d| d.repositories).unwrap_or_default();
    };
    let mut repos = Vec::new();
    for entry in includes {
        let Some(rel) = entry.as_str() else { continue };
        let Ok(included) = std::fs::read_to_string(workspace.join(rel)) else { continue };
        if let Ok(parsed) = toml::from_str::<Decl>(&included) {
            repos.extend(parsed.repositories);
        }
    }
    repos
}

fn left_right_count(dir: &Path, target: &str, source: &str) -> Option<(u64, u64)> {
    let args = ["rev-list", "--left-right", "--count", &format!("{target}...{source}")];
    let text = refs_text(dir, &args, || project::git_clean(dir, &args)).ok()?;
    let mut counts = text.split_whitespace().map(|w| w.parse::<u64>().ok());
    Some((counts.next()??, counts.next()??))
}

fn branch_commits(dir: &Path, target: &str, source: &str) -> Vec<(i64, String)> {
    let args = ["rev-list", "--timestamp", &format!("{target}..{source}")];
    let Ok(text) = refs_text(dir, &args, || project::git_clean(dir, &args)) else { return Vec::new() };
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let at = parts.next()?.parse::<i64>().ok()?;
            let commit = parts.next()?.to_owned();
            Some((at, commit))
        })
        .collect()
}

fn landed_red(rows: &[(String, String)], in_range: &BTreeSet<(String, String)>) -> bool {
    rows.iter().any(|pair| in_range.contains(pair))
}

const STATUS_LINES: [&str; 3] = ["--no-optional-locks", "status", "--porcelain"];

fn checkout_lines(dir: &Path, busy: bool) -> Option<u64> {
    count_lines(checkout_text(dir, &STATUS_LINES, busy, || project::git_clean(dir, &STATUS_LINES)).ok()?)
}

pub(super) fn worktree_lines(dir: &Path, busy: bool) -> Option<u64> {
    count_lines(worktree_text(dir, &STATUS_LINES, busy, || project::git_clean(dir, &STATUS_LINES)).ok()?)
}

fn count_lines(text: String) -> Option<u64> {
    Some(text.lines().filter(|line| !line.trim().is_empty()).count() as u64)
}

fn work_in_flight(s: &Arc<ApiState>, project: &str) -> bool {
    s.store.work_in_flight(project)
        || match s.running.inner.try_lock() {
            Ok(running) => running.values().any(|r| r.project == project),
            Err(_) => true,
        }
}

pub(super) async fn bot_work_value(s: &Arc<ApiState>, project: &str, name: &str, now: std::time::Instant) -> Value {
    let shared = work_shared(s, project, now).await;
    bot_work_from(&shared, name)
}

fn fresh_work(s: &Arc<ApiState>, project: &str, now: std::time::Instant) -> Option<Arc<WorkShared>> {
    let cache = s.work_cache.lock().unwrap_or_else(|e| e.into_inner());
    cache.shared.get(project).and_then(|(at, shared)| (now.duration_since(*at) < BOT_WORK_TTL).then(|| shared.clone()))
}

pub(super) async fn work_shared(s: &Arc<ApiState>, project: &str, now: std::time::Instant) -> Arc<WorkShared> {
    if let Some(shared) = fresh_work(s, project, now) {
        return shared;
    }
    let flight = {
        let mut cache = s.work_cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.refreshing.entry(project.to_owned()).or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))).clone()
    };
    let _single_flight = flight.lock().await;
    if let Some(shared) = fresh_work(s, project, now) {
        return shared;
    }
    let state = s.clone();
    let proj = project.to_owned();
    match s.store.blocking().run(move |_| read_work_shared(&state, &proj)).await {
        Ok(shared) => {
            let shared = Arc::new(shared);
            if let Ok(mut cache) = s.work_cache.lock() {
                cache.shared.insert(project.to_owned(), (now, shared.clone()));
            }
            shared
        }
        Err(e) => {
            eprintln!("[bots] work read of project {project:?} failed: {e:#}");
            Arc::new(WorkShared {
                project: None,
                declared: Vec::new(),
                repos: Default::default(),
                tasks: Vec::new(),
                red_lands: Default::default(),
                task_uncommitted: Default::default(),
                as_of: crate::store::now(),
            })
        }
    }
}

fn read_work_shared(s: &Arc<ApiState>, project: &str) -> WorkShared {
    if let Ok(cache) = s.work_cache.lock() {
        cache.computations.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    let mut out = WorkShared {
        project: None,
        declared: Vec::new(),
        repos: Default::default(),
        tasks: Vec::new(),
        red_lands: Default::default(),
        task_uncommitted: Default::default(),
        as_of: crate::store::now(),
    };
    let Some(row) = s.store.project(project).ok().flatten() else { return out };
    let busy = work_in_flight(s, project);
    let workspace = PathBuf::from(&row.workspace);
    let declared = declared_repositories(&workspace);
    for repo in &declared {
        let dir = workspace.join(&repo.id);
        if !dir.join(".git").exists() {
            continue;
        }
        let Some(branches) = bot_branch_work(&dir, &repo.branch) else { continue };
        out.repos.insert(repo.id.clone(), WorkRepo { uncommitted: checkout_lines(&dir, busy).unwrap_or(0), branches });
    }
    out.declared = declared;
    out.tasks = s.store.bot_work_tasks(project).unwrap_or_default();
    for t in out.tasks.iter().filter(|t| t.close_state.is_none() && t.owner.is_some()) {
        let lines: u64 = worktree_dirs(&workspace, t).filter_map(|dir| worktree_lines(&dir, busy)).sum();
        out.task_uncommitted.insert(t.id.clone(), lines);
    }
    out.red_lands = s.store.bot_red_land_commits(project).unwrap_or_default();
    out.project = Some(row);
    out
}

pub(super) fn worktree_dirs<'a>(workspace: &'a Path, t: &'a crate::store::BotWorkTask) -> impl Iterator<Item = PathBuf> + 'a {
    let runs = workspace.join(".sandbar/runs").join(&t.id);
    t.worktrees
        .as_array()
        .map(|a| a.iter().collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .filter_map(move |w| {
            let dir = crate::types::task_worktree_dir(&runs, &t.id, w.get("repo").and_then(Value::as_str)?);
            dir.join(".git").exists().then_some(dir)
        })
}

fn bot_branch_work(dir: &Path, target: &str) -> Option<std::collections::HashMap<String, Option<WorkBranch>>> {
    let tips = bot_branch_tips(dir, target)?;
    if tips.is_empty() {
        return Some(Default::default());
    }
    let graph = union_commit_graph(dir, target);
    let mut out = std::collections::HashMap::new();
    for tip in tips {
        let branch = crate::types::bot_branch(&tip.name);
        let Some((behind, ahead)) = tip.distance.or_else(|| left_right_count(dir, target, &branch)) else {
            out.insert(tip.name, None);
            continue;
        };
        let commits = match &graph {
            Some(graph) => commits_reachable_from(graph, &tip.tip),
            None => branch_commits(dir, target, &branch),
        };
        out.insert(tip.name, Some(WorkBranch { behind, ahead, commits }));
    }
    Some(out)
}

struct BranchTip {
    name: String,
    tip: String,
    distance: Option<(u64, u64)>,
}

fn bot_branch_tips(dir: &Path, target: &str) -> Option<Vec<BranchTip>> {
    let spec = format!("%(refname:short)%00%(objectname)%00%(ahead-behind:{target})");
    let args = ["for-each-ref", &format!("--format={spec}"), "refs/heads/bot/"];
    if let Ok(text) = refs_text(dir, &args, || project::git_clean(dir, &args)) {
        return Some(
            text.lines()
                .filter_map(|line| {
                    let mut parts = line.split('\u{0}');
                    let (Some(full), Some(tip), Some(counts)) = (parts.next(), parts.next(), parts.next()) else { return None };
                    let name = full.strip_prefix("bot/")?;
                    let mut numbers = counts.split_whitespace().filter_map(|n| n.parse::<u64>().ok());
                    let (Some(ahead), Some(behind)) = (numbers.next(), numbers.next()) else { return None };
                    Some(BranchTip { name: name.to_owned(), tip: tip.to_owned(), distance: Some((behind, ahead)) })
                })
                .collect(),
        );
    }
    let listing = ["for-each-ref", "--format=%(refname:short)%00%(objectname)", "refs/heads/bot/"];
    let listing = refs_text(dir, &listing, || project::git_clean(dir, &listing)).ok()?;
    Some(
        listing
            .lines()
            .filter_map(|line| {
                let mut parts = line.split('\u{0}');
                let (Some(full), Some(tip)) = (parts.next(), parts.next()) else { return None };
                let name = full.strip_prefix("bot/")?;
                Some(BranchTip { name: name.to_owned(), tip: tip.to_owned(), distance: None })
            })
            .collect(),
    )
}

fn union_commit_graph(dir: &Path, target: &str) -> Option<CommitGraph> {
    let args = ["rev-list", "--timestamp", "--parents", "--branches=bot/*", &format!("^{target}")];
    let text = refs_text(dir, &args, || project::git_clean(dir, &args)).ok()?;
    let mut out: CommitGraph = std::collections::HashMap::new();
    for (order, line) in text.lines().enumerate() {
        let mut parts = line.split_whitespace();
        let (Some(at), Some(commit)) = (parts.next(), parts.next()) else { continue };
        let Ok(at) = at.parse::<i64>() else { continue };
        out.insert(commit.to_owned(), GraphCommit { at, parents: parts.map(str::to_owned).collect(), order });
    }
    Some(out)
}

fn commits_reachable_from(graph: &CommitGraph, tip: &str) -> Vec<(i64, String)> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut stack = vec![tip.to_owned()];
    let mut commits: Vec<(i64, usize, String)> = Vec::new();
    while let Some(commit) = stack.pop() {
        if !seen.insert(commit.clone()) {
            continue;
        }
        let Some(entry) = graph.get(&commit) else { continue };
        commits.push((entry.at, entry.order, commit.clone()));
        for parent in &entry.parents {
            stack.push(parent.clone());
        }
    }
    commits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    commits.into_iter().map(|(at, _, commit)| (at, commit)).collect()
}

pub(super) fn bot_work_from(shared: &WorkShared, name: &str) -> Value {
    let name = name.trim();
    let mut repos = Vec::new();
    let mut held: Vec<(i64, String, String)> = Vec::new();
    let mut listed: Vec<Value> = Vec::new();
    let mut uncommitted = 0u64;
    let mut uncommitted_task: Option<String> = None;
    if bot_name_fits_branch(name) {
        if shared.project.is_some() {
            let branch = crate::types::bot_branch(name);
            for repo in &shared.declared {
                let Some(state) = shared.repos.get(&repo.id) else { continue };
                uncommitted += state.uncommitted;
                match state.branches.get(name) {
                    Some(Some(work)) => {
                        repos.push(json!({"repo": repo.id, "ahead": work.ahead, "behind": work.behind}));
                        if work.ahead > 0 {
                            for (at, commit) in &work.commits {
                                held.push((*at, repo.id.clone(), commit.clone()));
                            }
                        }
                    }
                    Some(None) => continue,
                    None => repos.push(json!({"repo": repo.id, "ahead": 0, "behind": 0})),
                }
            }
            held.sort_by(|a, b| b.0.cmp(&a.0));
            let in_range: BTreeSet<(String, String)> = held.iter().map(|(_, repo, commit)| (repo.clone(), commit.clone())).collect();
            let tasks = &shared.tasks;
            let red_lands = &shared.red_lands;
            let mut seen: BTreeSet<String> = BTreeSet::new();
            for (_, repo, commit) in &held {
                for task in tasks {
                    if seen.contains(&task.id) {
                        continue;
                    }
                    let on_branch = task.worktrees.as_array().map(|entries| {
                        entries.iter().any(|w| {
                            w.get("repo").and_then(Value::as_str) == Some(repo.as_str())
                                && w.get("branch").and_then(Value::as_str) == Some(branch.as_str())
                                && w.get("commit").and_then(Value::as_str) == Some(commit.as_str())
                        })
                    }).unwrap_or(false);
                    if !on_branch {
                        continue;
                    }
                    let red = landed_red(red_lands.get(&task.id).map(Vec::as_slice).unwrap_or(&[]), &in_range);
                    listed.push(json!({"id": task.id, "title": task.title, "red": red}));
                    seen.insert(task.id.clone());
                }
            }
            for task in tasks {
                if task.close_state.is_some() || task.owner.as_deref().map(str::trim) != Some(name) {
                    continue;
                }
                if let Some(lines) = shared.task_uncommitted.get(&task.id).copied().filter(|lines| *lines > 0) {
                    uncommitted += lines;
                    if uncommitted_task.is_none() {
                        uncommitted_task = Some(task.id.clone());
                    }
                }
            }
        }
    }
    json!({
        "repos": repos,
        "uncommitted": uncommitted,
        "uncommitted_task": uncommitted_task,
        "tasks": listed,
        "as_of": shared.as_of,
    })
}

pub(super) async fn bot_work(s: &Arc<ApiState>, project: &str, name: &str) -> Value {
    bot_work_value(s, project, name, std::time::Instant::now()).await
}

pub(super) async fn bot_view_with_work(s: &Arc<ApiState>, r: &crate::store::SessionRow) -> Value {
    let name = r.bot_name.clone().unwrap_or_else(|| r.title.clone());
    let tasks = s.store.blocking().tasks_owned_by(&r.project, &name).await.unwrap_or(0);
    let project = r.project.clone();
    let bot_name = name.clone();
    let delivery_mode = s.store.blocking().run(move |store| store.bot_delivery_mode_in(Some(&project), &bot_name)).await.ok().and_then(Result::ok).unwrap_or_else(|| "off".to_owned());
    let mut view = bot_view_row(r, tasks, &delivery_mode);
    view["work"] = bot_work(s, &r.project, &name).await;
    view
}

pub(super) fn new_bot(store: &Store, loaded: &LoadedProject, name: &str, goal: Option<&str>, role_id: Option<&str>, model: Option<&str>) -> Result<Value, Response> {
    let name = name.trim().to_owned();
    if name.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "bot-refused", "a bot needs a non-empty name"));
    }
    if name == "host" {
        return Err(err(StatusCode::BAD_REQUEST, "bot-refused", "bot name \"host\" is reserved: `host` is a person, and `--as host` means a person"));
    }
    if !bot_name_fits_branch(&name) {
        return Err(err(StatusCode::BAD_REQUEST, "bot-refused", format!("bot name {name:?} cannot be used as a branch name (bot/<name>): whitespace, `~ ^ : ? * [ \\`, `..`, a leading `-` or `.`, and a trailing `.` or `.lock` are refused")));
    }
    let goal = goal_asked(goal);
    let bot_role = crate::roles::declared_bot_role(&loaded.project).map(str::to_owned).unwrap_or_else(default_bot_role);
    if let Some(requested) = role_id.map(str::trim).filter(|r| !r.is_empty()) {
        if requested != bot_role.as_str() {
            return Err(err(StatusCode::BAD_REQUEST, "bot-refused", crate::roles::not_bot_role(&loaded.project, requested)));
        }
    }
    let role_id = bot_role;
    let role = match crate::roles::resolve_role(loaded, &role_id) {
        Ok(r) => r,
        Err(m) => return Err(err(StatusCode::BAD_REQUEST, "bot-refused", m)),
    };
    if let Some(fault) = bot_name_refusal(store, &loaded.name, &name) {
        return Err(fault.response());
    }
    let model = match model.map(str::trim).filter(|m| !m.is_empty()) {
        Some(m) => m.to_owned(),
        None => role.model.clone().unwrap_or_default(),
    };
    if model.trim().is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "bot-refused", format!("role {role_id:?} has no model and none was given")));
    }
    let thinking = role.thinking.clone().unwrap_or_else(|| sandbar_agent::model::DEFAULT_THINKING.to_owned());
    let permission = role.permission.clone().unwrap_or_else(|| "workspace-write".into());
    for _ in 0..8 {
        let id = crate::ids::new_task_id();
        let mut title = format!("{name} ({})", loaded.name);
        if store.open_session_titles(None).unwrap_or_default().contains(&title) {
            title = format!("{title} {id}");
        }
        let created_at = crate::store::now();
        let r = crate::store::SessionRow {
            id: id.clone(), project: loaded.name.clone(), role: role.id.clone(), title,
            model: model.clone(), thinking: thinking.clone(), permission: permission.clone(),
            created_at: created_at.clone(), ended_at: None, agent_session: None,
            gateway_token_id: None, kind: "bot".into(), path: None,
            bot_name: Some(name.clone()), bot_goal: goal.clone(), api_token_hash: None,
        history_window: None,
        history_refresh: None,
        ended_reason: None,
        reopened_as: None,
        handover: None,
        bot_goal_at: goal.as_ref().map(|_| created_at.clone()),
        };
        match store.insert_session(&r) {
            Ok(()) => {
                if let Err(e) = crate::subscriptions::ensure_default_task_subscriptions(store, &r) {
                    eprintln!("[bots] default task subscriptions of session {} could not be ensured: {e:#}", r.id);
                }
                return Ok(bot_view(store, &r));
            }
            Err(e) => {
                let text = e.to_string();
                if text.contains("bot_name") {
                    return Err(err(StatusCode::CONFLICT, "bot-name-taken", format!("a bot named {name:?} already exists in project {:?}", loaded.name)));
                }
                if text.contains("UNIQUE") {
                    continue;
                }
                return Err(err(StatusCode::INTERNAL_SERVER_ERROR, "store", text));
            }
        }
    }
    Err(err(StatusCode::INTERNAL_SERVER_ERROR, "store", "could not draw a free bot id and title"))
}

pub(super) async fn post_bot(State(s): State<Arc<ApiState>>, Json(b): Json<PostBot>) -> Response {
    let loaded = match session_project(&s, &b.project).await {
        Ok(l) => l,
        Err(r) => return r,
    };
    let made = s.store.blocking().run(move |store| new_bot(store, &loaded, &b.name, b.goal.as_deref(), b.role.as_deref(), b.model.as_deref())).await;
    match made {
        Ok(Ok(v)) => (StatusCode::OK, Json(v)).into_response(),
        Ok(Err(r)) => r,
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    }
}

pub(crate) async fn change_goal(store: &Store, data_dir: &Path, events: &EventLog, name: &str, project: Option<&str>, goal: &str, by: &str) -> Result<Value, Response> {
    let (named_name, named_project) = (name.to_owned(), project.map(str::to_owned));
    let bot = store.blocking().run(move |store| bot_named(store, &named_name, named_project.as_deref())).await
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()))??;
    let (goal_text, goal_by, goal_bot) = (goal.to_owned(), by.to_owned(), bot.clone());
    let goal = store.blocking().run(move |store| crate::subscriptions::set_goal(store, &goal_bot, &goal_text, &goal_by)).await
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()))?
        .map_err(|m| err(StatusCode::FORBIDDEN, "goal-refused", m))?;
    events.push(&bot.id, "session", json!({"state": "goal", "goal": goal.clone(), "by": by}));
    let mut v = json!({"name": name, "session": bot.id, "goal": goal});
    let notice = crate::sessions::goal_change_message(goal.as_deref(), by);
    if let Err(e) = crate::sessions::append_notice(store, data_dir, &crate::agent_runtime::SessionInfo::from(&bot), &notice).await {
        v["session_notice_errors"] = json!([format!("bot {name:?}: {e}")]);
    }
    Ok(v)
}

pub(super) async fn post_bot_goal(State(s): State<Arc<ApiState>>, AxumPath(name): AxumPath<String>, Json(b): Json<PostGoal>) -> Response {
    let by = b.by.as_deref().map(str::trim).filter(|v| !v.is_empty()).unwrap_or("host");
    match change_goal(&s.store, &s.data_dir, &s.events, &name, b.project.as_deref(), &b.goal, by).await {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(r) => r,
    }
}

pub(super) async fn list_bots(State(s): State<Arc<ApiState>>, Query(q): Query<BotQuery>) -> Response {
    let gate = s.work_cache.lock().unwrap_or_else(|e| e.into_inner()).build_gate.clone();
    let Ok(_permit) = gate.acquire().await else {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "store", "bots build gate closed");
    };
    let filter = q.project.clone();
    let fetched = s.store.blocking().run(move |store| {
        let rows = store.bots(filter.as_deref())?;
        let counts = store.tasks_owned_counts(filter.as_deref())?;
        let modes = store.bot_delivery_modes(filter.as_deref())?;
        Ok::<_, anyhow::Error>((rows, counts, modes))
    }).await;
    let (rows, counts, modes) = match fetched {
        Ok(Ok(rows_counts)) => rows_counts,
        Ok(Err(e)) | Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    };
    let mut projects: Vec<String> = rows.iter().map(|r| r.project.clone()).collect();
    projects.sort();
    projects.dedup();
    let mut shared_by_project: std::collections::HashMap<String, Arc<WorkShared>> = std::collections::HashMap::new();
    for project in projects {
        let shared = work_shared(&s, &project, std::time::Instant::now()).await;
        shared_by_project.insert(project, shared);
    }
    let views = rows.iter().map(|r| {
        let name = r.bot_name.clone().unwrap_or_else(|| r.title.clone());
        let owned = counts.get(&(r.project.clone(), name.clone())).copied().unwrap_or(0);
        let mode = modes.get(&(r.project.clone(), name.clone())).map(String::as_str).unwrap_or("off");
        let mut view = bot_view_row(r, owned, mode);
        if let Some(shared) = shared_by_project.get(&r.project) {
            view["work"] = bot_work_from(shared, &name);
        }
        view
    }).collect::<Vec<_>>();
    Json(json!(views)).into_response()
}

pub(super) async fn patch_bot(State(s): State<Arc<ApiState>>, AxumPath(name): AxumPath<String>, Query(q): Query<BotQuery>, Json(body): Json<Value>) -> Response {
    let mode = body.get("delivery_mode").or_else(|| body.get("mode")).and_then(Value::as_str).map(str::trim).unwrap_or("");
    if !crate::github::valid_delivery_mode(mode) {
        return err(StatusCode::BAD_REQUEST, "bot-refused", format!("delivery_mode must be one of off, task-pr, merge-pr (got {mode:?})"));
    }
    let project_q = q.project.as_deref().map(str::to_owned).or_else(|| body.get("project").and_then(Value::as_str).map(str::to_owned));
    let found = match project_q.as_deref().filter(|p| !p.trim().is_empty()) {
        Some(project) => s.store.bot_by_name(project, &name).ok().flatten().map(|r| vec![r]).unwrap_or_default(),
        None => s.store.bots(None).map(|rows| rows.into_iter().filter(|r| r.bot_name.as_deref() == Some(name.as_str())).collect()).unwrap_or_default(),
    };
    let target = match found.as_slice() {
        [] => return err(StatusCode::NOT_FOUND, "bot-not-found", format!("bot {name:?} does not exist")),
        [one] => one.clone(),
        _ => return err(StatusCode::CONFLICT, "bot-name-ambiguous", format!("bot {name:?} exists in more than one project; pass ?project=")),
    };
    let bot_name = target.bot_name.as_deref().unwrap_or(&target.title).to_owned();
    match s.store.set_bot_delivery_mode(&bot_name, Some(&target.project), mode) {
        Ok(_) => {
            let view = s.store.blocking().run(move |store| bot_view(store, &target)).await.unwrap_or_else(|_| json!({ "name": name, "delivery_mode": mode }));
            Json(view).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    }
}

pub(super) async fn get_bot(State(s): State<Arc<ApiState>>, AxumPath(name): AxumPath<String>, Query(q): Query<BotQuery>) -> Response {
    let found = match q.project.as_deref().filter(|p| !p.trim().is_empty()) {
        Some(project) => match s.store.blocking().bot_by_name(project, &name).await {
            Ok(r) => r.map(|r| vec![r]).unwrap_or_default(),
            Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
        },
        None => match s.store.blocking().bots(None).await {
            Ok(rows) => rows.into_iter().filter(|r| r.bot_name.as_deref() == Some(name.as_str())).collect(),
            Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
        },
    };
    match found.as_slice() {
        [] => err(StatusCode::NOT_FOUND, "bot-not-found", format!("bot {name:?} does not exist{}", q.project.as_deref().map(|p| format!(" in project {p:?}")).unwrap_or_default())),
        [one] => Json(bot_view_with_work(&s, one).await).into_response(),
        many => err(StatusCode::CONFLICT, "bot-name-ambiguous", format!("bot {name:?} exists in projects {}; name one with --project", many.iter().map(|r| r.project.as_str()).collect::<Vec<_>>().join(", "))),
    }
}

fn bot_named(store: &Store, name: &str, project: Option<&str>) -> Result<crate::store::SessionRow, Response> {
    let found = match project.filter(|p| !p.trim().is_empty()) {
        Some(p) => store.bot_by_name(p, name).ok().flatten().map(|r| vec![r]).unwrap_or_default(),
        None => store.bots(None).map(|rows| rows.into_iter().filter(|r| r.bot_name.as_deref() == Some(name)).collect()).unwrap_or_default(),
    };
    match found.as_slice() {
        [] => Err(err(StatusCode::NOT_FOUND, "bot-not-found", format!("bot {name:?} does not exist{}", project.map(|p| format!(" in project {p:?}")).unwrap_or_default()))),
        [one] => Ok(one.clone()),
        many => Err(err(StatusCode::CONFLICT, "bot-name-ambiguous", format!("bot {name:?} exists in projects {}; name one with ?project=", many.iter().map(|r| r.project.as_str()).collect::<Vec<_>>().join(", ")))),
    }
}
