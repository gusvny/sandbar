#![allow(unreachable_pub)]
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::github::{GhClient, credential_helper_env};
use crate::pr_events::pr_comment_marker;
use crate::pr_tracking::pr_title;
use crate::store::{PrTrackRow, Store};
use crate::types::RepoTarget;

pub const OWNER_MERGE: &str = "merge";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergeBatchPublishIn {
    pub task: String,
    pub commits: BTreeMap<String, String>,
    pub base_branches: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergeBatchPublishOut {
    pub enabled: bool,
    pub status: String,
    pub detail: String,
    pub prs: Vec<PrTrackRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchWorktreesIn {
    pub task: String,
    pub repos: Vec<RepoTarget>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteCleanupIn {
    pub task: String,
    pub owner_kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteCleanupOut {
    pub deleted: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotAlignIn {
    pub task: String,
    pub branch: String,
    pub repos: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotAlignOut {
    pub aligned: Vec<String>,
    pub warnings: Vec<String>,
}

pub fn merge_batch_mode_pinned(store: &Store, task_id: &str) -> anyhow::Result<bool> {
    let pinned = store.task_delivery_mode(task_id)?.is_some_and(|m| m == "merge-pr");
    let tracked = !store.pr_tracks_for(OWNER_MERGE, task_id)?.is_empty();
    Ok(pinned || tracked)
}

fn workspace_path(store: &Store, project: &str) -> anyhow::Result<PathBuf> {
    let p = store.project(project)?.ok_or_else(|| anyhow::anyhow!("project {project} not found"))?;
    Ok(PathBuf::from(p.workspace))
}

fn is_ancestor(repo_dir: &Path, older: &str, newer: &str) -> bool {
    crate::project::git(repo_dir, &["merge-base", "--is-ancestor", older, newer]).is_ok()
}

fn fetch_ref(gh: &GhClient, repo_dir: &Path, branch: &str) -> anyhow::Result<()> {
    let out = gh.run_raw("git", &["fetch", "origin", branch], &credential_helper_env())?;
    anyhow::ensure!(out.status == 0, "git fetch origin {branch} failed: {}", gh.scrub(out.stderr.trim()));
    crate::project::git(repo_dir, &["rev-parse", "--verify", &format!("origin/{branch}")])?;
    Ok(())
}

fn member_lines(store: &Store, ws: &Path, t: &crate::store::TaskRow) -> String {
    let members = crate::api::merges::carried_tasks(ws, store, &t.worktrees).unwrap_or_default();
    let mut lines = Vec::new();
    if members.is_empty() {
        lines.push(format!("- 合并票成员见来源分支与候选提交：{}", t.id));
    }
    for m in members {
        let prs = store.pr_tracks_for("task", &m.id).unwrap_or_default();
        let links: Vec<String> = prs.iter().filter(|p| p.pr_number > 0).map(|p| p.url.clone()).collect();
        if links.is_empty() {
            lines.push(format!("- 成员任务 {}：{}", m.id, m.title));
        } else {
            lines.push(format!("- 成员任务 {}：{}（原任务 PR：{}）", m.id, m.title, links.join("，")));
        }
    }
    lines.join("\n")
}

fn row_open_for_batch(r: &PrTrackRow) -> bool {
    r.pr_number > 0 && !r.last_state.eq_ignore_ascii_case("MERGED") && !r.last_state.eq_ignore_ascii_case("CLOSED")
}

pub fn publish_merge_batch_prs(store: &Store, input: &MergeBatchPublishIn) -> anyhow::Result<MergeBatchPublishOut> {
    let task_id = input.task.as_str();
    if !merge_batch_mode_pinned(store, task_id)? {
        return Ok(MergeBatchPublishOut { enabled: false, status: "disabled".into(), detail: "delivery_mode 未 pin 为 merge-pr".into(), prs: Vec::new() });
    }
    let t = store.task(task_id)?.ok_or_else(|| anyhow::anyhow!("task {task_id} not found"))?;
    let ws = workspace_path(store, &t.project)?;
    let home = store.data_dir();
    let branch = format!("pr-batch/{task_id}");
    let jira = store.task_jira(task_id)?;
    let title = pr_title(jira.as_deref(), &t.title);
    let members = member_lines(store, &ws, &t);
    let marker = pr_comment_marker(task_id, "batch");
    let mut push_blocked: Option<String> = None;
    let mut skipped = Vec::new();
    let mut new_link_needed = false;

    for (repo, candidate) in &input.commits {
        let base = input.base_branches.get(repo).cloned().unwrap_or_else(|| "main".to_owned());
        if let Some(existing) = store.pr_track_for_repo(OWNER_MERGE, task_id, repo)? {
            if row_open_for_batch(&existing) {
                continue;
            }
        }
        let repo_dir = ws.join(repo);
        let gh = match GhClient::for_repo(&home, &repo_dir) {
            Ok(g) => g,
            Err(e) => {
                push_blocked = Some(format!("仓库 {repo} 缺少可用的 origin 或 GitHub 凭证配置（绝不退回本地合并 main）: {e:#}"));
                break;
            }
        };
        if let Err(e) = fetch_ref(&gh, &repo_dir, &base) {
            push_blocked = Some(format!("仓库 {repo} 获取 origin/{base} 失败（绝不退回本地合并 main）: {e:#}"));
            break;
        }
        let base_sha = match crate::project::git(&repo_dir, &["rev-parse", "--verify", &format!("origin/{base}")]) {
            Ok(s) => s.trim().to_owned(),
            Err(e) => {
                push_blocked = Some(format!("仓库 {repo} 无法解析 origin/{base}: {e:#}"));
                break;
            }
        };
        if let Err(e) = crate::project::git(&repo_dir, &["rev-parse", "--verify", &format!("{candidate}^{{commit}}")]) {
            push_blocked = Some(format!("仓库 {repo} pin 住的候选提交 {candidate} 在本地不存在: {e:#}"));
            break;
        }
        let commit_count = crate::project::git(&repo_dir, &["rev-list", "--count", &format!("{base_sha}..{candidate}")]).unwrap_or_default();
        let diff_names = crate::project::git(&repo_dir, &["diff", "--name-only", &base_sha, candidate]).unwrap_or_default();
        if commit_count.trim() == "0" || diff_names.trim().is_empty() {
            skipped.push(repo.clone());
            continue;
        }
        let remote_head = match gh.remote_branch_sha(&branch) {
            Ok(v) => v,
            Err(e) => {
                push_blocked = Some(format!("仓库 {repo} 查询远端批次分支 {branch} 失败: {e:#}"));
                break;
            }
        };
        let mut head_for_row = candidate.clone();
        match remote_head.as_deref() {
            None => {
                if let Err(e) = gh.push_commit(candidate, &branch) {
                    push_blocked = Some(format!("仓库 {repo} 推送 pin 候选提交到 {branch} 失败（未强推）: {e:#}"));
                    break;
                }
            }
            Some(r) if r == candidate => {}
            Some(r) if is_ancestor(&repo_dir, r, candidate) => {
                if let Err(e) = gh.push_commit(candidate, &branch) {
                    push_blocked = Some(format!("仓库 {repo} 快进推送批次分支 {branch} 失败（未强推）: {e:#}"));
                    break;
                }
            }
            Some(r) if is_ancestor(&repo_dir, candidate, r) => {
                head_for_row = r.to_owned();
            }
            Some(r) => {
                push_blocked = Some(format!("仓库 {repo} 远端 {branch}（{r}）与 pin 候选提交 {candidate} 分叉，拒绝覆盖外部提交"));
                break;
            }
        }
        if let Err(e) = crate::project::git(&repo_dir, &["update-ref", &format!("refs/heads/{branch}"), &head_for_row]) {
            push_blocked = Some(format!("仓库 {repo} 更新本地批次分支引用失败: {e:#}"));
            break;
        }
        let slug = gh.remote.slug();
        let list_out = match gh.gh(&["pr", "list", "--repo", &slug, "--head", &branch, "--state", "open", "--limit", "10", "--json", "number,url"]) {
            Ok(out) => out,
            Err(e) => {
                push_blocked = Some(format!("仓库 {repo} 查询 {branch} 的已有 open PR 失败: {e:#}"));
                break;
            }
        };
        let found = parse_open_prs(&list_out).into_iter().next();
        let (number, url) = match found {
            Some((n, u)) => (if n > 0 { n } else { pr_number_from_url(&u) }, u),
            None => {
                let body = format!("本批次合并票 {task_id}（{}）通过 GitHub 批次 PR 交付。\n\n包含的成员任务与原 PR：\n\n{members}\n\n{marker}", t.title);
                match gh.gh(&["pr", "create", "--repo", &slug, "--base", &base, "--head", &branch, "--title", &title, "--body", &body]) {
                    Ok(out) => {
                        let url = out.lines().map(str::trim).rev().find(|l| !l.is_empty()).unwrap_or("").to_owned();
                        (pr_number_from_url(&url), url)
                    }
                    Err(e) => {
                        push_blocked = Some(format!("仓库 {repo} 创建批次 PR（{branch} -> {base}）失败: {e:#}"));
                        break;
                    }
                }
            }
        };
        if number <= 0 || url.is_empty() {
            push_blocked = Some(format!("仓库 {repo} 开批次 PR 后未得到有效编号或链接（{number} {url}）"));
            break;
        }
        let row = PrTrackRow {
            owner_kind: OWNER_MERGE.to_owned(),
            owner_id: task_id.to_owned(),
            repo: repo.clone(),
            branch: branch.clone(),
            jira: jira.clone(),
            pr_number: number,
            url: url.clone(),
            base_branch: base.clone(),
            last_head_sha: head_for_row,
            last_state: "OPEN".to_owned(),
            own_comment_ids: "[]".to_owned(),
            handled_review_ids: "[]".to_owned(),
            auto_rounds: 0,
            last_notified_key: String::new(),
            updated_at: crate::store::now(),
            title: title.clone(),
            base_body: members.clone(),
            body_linked: false,
            merge_commit: String::new(),
            ci_state: String::new(),
            review_state: String::new(),
            merge_state: String::new(),
            last_event_key: String::new(),
        };
        store.upsert_pr_track(&row)?;
        new_link_needed = true;
    }

    let rows_now = store.pr_tracks_for(OWNER_MERGE, task_id)?;
    let linkable: Vec<PrTrackRow> = rows_now.iter().filter(|r| r.pr_number > 0 && !r.last_state.eq_ignore_ascii_case("MERGED")).cloned().collect();
    for row in linkable.iter().filter(|r| new_link_needed || !r.body_linked) {
        let siblings: Vec<String> = linkable.iter().filter(|o| o.pr_number != row.pr_number).map(|o| format!("- {}: {}", o.repo, o.url)).collect();
        let sibling_block = if siblings.is_empty() { "本次批次仅涉及此仓库。".to_owned() } else { format!("本次跨仓批次 PR 互链（共 {} 张）：\n{}", linkable.len(), siblings.join("\n")) };
        let body = format!("批次分支 `{branch}`\n\n{sibling_block}\n\n成员与原任务 PR：\n{}\n\n{marker}", member_lines(store, &ws, &t));
        let repo_dir = ws.join(&row.repo);
        let gh = GhClient::for_repo(&home, &repo_dir)?;
        let slug = gh.remote.slug();
        gh.gh(&["pr", "edit", &row.pr_number.to_string(), "--repo", &slug, "--body", &body])?;
        let mut updated = row.clone();
        updated.body_linked = true;
        updated.updated_at = crate::store::now();
        store.upsert_pr_track(&updated)?;
    }

    store.close_round_slots(task_id, "pr-tracking")?;
    let prs = store.pr_tracks_for(OWNER_MERGE, task_id)?;
    if let Some(reason) = push_blocked {
        return Ok(MergeBatchPublishOut { enabled: true, status: "push_rejected".into(), detail: format!("{reason}\n可在人工处理后 continue 重试发布，绝不会退回本地合并 main。"), prs });
    }
    if prs.is_empty() {
        let skipped_text = if skipped.is_empty() { "无".to_owned() } else { skipped.join(", ") };
        return Ok(MergeBatchPublishOut { enabled: true, status: "no_diff".into(), detail: format!("候选提交相对 origin 目标分支均无实际差异，未开空 PR（跳过: {skipped_text}）；请人工核对批次状态。"), prs });
    }
    Ok(MergeBatchPublishOut { enabled: true, status: "ok".into(), detail: format!("GitHub 批次 PR 已就绪（{} 张，分支 {}）", prs.len(), branch), prs })
}

fn parse_open_prs(out: &str) -> Vec<(i64, String)> {
    if let Ok(v) = serde_json::from_str::<Value>(out) {
        if let Some(arr) = v.as_array() {
            return arr.iter().map(|item| {
                let num = item.get("number").and_then(|n| n.as_i64().or_else(|| n.as_str()?.parse().ok())).unwrap_or(0);
                let url = item.get("url").and_then(Value::as_str).unwrap_or("").to_owned();
                (num, url)
            }).collect();
        }
    }
    Vec::new()
}

fn pr_number_from_url(url: &str) -> i64 {
    url.trim_end_matches('/').rsplit('/').next().and_then(|s| s.split('?').next().unwrap_or(s).parse::<i64>().ok()).unwrap_or(0)
}

fn batch_worktree_path(repo_target: &RepoTarget, task_id: &str) -> PathBuf {
    let wt = PathBuf::from(&repo_target.worktree);
    let task_dir = wt.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from(&repo_target.worktree));
    task_dir.join("batch-pr").join(format!("{task_id}-{}", repo_target.id))
}

fn branch_checked_out_worktree(repo_dir: &Path, branch: &str) -> Option<PathBuf> {
    let want = format!("branch refs/heads/{branch}");
    let out = crate::project::git(repo_dir, &["worktree", "list", "--porcelain"]).ok()?;
    let mut cur: Option<PathBuf> = None;
    for line in out.lines() {
        if let Some(rest) = line.strip_prefix("worktree ") {
            cur = Some(PathBuf::from(rest));
        } else if line == want {
            return cur;
        } else if line.is_empty() {
            cur = None;
        }
    }
    None
}

pub fn prepare_batch_worktrees(store: &Store, input: &BatchWorktreesIn) -> anyhow::Result<BTreeMap<String, String>> {
    let t = store.task(&input.task)?.ok_or_else(|| anyhow::anyhow!("task {} not found", input.task))?;
    let ws = workspace_path(store, &t.project)?;
    let home = store.data_dir();
    let mut out = BTreeMap::new();
    for target in &input.repos {
        let Some(row) = store.pr_track_for_repo(OWNER_MERGE, &input.task, &target.id)? else { continue };
        if !row_open_for_batch(&row) {
            continue;
        }
        let branch = row.branch.clone();
        let repo_dir = ws.join(&target.id);
        let gh = GhClient::for_repo(&home, &repo_dir)?;
        let _ = gh.run_raw("git", &["fetch", "origin", &branch], &credential_helper_env());
        let remote_sha = gh.remote_branch_sha(&branch)?;
        let wt = batch_worktree_path(target, &input.task);
        let _ = crate::project::git(&repo_dir, &["worktree", "prune"]);
        let local_ref = crate::project::git(&repo_dir, &["rev-parse", "--verify", &format!("refs/heads/{branch}")]).ok().map(|s| s.trim().to_owned());
        if !wt.join(".git").exists() {
            if let Some(other) = branch_checked_out_worktree(&repo_dir, &branch) {
                if other != wt {
                    anyhow::bail!("batch branch {branch} is already checked out at {}", other.display());
                }
            }
            if local_ref.is_none() {
                let start = remote_sha.as_deref().unwrap_or(&row.last_head_sha);
                crate::project::git(&repo_dir, &["branch", &branch, start])?;
            }
            let wt_str = wt.to_string_lossy().into_owned();
            crate::project::git(&repo_dir, &["worktree", "add", &wt_str, &branch])?;
        } else {
            let dirty = crate::project::git(&wt, &["status", "--porcelain"]).unwrap_or_default();
            if dirty.trim().is_empty() {
                crate::project::git(&wt, &["checkout", &branch])?;
            }
        }
        if let Some(rsha) = remote_sha.as_deref() {
            let _ = crate::project::git(&wt, &["merge", "--ff-only", rsha]);
        }
        out.insert(target.id.clone(), wt.to_string_lossy().into_owned());
    }
    Ok(out)
}

pub fn cleanup_remote_pr_branches(store: &Store, input: &RemoteCleanupIn) -> RemoteCleanupOut {
    let owner_kind = crate::pr_events::owner_kind_or_default(&input.owner_kind);
    let mut out = RemoteCleanupOut { deleted: Vec::new(), warnings: Vec::new() };
    let Ok(t) = store.task(&input.task) else {
        out.warnings.push(format!("task {} lookup failed", input.task));
        return out;
    };
    let Some(t) = t else { return out };
    let Ok(ws) = workspace_path(store, &t.project) else {
        out.warnings.push(format!("project {} workspace lookup failed", t.project));
        return out;
    };
    let rows = store.pr_tracks_for(owner_kind, &input.task).unwrap_or_default();
    let mut branches = BTreeSet::new();
    for r in rows {
        if r.branch.starts_with("task/") || r.branch.starts_with("pr-batch/") {
            branches.insert((r.repo, r.branch));
        }
    }
    for (repo, branch) in branches {
        let repo_dir = ws.join(&repo);
        let Ok(gh) = GhClient::for_repo(&store.data_dir(), &repo_dir) else {
            out.warnings.push(format!("仓库 {repo} 远端分支清理跳过：origin 或凭证不可用"));
            continue;
        };
        match gh.remote_branch_sha(&branch) {
            Ok(None) => {}
            Ok(Some(_)) => match gh.delete_pr_branch(&branch) {
                Ok(_) => out.deleted.push(format!("{repo}:{branch}")),
                Err(e) => out.warnings.push(format!("远端批次/任务分支 {branch} 删除失败（不阻断关票）: {e:#}")),
            },
            Err(e) => out.warnings.push(format!("远端分支 {branch} 查询失败（不阻断关票）: {e:#}")),
        }
    }
    if !out.warnings.is_empty() {
        let _ = store.append_note(&input.task, "sandbar", &format!("远端 PR 分支清理提示（不阻断关票）：\n- {}", out.warnings.join("\n- ")));
    }
    out
}

pub fn align_bot_branch_after_merge(store: &Store, input: &BotAlignIn) -> BotAlignOut {
    let mut out = BotAlignOut { aligned: Vec::new(), warnings: Vec::new() };
    if !input.branch.starts_with("bot/") {
        out.warnings.push(format!("拒绝将非 bot 分支 {} 作为本地对齐目标", input.branch));
        return out;
    }
    let Ok(Some(t)) = store.task(&input.task) else {
        out.warnings.push(format!("task {} lookup failed", input.task));
        return out;
    };
    let Ok(ws) = workspace_path(store, &t.project) else {
        out.warnings.push(format!("project {} workspace lookup failed", t.project));
        return out;
    };
    let rows = store.pr_tracks_for(OWNER_MERGE, &input.task).unwrap_or_default();
    let by_repo: HashMap<&str, &PrTrackRow> = rows.iter().map(|r| (r.repo.as_str(), r)).collect();
    for repo in &input.repos {
        let Some(row) = by_repo.get(repo.as_str()).copied() else { continue };
        let base = if row.base_branch.trim().is_empty() { "main" } else { row.base_branch.as_str() };
        let repo_dir = ws.join(repo);
        let Ok(gh) = GhClient::for_repo(&store.data_dir(), &repo_dir) else {
            out.warnings.push(format!("{repo}: 缺少 origin 或凭证，未自动对齐 {}，保留现场供下次 landing 处理", input.branch));
            continue;
        };
        if let Err(e) = fetch_ref(&gh, &repo_dir, base) {
            out.warnings.push(format!("{repo}: git fetch origin {base} 失败（保留现场）: {e:#}"));
            continue;
        }
        let origin_ref = format!("origin/{base}");
        let Ok(bot_tip) = crate::project::git(&repo_dir, &["rev-parse", "--verify", &format!("refs/heads/{}", input.branch)]) else {
            out.warnings.push(format!("{repo}: 本地分支 {} 不存在，跳过对齐", input.branch));
            continue;
        };
        let bot_tip = bot_tip.trim().to_owned();
        if let Some(checked) = branch_checked_out_worktree(&repo_dir, &input.branch) {
            out.warnings.push(format!("{repo}: {} 正被 worktree {} 占用，跳过指针对齐（保留现场）", input.branch, checked.display()));
            continue;
        }
        let tree = match crate::project::git(&repo_dir, &["merge-tree", "--write-tree", &bot_tip, &origin_ref]) {
            Ok(out) => out.lines().next().unwrap_or("").trim().to_owned(),
            Err(e) => {
                out.warnings.push(format!("{repo}: merge-tree 合并 {} 与 {origin_ref} 有冲突，保留现场交由下次 landing rebase 处理: {e:#}", input.branch));
                continue;
            }
        };
        if tree.is_empty() {
            out.warnings.push(format!("{repo}: merge-tree 未给出有效 tree，跳过对齐"));
            continue;
        }
        let msg = format!("align {} with {origin_ref} after GitHub batch PR merge {}", input.branch, input.task);
        let Ok(new_commit) = crate::project::git(&repo_dir, &["commit-tree", &tree, "-p", &bot_tip, "-p", &origin_ref, "-m", &msg]) else {
            out.warnings.push(format!("{repo}: commit-tree 失败，跳过对齐"));
            continue;
        };
        let new_commit = new_commit.trim().to_owned();
        if crate::project::git(&repo_dir, &["update-ref", &format!("refs/heads/{}", input.branch), &new_commit, &bot_tip]).is_err() {
            out.warnings.push(format!("{repo}: CAS 更新 {} 失败（期间分支已移动），保留现场", input.branch));
            continue;
        }
        out.aligned.push(repo.clone());
        if let Some(wt) = branch_checked_out_worktree(&repo_dir, &row.branch) {
            let target_str = wt.to_string_lossy().into_owned();
            let _ = crate::project::git(&repo_dir, &["worktree", "remove", "--force", &target_str]);
            if wt.exists() {
                let _ = std::fs::remove_dir_all(&wt);
            }
        }
        let _ = crate::project::git(&repo_dir, &["worktree", "prune"]);
        let _ = crate::project::git(&repo_dir, &["update-ref", "-d", &format!("refs/heads/{}", row.branch)]);
    }
    if !out.warnings.is_empty() {
        let _ = store.append_note(&input.task, "sandbar", &format!("本地 {} 对齐提示（未强改分支，现场保留）：\n- {}", input.branch, out.warnings.join("\n- ")));
    }
    out
}
