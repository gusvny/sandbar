use std::path::PathBuf;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{Value, json};

use crate::github::GhClient;
use crate::store::{PrTrackRow, Store};

pub const PR_POLL_INTERVAL_S: u64 = 45;
pub const PR_DELIVERY_MODES: [&str; 2] = ["task-pr", "merge-pr"];

fn jira_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[A-Z][A-Z0-9]+-[0-9]+").unwrap())
}

fn jira_full_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Z][A-Z0-9]+-[0-9]+$").unwrap())
}

fn jira_prefix_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Z][A-Z0-9]+-[0-9]+(?:[ \t]+|$)").unwrap())
}

pub fn validate_jira(jira: &str) -> Result<Option<String>, String> {
    let s = jira.trim();
    if s.is_empty() {
        return Ok(None);
    }
    if jira_full_re().is_match(s) {
        Ok(Some(s.to_owned()))
    } else {
        Err(format!("invalid Jira key {jira:?}: expected format like PROJ-123 (uppercase letters/digits then '-' and digits)"))
    }
}

pub fn extract_jira(title: &str, desc: &str) -> Option<String> {
    jira_re().find(title).or_else(|| jira_re().find(desc)).map(|m| m.as_str().to_owned())
}

pub fn resolve_new_task_jira(explicit: Option<&str>, title: &str, desc: &str) -> Result<Option<String>, String> {
    match explicit.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => validate_jira(raw),
        None => Ok(extract_jira(title, desc)),
    }
}

pub fn strip_jira_prefix(title: &str) -> String {
    let t = title.trim();
    jira_prefix_re().replace(t, "").to_string().trim().to_owned()
}

pub fn pr_title(jira: Option<&str>, title: &str) -> String {
    let base = strip_jira_prefix(title);
    match jira.map(str::trim).filter(|s| !s.is_empty()) {
        Some(j) => format!("{j} {base}"),
        None => base,
    }
}

pub fn retitle_pr(current_title: &str, new_jira: Option<&str>) -> String {
    pr_title(new_jira, current_title)
}

fn workspace_of(store: &Store, project: &str) -> anyhow::Result<PathBuf> {
    let row = store.project(project)?.ok_or_else(|| anyhow::anyhow!("project {project} not found"))?;
    Ok(PathBuf::from(row.workspace))
}

fn base_branch_for(store: &Store, project: &str, repo: &str, bases: &Value) -> String {
    if let Some(ws) = store.project(project).ok().flatten().map(|p| PathBuf::from(p.workspace)) {
        if let Ok(loaded) = crate::project::load_workspace(&ws) {
            if let Some(r) = loaded.project.repositories.iter().find(|r| r.id == repo) {
                return r.branch.clone();
            }
        }
    }
    bases.get(repo).and_then(|b| b.get("base_branch")).and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("main").to_owned()
}

fn task_worktrees(t: &crate::store::TaskRow) -> Vec<Value> {
    t.worktrees.as_array().cloned().unwrap_or_default()
}

fn row_enabled_for_pr(row: &PrTrackRow) -> bool {
    row.pr_number > 0 && !row.last_state.eq_ignore_ascii_case("MERGED") && !row.last_state.eq_ignore_ascii_case("CLOSED")
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PrPublishIn {
    pub task: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PrPollIn {
    pub task: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PrPublishOut {
    pub enabled: bool,
    pub status: String,
    pub detail: String,
    pub prs: Vec<PrTrackRow>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PrPollOut {
    pub all_merged: bool,
    pub paused_closed: bool,
    pub detail: String,
    pub landed_pairs: Vec<(String, String)>,
    pub prs: Vec<PrTrackRow>,
}

fn parse_pr_list(out: &str) -> Vec<(i64, String)> {
    if let Ok(v) = serde_json::from_str::<Value>(out) {
        if let Some(arr) = v.as_array() {
            return arr.iter().map(|item| {
                let num = item.get("number").and_then(|n| n.as_i64().or_else(|| n.as_str()?.parse().ok())).unwrap_or(0);
                let url = item.get("url").and_then(Value::as_str).unwrap_or("").to_owned();
                (num, url)
            }).collect();
        }
        if v.get("number").is_some() {
            let num = v.get("number").and_then(Value::as_i64).unwrap_or(0);
            let url = v.get("url").and_then(Value::as_str).unwrap_or("").to_owned();
            return vec![(num, url)];
        }
    }
    out.lines().map(str::trim).filter(|l| !l.is_empty()).map(|line| {
        if line.starts_with("http") {
            let num = line.trim_end_matches('/').rsplit('/').next().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
            (num, line.to_owned())
        } else {
            (line.parse::<i64>().unwrap_or(0), String::new())
        }
    }).collect()
}

fn pr_number_from_url(url: &str) -> i64 {
    url.trim_end_matches('/').rsplit('/').next().and_then(|s| s.split('?').next().unwrap_or(s).parse::<i64>().ok()).unwrap_or(0)
}

fn summary_detail(rows: &[PrTrackRow]) -> String {
    let mut lines = vec![format!("GitHub PR 跟踪中（共 {} 张 PR）：", rows.len())];
    for r in rows {
        lines.push(format!("- {}: {} {}", r.repo, r.last_state, r.url));
    }
    lines.join("\n")
}

pub fn publish_task_prs(store: &Store, task_id: &str) -> anyhow::Result<PrPublishOut> {
    let Some(t) = store.task(task_id)? else {
        return Err(anyhow::anyhow!("task {task_id} not found"));
    };
    let worktrees = task_worktrees(&t);
    let expected_branch = format!("task/{task_id}");
    let is_pr_branch = worktrees.iter().any(|w| w.get("branch").and_then(Value::as_str) == Some(expected_branch.as_str()));
    let existing_before = store.pr_tracks_for("task", task_id)?;
    if !is_pr_branch && existing_before.is_empty() {
        return Ok(PrPublishOut { enabled: false, status: "not-pr-task".into(), detail: String::new(), prs: Vec::new() });
    }
    let ws = workspace_of(store, &t.project)?;
    let home = store.data_dir();
    let jira = store.task_jira(task_id)?;
    let mut skipped = Vec::new();
    let mut push_blocked: Option<String> = None;

    for w in &worktrees {
        let Some(repo) = w.get("repo").and_then(Value::as_str) else { continue };
        if let Some(existing) = store.pr_track_for_repo("task", task_id, repo)? {
            if existing.pr_number > 0 && !existing.last_state.eq_ignore_ascii_case("MERGED") && !existing.last_state.eq_ignore_ascii_case("CLOSED") {
                continue;
            }
        }
        let branch = w.get("branch").and_then(Value::as_str).filter(|b| b.starts_with("task/")).unwrap_or(&expected_branch).to_owned();
        let base_branch = base_branch_for(store, &t.project, repo, &t.bases);
        let repo_dir = ws.join(repo);
        let _ = crate::project::git(&repo_dir, &["fetch", "origin", &base_branch]);
        let origin_ref = format!("origin/{base_branch}");
        let base_sha = match crate::project::git(&repo_dir, &["rev-parse", "--verify", &origin_ref]) {
            Ok(s) if !s.trim().is_empty() => s.trim().to_owned(),
            _ => match crate::project::git(&repo_dir, &["rev-parse", "--verify", &base_branch]) {
                Ok(s) => s.trim().to_owned(),
                Err(e) => {
                    push_blocked = Some(format!("无法解析仓库 {repo} 的基准分支 origin/{base_branch}: {e}"));
                    break;
                }
            },
        };
        let head_sha = match crate::project::git(&repo_dir, &["rev-parse", "--verify", &format!("refs/heads/{branch}")]) {
            Ok(s) => s.trim().to_owned(),
            Err(e) => {
                push_blocked = Some(format!("仓库 {repo} 的本地任务分支 {branch} 不存在: {e}"));
                break;
            }
        };
        let diff_names = crate::project::git(&repo_dir, &["diff", "--name-only", &base_sha, &head_sha]).unwrap_or_default();
        if diff_names.trim().is_empty() {
            skipped.push(repo.to_owned());
            continue;
        }
        let gh = GhClient::for_repo(&home, &repo_dir)?;
        if let Err(e) = gh.push_branch(&branch) {
            push_blocked = Some(format!("推送 {repo} 分支 {branch} 到 origin 失败（未强推）: {e:#}"));
            break;
        }
        let slug = gh.remote.slug();
        let list_out = gh.gh(&["pr", "list", "--repo", &slug, "--head", &branch, "--state", "open", "--limit", "10", "--json", "number,url"])?;
        let found = parse_pr_list(&list_out).into_iter().find(|(n, u)| *n > 0 || !u.is_empty());
        let (number, url, base_body, title) = match found {
            Some((n, u)) => {
                let number = if n > 0 { n } else { pr_number_from_url(&u) };
                let url = if u.is_empty() { String::new() } else { u };
                let title = pr_title(jira.as_deref(), &t.title);
                (number, url, t.desc.clone(), title)
            }
            None => {
                let title = pr_title(jira.as_deref(), &t.title);
                let base_body = if t.desc.trim().is_empty() { title.clone() } else { t.desc.clone() };
                let create_out = gh.gh(&["pr", "create", "--repo", &slug, "--base", &base_branch, "--head", &branch, "--title", &title, "--body", &base_body])?;
                let url = create_out.lines().map(str::trim).rev().find(|l| !l.is_empty()).unwrap_or("").to_owned();
                let number = pr_number_from_url(&url);
                (number, url, base_body, title)
            }
        };
        let row = PrTrackRow {
            owner_kind: "task".to_owned(),
            owner_id: task_id.to_owned(),
            repo: repo.to_owned(),
            branch: branch.clone(),
            jira: jira.clone(),
            pr_number: number,
            url: url.clone(),
            base_branch,
            last_head_sha: head_sha,
            last_state: "OPEN".to_owned(),
            own_comment_ids: "[]".to_owned(),
            handled_review_ids: "[]".to_owned(),
            auto_rounds: 0,
            last_notified_key: String::new(),
            updated_at: crate::store::now(),
            title,
            base_body,
            body_linked: false,
            merge_commit: String::new(),
            ci_state: String::new(),
            review_state: String::new(),
            merge_state: String::new(),
            last_event_key: String::new(),
        };
        store.upsert_pr_track(&row)?;
    }

    let rows_now = store.pr_tracks_for("task", task_id)?;
    let linkable: Vec<PrTrackRow> = rows_now.iter().filter(|r| r.pr_number > 0).cloned().collect();
    if linkable.len() >= 2 {
        for row in linkable.iter().filter(|r| !r.body_linked && !r.last_state.eq_ignore_ascii_case("MERGED")) {
            let mut bullets = Vec::new();
            for other in &linkable {
                bullets.push(format!("- {}: {}", other.repo, other.url));
            }
            let block = format!("本次跨仓变更拆为 {} 个 PR：\n\n{}", linkable.len(), bullets.join("\n"));
            let body = if row.base_body.trim().is_empty() { block.clone() } else { format!("{block}\n\n{}", row.base_body) };
            let repo_dir = ws.join(&row.repo);
            let gh = GhClient::for_repo(&home, &repo_dir)?;
            let slug = gh.remote.slug();
            gh.gh(&["pr", "edit", &row.pr_number.to_string(), "--repo", &slug, "--body", &body])?;
            let mut updated = row.clone();
            updated.body_linked = true;
            updated.updated_at = crate::store::now();
            store.upsert_pr_track(&updated)?;
        }
    }

    store.close_round_slots(task_id, "pr-tracking")?;
    let prs = store.pr_tracks_for("task", task_id)?;
    if let Some(reason) = push_blocked {
        let mut detail = format!("{reason}\n已开 PR 继续保留跟踪，非快进分支转入等待处理。");
        if !prs.is_empty() {
            detail.push_str(&format!("\n\n{}", summary_detail(&prs)));
        }
        return Ok(PrPublishOut { enabled: true, status: "push_rejected".into(), detail, prs });
    }
    if prs.is_empty() {
        let skipped_text = if skipped.is_empty() { "无".to_owned() } else { skipped.join(", ") };
        let detail = format!("各仓库相对 origin 基准分支均无实际提交差异，未开空 PR（跳过仓库: {skipped_text}）。");
        return Ok(PrPublishOut { enabled: true, status: "no_diff".into(), detail, prs });
    }
    Ok(PrPublishOut { enabled: true, status: "ok".into(), detail: summary_detail(&prs), prs })
}

struct ViewInfo {
    state: Option<String>,
    head_sha: Option<String>,
    merge_commit: Option<String>,
    merge_state: Option<String>,
    review_state: Option<String>,
    ci_state: Option<String>,
}

fn parse_view(out: &str) -> ViewInfo {
    let mut info = ViewInfo { state: None, head_sha: None, merge_commit: None, merge_state: None, review_state: None, ci_state: None };
    if let Ok(v) = serde_json::from_str::<Value>(out) {
        info.state = v.get("state").and_then(Value::as_str).map(|s| s.to_uppercase());
        if info.state.as_deref() == Some("CLOSED") && v.get("merged").and_then(Value::as_bool).unwrap_or(false) {
            info.state = Some("MERGED".to_owned());
        }
        info.head_sha = v.get("headRefOid").or_else(|| v.get("head_sha")).and_then(Value::as_str).map(str::to_owned).filter(|s| !s.is_empty());
        info.merge_commit = v.get("mergeCommit").and_then(|m| m.get("oid").or_else(|| m.get("sha"))).and_then(Value::as_str).or_else(|| v.get("merge_commit").and_then(Value::as_str)).map(str::to_owned).filter(|s| !s.is_empty());
        info.merge_state = v.get("mergeStateStatus").or_else(|| v.get("merge_state")).and_then(Value::as_str).map(str::to_owned).filter(|s| !s.is_empty());
        info.review_state = v.get("reviewDecision").or_else(|| v.get("review_state")).and_then(Value::as_str).map(str::to_owned).filter(|s| !s.is_empty());
        info.ci_state = v.get("ci_state").and_then(Value::as_str).map(str::to_owned).filter(|s| !s.is_empty());
        if info.ci_state.is_none() {
            if let Some(rollup) = v.get("statusCheckRollup").and_then(Value::as_array) {
                let mut any_pending = false;
                let mut any_fail = false;
                for check in rollup {
                    let conc = check.get("conclusion").and_then(Value::as_str).unwrap_or("").to_uppercase();
                    let status = check.get("status").and_then(Value::as_str).unwrap_or("").to_uppercase();
                    if conc == "FAILURE" || conc == "TIMED_OUT" || conc == "CANCELLED" || conc == "ERROR" {
                        any_fail = true;
                    } else if status != "COMPLETED" || conc.is_empty() {
                        any_pending = true;
                    }
                }
                info.ci_state = Some(if any_fail { "FAILURE" } else if any_pending { "PENDING" } else { "SUCCESS" }.to_owned());
            }
        }
        return info;
    }
    let word = out.trim().to_uppercase();
    if matches!(word.as_str(), "OPEN" | "MERGED" | "CLOSED") {
        info.state = Some(word);
    }
    info
}

pub fn poll_task_prs(store: &Store, task_id: &str) -> anyhow::Result<PrPollOut> {
    let Some(t) = store.task(task_id)? else {
        return Err(anyhow::anyhow!("task {task_id} not found"));
    };
    let home = store.data_dir();
    let ws = workspace_of(store, &t.project)?;
    let initial_rows = store.pr_tracks_for("task", task_id)?;
    for row in &initial_rows {
        if row.last_state.eq_ignore_ascii_case("MERGED") {
            continue;
        }
        if row.pr_number <= 0 {
            continue;
        }
        let repo_dir = ws.join(&row.repo);
        let gh = GhClient::for_repo(&home, &repo_dir)?;
        let slug = gh.remote.slug();
        let out = gh.gh(&["pr", "view", &row.pr_number.to_string(), "--repo", &slug, "--json", "number,url,state,title,headRefOid,mergeCommit,mergeStateStatus,reviewDecision,statusCheckRollup"])?;
        let info = parse_view(&out);
        let mut next = row.clone();
        if let Some(st) = info.state {
            next.last_state = st;
        }
        if let Some(sha) = info.head_sha {
            next.last_head_sha = sha;
        }
        if let Some(mc) = info.merge_commit {
            next.merge_commit = mc;
        }
        if let Some(ms) = info.merge_state {
            next.merge_state = ms;
        }
        if let Some(rs) = info.review_state {
            next.review_state = rs;
        }
        if let Some(ci) = info.ci_state {
            next.ci_state = ci;
        }
        next.updated_at = crate::store::now();
        store.upsert_pr_track(&next)?;
    }

    let rows = store.pr_tracks_for("task", task_id)?;
    let total = rows.len();
    let merged_rows: Vec<&PrTrackRow> = rows.iter().filter(|r| r.last_state.eq_ignore_ascii_case("MERGED")).collect();
    let closed_rows: Vec<&PrTrackRow> = rows.iter().filter(|r| r.last_state.eq_ignore_ascii_case("CLOSED") && !r.last_state.eq_ignore_ascii_case("MERGED")).collect();
    let open_count = total - merged_rows.len() - closed_rows.len();
    let all_merged = total > 0 && merged_rows.len() == total;

    let landed_pairs: Vec<(String, String)> = merged_rows.iter().map(|r| {
        let sha = if !r.merge_commit.trim().is_empty() { r.merge_commit.clone() } else if !r.last_head_sha.trim().is_empty() { r.last_head_sha.clone() } else { r.branch.clone() };
        (r.repo.clone(), sha)
    }).collect();

    if all_merged && t.close_state.is_none() {
        for (repo, sha) in &landed_pairs {
            if sha != &format!("task/{task_id}") && !sha.starts_with("task/") {
                let _ = store.set_worktree_commit(task_id, repo, sha);
            } else {
                let head = crate::project::git(&ws.join(repo), &["rev-parse", "--verify", &format!("refs/heads/task/{task_id}")]).unwrap_or_else(|_| "merged".to_owned());
                let _ = store.set_worktree_commit(task_id, repo, &head);
            }
        }
        let already = store.activities_of(task_id)?.into_iter().any(|a| a.kind == "land" && a.status.as_deref() == Some("green"));
        if !already {
            let aid = store.start_activity(task_id, "land", None)?;
            store.finish_activity(aid, 0.0, "green", None, None)?;
            let urls: Vec<&str> = rows.iter().map(|r| r.url.as_str()).collect();
            store.set_activity_result(aid, &json!({ "source": "pr_tracking", "delivery": "pull_request", "note": "landed on GitHub via pull requests", "prs": urls, "merge_commits": landed_pairs, "landed": merged_rows.iter().map(|r| &r.repo).collect::<Vec<_>>() }))?;
        }
    }

    if all_merged {
        let mut lines = vec![format!("全部 {total} 张 PR 已合并：")];
        for r in &rows {
            lines.push(format!("- {}: {} MERGED merge commit {}", r.repo, r.url, r.merge_commit));
        }
        return Ok(PrPollOut { all_merged: true, paused_closed: false, detail: lines.join("\n"), landed_pairs, prs: rows });
    }

    if !closed_rows.is_empty() {
        let detail = format!(
            "部分 PR 被外部关闭且未合并，已暂停跟踪：已合并 {} 个，被关未合并 {} 个，仍开放 {} 个\n{}",
            merged_rows.len(),
            closed_rows.len(),
            open_count,
            rows.iter().map(|r| format!("- {}: {} {}", r.repo, r.last_state, r.url)).collect::<Vec<_>>().join("\n")
        );
        let desired_key = format!("closed-unmerged:{}", closed_rows.iter().map(|r| r.pr_number.to_string()).collect::<Vec<_>>().join(","));
        let mut need_update = false;
        for r in &rows {
            if r.last_notified_key != desired_key {
                need_update = true;
            }
        }
        if need_update {
            for r in &rows {
                let mut next = r.clone();
                next.last_notified_key = desired_key.clone();
                next.updated_at = crate::store::now();
                store.upsert_pr_track(&next)?;
            }
        }
        return Ok(PrPollOut { all_merged: false, paused_closed: true, detail, landed_pairs, prs: rows });
    }

    Ok(PrPollOut { all_merged: false, paused_closed: false, detail: summary_detail(&rows), landed_pairs, prs: rows })
}

pub fn apply_task_jira_change(store: &Store, task_id: &str, new_jira: Option<String>) -> anyhow::Result<Value> {
    let Some(t) = store.task(task_id)? else {
        return Err(anyhow::anyhow!("task {task_id} not found"));
    };
    store.set_task_jira(task_id, new_jira.as_deref())?;
    let ws = workspace_of(store, &t.project)?;
    let home = store.data_dir();
    let mut updated_titles = Vec::new();
    let mut rows = store.pr_tracks_for("task", task_id)?;
    rows.extend(store.pr_tracks_for("merge", task_id)?);
    rows.sort_by_key(|r| (r.repo.clone(), r.pr_number));
    rows.dedup_by_key(|r| (r.repo.clone(), r.pr_number));
    for row in rows {
        if !row_enabled_for_pr(&row) {
            continue;
        }
        let repo_dir = ws.join(&row.repo);
        let gh = GhClient::for_repo(&home, &repo_dir)?;
        let slug = gh.remote.slug();
        let view_out = gh.gh(&["pr", "view", &row.pr_number.to_string(), "--repo", &slug, "--json", "title"])?;
        let current = serde_json::from_str::<Value>(&view_out).ok().and_then(|v| v.get("title").and_then(Value::as_str).map(str::to_owned)).unwrap_or_else(|| view_out.trim().to_owned());
        let next_title = retitle_pr(&current, new_jira.as_deref());
        if next_title != current {
            gh.gh(&["pr", "edit", &row.pr_number.to_string(), "--repo", &slug, "--title", &next_title])?;
            updated_titles.push(json!({ "repo": row.repo, "number": row.pr_number, "title": next_title }));
        }
    }
    Ok(json!({ "id": task_id, "jira": new_jira, "updated_prs": updated_titles }))
}

pub fn prs_rows_json(rows: &[PrTrackRow]) -> Value {
    Value::Array(rows.iter().map(|r| json!({
        "repo": r.repo,
        "number": r.pr_number,
        "url": r.url,
        "state": r.last_state,
        "ci_state": r.ci_state,
        "review_state": r.review_state,
        "merge_state": r.merge_state,
    })).collect())
}

pub fn prs_json_for_task(store: &Store, task_id: &str) -> Value {
    let map = store.pr_tracks_for_tasks(&[task_id.to_owned()]).unwrap_or_default();
    prs_rows_json(&map.get(task_id).cloned().unwrap_or_default())
}

pub fn bot_pr_delivery_mode(store: &Store, project: &str, owner: &str) -> String {
    store.bot_delivery_mode_in(Some(project), owner).unwrap_or_else(|_| "off".to_owned())
}

pub fn github_auth_for_round(store: &Store, home: &std::path::Path, project: &str, owner: Option<&str>, worktree: &std::path::Path) -> Option<crate::types::GithubAuthIn> {
    github_auth_for_task_round(store, home, project, None, owner, worktree)
}

pub fn github_auth_for_task_round(store: &Store, home: &std::path::Path, project: &str, task_id: Option<&str>, owner: Option<&str>, worktree: &std::path::Path) -> Option<crate::types::GithubAuthIn> {
    let owner = owner?;
    let mode = bot_pr_delivery_mode(store, project, owner);
    let tracked = task_id.is_some_and(|id| {
        let pinned = store.task_delivery_mode(id).ok().flatten().is_some_and(|m| crate::github::is_pr_delivery(&m));
        let has_rows = store.pr_tracks_for_tasks(&[id.to_owned()]).ok().and_then(|m| m.get(id).cloned()).is_some_and(|rows| !rows.is_empty());
        let task_branch = store.task(id).ok().flatten().is_some_and(|t| task_worktrees(&t).iter().any(|w| w.get("branch").and_then(Value::as_str).is_some_and(|b| b.starts_with("task/"))));
        pinned || has_rows || task_branch
    });
    if !tracked && !crate::github::is_pr_delivery(&mode) {
        return None;
    }
    let host = crate::github::origin_remote(worktree).map(|r| r.host).unwrap_or_else(|_| "github.com".to_owned());
    Some(crate::types::GithubAuthIn { token_path: crate::github::token_path(home).to_string_lossy().into_owned(), host })
}

pub fn poll_task_prs_recorded(store: &Store, task_id: &str) -> anyhow::Result<PrPollOut> {
    let t0 = std::time::Instant::now();
    let aid = store.start_activity(task_id, "pr_poll", None)?;
    match poll_task_prs(store, task_id) {
        Ok(out) => {
            if let Ok(v) = serde_json::to_value(&out) {
                store.set_activity_result(aid, &v)?;
            }
            store.finish_activity(aid, t0.elapsed().as_secs_f64(), "green", None, None)?;
            Ok(out)
        }
        Err(e) => {
            let _ = store.set_activity_reason(aid, Some(&format!("{e:#}")));
            store.finish_activity(aid, t0.elapsed().as_secs_f64(), "error", None, None)?;
            Err(e)
        }
    }
}
