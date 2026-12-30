use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::events::EventLog;
use crate::github::GhClient;
use crate::pr_tracking::prs_rows_json;
use crate::store::{PrTrackRow, Store};

pub const MAX_PR_AUTO_ROUNDS: i64 = 8;
pub const MAX_OWN_COMMENT_IDS: usize = 500;
pub const MAX_PR_LOG_TAIL_BYTES: usize = 64 * 1024;
const LOG_TAIL_BUDGET_BYTES: usize = 48 * 1024;
const PR_COMMENT_TAG: &str = "<!-- sandbar-pr";
const FAILURE_CONCLUSIONS: [&str; 5] = ["FAILURE", "TIMED_OUT", "CANCELLED", "ERROR", "STARTUP_FAILURE"];

pub fn default_owner_kind() -> String {
    "task".to_owned()
}

pub fn owner_kind_or_default(kind: &str) -> &str {
    if kind.trim().is_empty() { "task" } else { kind }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrTrackStepIn {
    pub task: String,
    pub round: i64,
    #[serde(default = "default_owner_kind")]
    pub owner_kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrTrackStepOut {
    pub all_merged: bool,
    pub paused_closed: bool,
    pub action: String,
    pub rework_kind: String,
    pub prompt: String,
    pub detail: String,
    pub event_key: String,
    pub landed_pairs: Vec<(String, String)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrAfterRoundIn {
    pub task: String,
    #[serde(default = "default_owner_kind")]
    pub owner_kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrSyncOut {
    pub pushed: Vec<String>,
    pub already_synced: Vec<String>,
    pub non_fast_forward: Vec<String>,
    pub detail: String,
    pub nff_prompt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrResumeIn {
    pub task: String,
    pub round: i64,
    pub instruction: Option<String>,
    #[serde(default = "default_owner_kind")]
    pub owner_kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrResumeOut {
    pub prompt: String,
    pub detail: String,
}

pub fn pr_comment_marker(task_id: &str, round_id: &str) -> String {
    format!("<!-- sandbar-pr owner={task_id} round={round_id} -->")
}

pub fn comment_with_marker(body: &str, task_id: &str, round_id: &str) -> String {
    format!("{}\n\n{}", body.trim_end(), pr_comment_marker(task_id, round_id))
}

pub fn merge_own_comment_id(row: &mut PrTrackRow, id: i64) {
    let mut arr: Vec<Value> = serde_json::from_str::<Value>(&row.own_comment_ids).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default();
    if !arr.iter().any(|v| id_from_value(v).as_deref() == Some(&id.to_string())) {
        arr.push(json!(id));
    }
    if arr.len() > MAX_OWN_COMMENT_IDS {
        arr = arr.split_off(arr.len() - MAX_OWN_COMMENT_IDS);
    }
    row.own_comment_ids = Value::Array(arr).to_string();
}

pub fn post_and_record_own_comment(store: &Store, gh: &GhClient, row: &mut PrTrackRow, task_id: &str, round_id: &str, body: &str) -> anyhow::Result<Option<i64>> {
    let marked = comment_with_marker(body, task_id, round_id);
    let slug = gh.remote.slug();
    let path = format!("repos/{slug}/issues/{}/comments", row.pr_number);
    let field = format!("body={marked}");
    let out = gh.gh_retry(&["api", "-X", "POST", &path, "--raw-field", &field])?;
    let v: Value = serde_json::from_str(&out).context("comment create response was not JSON")?;
    let id = v.get("databaseId").or_else(|| v.get("id")).and_then(|n| n.as_i64());
    if let Some(id) = id {
        merge_own_comment_id(row, id);
        row.updated_at = crate::store::now();
        store.upsert_pr_track(row)?;
    }
    Ok(id)
}

pub fn replace_tracked_pr(store: &Store, task_id: &str, repo: &str, new_pr_number: i64, new_url: &str) -> anyhow::Result<()> {
    replace_tracked_pr_for(store, "task", task_id, repo, new_pr_number, new_url)
}

pub fn replace_tracked_pr_for(store: &Store, owner_kind: &str, task_id: &str, repo: &str, new_pr_number: i64, new_url: &str) -> anyhow::Result<()> {
    if let Some(mut row) = store.pr_track_for_repo(owner_kind, task_id, repo)? {
        row.pr_number = new_pr_number;
        row.url = new_url.to_owned();
        row.last_state = "OPEN".to_owned();
        row.last_event_key.clear();
        row.updated_at = crate::store::now();
        store.upsert_pr_track(&row)?;
    }
    Ok(())
}

#[derive(Debug, Clone)]
struct CheckInfo {
    name: String,
    conclusion: String,
    status: String,
    run_id: Option<String>,
}

#[derive(Debug, Clone)]
struct ViewData {
    state: String,
    head_sha: String,
    merge_commit: String,
    merge_state: String,
    mergeable: String,
    review_decision: String,
    title: String,
    checks: Vec<CheckInfo>,
    ci_state_text: Option<String>,
}

#[derive(Debug, Clone)]
struct FeedbackItem {
    tag: String,
    body: String,
    author: String,
    path: Option<String>,
    line: Option<i64>,
}

#[derive(Debug, Clone)]
struct Signals {
    failed_checks: Vec<(String, String)>,
    any_pending: bool,
    logs: Vec<String>,
    feedback: Vec<FeedbackItem>,
    conflict: bool,
    fallback_changes: bool,
    merge_state: String,
    head_sha: String,
}

impl Signals {
    fn actionable(&self) -> bool {
        self.conflict || (!self.failed_checks.is_empty() && !self.any_pending) || !self.feedback.is_empty() || self.fallback_changes
    }

    fn event_key(&self) -> Option<String> {
        if !self.actionable() {
            return None;
        }
        let mut tokens: Vec<String> = Vec::new();
        for (name, conc) in &self.failed_checks {
            if !self.any_pending {
                tokens.push(format!("check:{name}={conc}"));
            }
        }
        for f in &self.feedback {
            tokens.push(f.tag.clone());
        }
        if self.conflict {
            tokens.push("merge:CONFLICT".to_owned());
        }
        if self.fallback_changes {
            tokens.push("decision:CHANGES_REQUESTED".to_owned());
        }
        tokens.sort();
        tokens.dedup();
        Some(sha256_hex(&format!("{}\n{}\n{}\n{}", self.head_sha, tokens.join("|"), self.merge_state, if self.conflict { "dirty" } else { "ok" })))
    }
}

fn sha256_hex(s: &str) -> String {
    let d = ring::digest::digest(&ring::digest::SHA256, s.as_bytes());
    d.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

fn id_from_value(v: &Value) -> Option<String> {
    match v {
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

fn item_id(item: &Value) -> Option<String> {
    item.get("databaseId").or_else(|| item.get("id")).and_then(id_from_value)
}

fn json_id_set(raw: &str) -> HashSet<String> {
    serde_json::from_str::<Value>(raw).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default().iter().filter_map(id_from_value).collect()
}

fn mark_handled(row: &mut PrTrackRow, tags: &[String]) {
    if tags.is_empty() {
        return;
    }
    let mut arr: Vec<Value> = serde_json::from_str::<Value>(&row.handled_review_ids).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default();
    for t in tags {
        if !arr.iter().any(|v| v.as_str() == Some(t.as_str())) {
            arr.push(json!(t));
        }
    }
    if arr.len() > 4000 {
        arr = arr.split_off(arr.len() - 4000);
    }
    row.handled_review_ids = Value::Array(arr).to_string();
}

fn comment_is_own_or_handled(item: &Value, own: &HashSet<String>, handled: &HashSet<String>) -> bool {
    let body = item.get("body").and_then(Value::as_str).unwrap_or("");
    if body.contains(PR_COMMENT_TAG) || body.trim().is_empty() {
        return true;
    }
    if item.get("is_resolved").and_then(Value::as_bool) == Some(true) || item.get("resolved").and_then(Value::as_bool) == Some(true) {
        return true;
    }
    if let Some(id) = item_id(item) {
        if own.contains(&id) || handled.contains(&id) || handled.contains(&format!("c:{id}")) || handled.contains(&format!("i:{id}")) {
            return true;
        }
    }
    false
}

fn review_is_own_or_handled(item: &Value, own: &HashSet<String>, handled: &HashSet<String>) -> bool {
    let body = item.get("body").and_then(Value::as_str).unwrap_or("");
    if body.contains(PR_COMMENT_TAG) {
        return true;
    }
    if let Some(id) = item_id(item) {
        if own.contains(&id) || handled.contains(&id) || handled.contains(&format!("r:{id}")) {
            return true;
        }
    }
    false
}

fn parse_api_array(out: &str, what: &str) -> anyhow::Result<Vec<Value>> {
    let v: Value = serde_json::from_str(out).with_context(|| format!("{what} response was not valid JSON"))?;
    v.as_array().cloned().context(format!("{what} response was not a JSON array"))
}

fn parse_view_data(out: &str) -> anyhow::Result<ViewData> {
    let v: Value = serde_json::from_str(out).context("pr view response was not JSON")?;
    let mut state = v.get("state").and_then(Value::as_str).unwrap_or("OPEN").to_uppercase();
    if state == "CLOSED" && v.get("merged").and_then(Value::as_bool).unwrap_or(false) {
        state = "MERGED".to_owned();
    }
    let head_sha = v.get("headRefOid").or_else(|| v.get("head_sha")).and_then(Value::as_str).unwrap_or("").to_owned();
    let merge_commit = v.get("mergeCommit").and_then(|m| m.get("oid").or_else(|| m.get("sha"))).and_then(Value::as_str)
        .or_else(|| v.get("merge_commit").and_then(Value::as_str)).unwrap_or("").to_owned();
    let merge_state = v.get("mergeStateStatus").or_else(|| v.get("merge_state")).and_then(Value::as_str).unwrap_or("").to_uppercase();
    let mergeable = v.get("mergeable").and_then(Value::as_str).unwrap_or("").to_uppercase();
    let review_decision = v.get("reviewDecision").or_else(|| v.get("review_state")).and_then(Value::as_str).unwrap_or("").to_uppercase();
    let title = v.get("title").and_then(Value::as_str).unwrap_or("").to_owned();
    let mut checks = Vec::new();
    if let Some(arr) = v.get("statusCheckRollup").and_then(Value::as_array) {
        for c in arr {
            let name = c.get("name").or_else(|| c.get("context")).and_then(Value::as_str).unwrap_or("check").to_owned();
            let conclusion = c.get("conclusion").and_then(Value::as_str).unwrap_or("").to_uppercase();
            let cstate = c.get("state").and_then(Value::as_str).unwrap_or("").to_uppercase();
            let status = c.get("status").and_then(Value::as_str).unwrap_or("").to_uppercase();
            let effective_conc = if conclusion.is_empty() && FAILURE_CONCLUSIONS.contains(&cstate.as_str()) { cstate.clone() } else { conclusion };
            let run_id = run_id_of(&c);
            checks.push(CheckInfo { name, conclusion: effective_conc, status, run_id });
        }
    }
    let ci_state_text = v.get("ci_state").and_then(Value::as_str).map(|s| s.to_uppercase());
    Ok(ViewData { state, head_sha, merge_commit, merge_state, mergeable, review_decision, title, checks, ci_state_text })
}

fn run_id_of(c: &Value) -> Option<String> {
    for key in ["detailsUrl", "url", "targetUrl"] {
        if let Some(u) = c.get(key).and_then(Value::as_str) {
            if let Some(idx) = u.find("/runs/") {
                let tail = &u[idx + 6..];
                let digits: String = tail.chars().take_while(|ch| ch.is_ascii_digit()).collect();
                if !digits.is_empty() {
                    return Some(digits);
                }
            }
        }
    }
    c.get("run_id").or_else(|| c.get("runId")).and_then(|v| v.as_i64().map(|n| n.to_string()).or_else(|| v.as_str().map(str::to_owned)))
}

fn is_check_failure(c: &CheckInfo) -> bool {
    FAILURE_CONCLUSIONS.contains(&c.conclusion.as_str())
}

fn is_check_pending(c: &CheckInfo) -> bool {
    if is_check_failure(c) {
        return false;
    }
    matches!(c.status.as_str(), "QUEUED" | "IN_PROGRESS" | "PENDING" | "WAITING" | "REQUESTED")
        || (c.status != "COMPLETED" && c.conclusion.is_empty())
}

fn tail_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_owned();
    }
    let mut start = s.len() - max_bytes;
    while start < s.len() && !s.is_char_boundary(start) {
        start += 1;
    }
    s[start..].to_owned()
}

fn fetch_signals(gh: &GhClient, row: &PrTrackRow, view: &ViewData) -> anyhow::Result<Signals> {
    let own = json_id_set(&row.own_comment_ids);
    let handled = json_id_set(&row.handled_review_ids);
    let slug = gh.remote.slug();
    let num = row.pr_number.to_string();

    let mut failed_checks = Vec::new();
    for c in &view.checks {
        if is_check_failure(c) {
            failed_checks.push((c.name.clone(), c.conclusion.clone()));
        }
    }
    let mut any_pending = view.checks.iter().any(is_check_pending);
    if view.checks.is_empty() {
        if view.ci_state_text.as_deref() == Some("PENDING") {
            any_pending = true;
        }
        if view.ci_state_text.as_deref() == Some("FAILURE") && failed_checks.is_empty() {
            failed_checks.push(("ci".to_owned(), "FAILURE".to_owned()));
        }
    }

    let mut logs = Vec::new();
    for c in view.checks.iter().filter(|c| is_check_failure(c)).take(8) {
        let raw_log = if let Some(run_id) = &c.run_id {
            gh.gh_retry(&["run", "view", run_id, "--repo", &slug, "--log-failed"]).unwrap_or_else(|e| format!("(log fetch failed: {e})"))
        } else {
            format!("check {} ended with conclusion {}", c.name, c.conclusion)
        };
        logs.push(format!("--- {} ({}) ---\n{}", c.name, c.conclusion, gh.scrub(&raw_log)));
    }

    let reviews_path = format!("repos/{slug}/pulls/{num}/reviews");
    let reviews_out = gh.gh_retry(&["api", &reviews_path]).context("fetching PR reviews failed")?;
    let reviews = parse_api_array(&reviews_out, "reviews")?;
    let issue_path = format!("repos/{slug}/issues/{num}/comments");
    let issue_out = gh.gh_retry(&["api", &issue_path]).context("fetching issue comments failed")?;
    let issue_comments = parse_api_array(&issue_out, "issue comments")?;
    let line_path = format!("repos/{slug}/pulls/{num}/comments");
    let line_out = gh.gh_retry(&["api", &line_path]).context("fetching review threads failed")?;
    let line_comments = parse_api_array(&line_out, "review comments")?;

    let mut feedback = Vec::new();
    let mut has_changes_review = false;
    for r in &reviews {
        if review_is_own_or_handled(r, &own, &handled) {
            continue;
        }
        let state = r.get("state").and_then(Value::as_str).unwrap_or("").to_uppercase();
        if state == "DISMISSED" {
            continue;
        }
        let body = r.get("body").and_then(Value::as_str).unwrap_or("");
        if state == "CHANGES_REQUESTED" {
            has_changes_review = true;
            feedback.push(FeedbackItem {
                tag: format!("r:{}:changes", item_id(r).unwrap_or_default()),
                body: if body.trim().is_empty() { "Reviewer requested changes (CHANGES_REQUESTED).".to_owned() } else { format!("CHANGES_REQUESTED: {body}") },
                author: author_login(r),
                path: None,
                line: None,
            });
        } else if !body.trim().is_empty() {
            feedback.push(FeedbackItem {
                tag: format!("r:{}", item_id(r).unwrap_or_default()),
                body: body.to_owned(),
                author: author_login(r),
                path: None,
                line: None,
            });
        }
    }
    for c in &issue_comments {
        if comment_is_own_or_handled(c, &own, &handled) {
            continue;
        }
        let body = c.get("body").and_then(Value::as_str).unwrap_or("");
        feedback.push(FeedbackItem {
            tag: format!("i:{}", item_id(c).unwrap_or_default()),
            body: body.to_owned(),
            author: author_login(c),
            path: None,
            line: None,
        });
    }
    for c in &line_comments {
        if comment_is_own_or_handled(c, &own, &handled) {
            continue;
        }
        let body = c.get("body").and_then(Value::as_str).unwrap_or("");
        let p = c.get("path").and_then(Value::as_str).map(str::to_owned);
        let line = c.get("line").or_else(|| c.get("original_line")).and_then(Value::as_i64);
        feedback.push(FeedbackItem {
            tag: format!("c:{}", item_id(c).unwrap_or_default()),
            body: body.to_owned(),
            author: author_login(c),
            path: p,
            line,
        });
    }
    let fallback_changes = view.review_decision == "CHANGES_REQUESTED" && !has_changes_review && reviews.is_empty();
    let conflict = view.merge_state == "DIRTY" || view.merge_state == "CONFLICTING" || view.mergeable == "CONFLICTING";
    Ok(Signals { failed_checks, any_pending, logs, feedback, conflict, fallback_changes, merge_state: view.merge_state.clone(), head_sha: view.head_sha.clone() })
}

fn author_login(v: &Value) -> String {
    v.get("user").or_else(|| v.get("author")).and_then(|u| u.get("login")).and_then(Value::as_str).unwrap_or("github-user").to_owned()
}

fn handled_tokens_for(sig: &Signals) -> Vec<String> {
    sig.feedback.iter().map(|f| {
        let raw = f.tag.strip_prefix("r:").and_then(|r| r.strip_suffix(":changes"));
        match raw {
            Some(id) => format!("r:{id}"),
            None => f.tag.split(':').take(2).collect::<Vec<_>>().join(":"),
        }
    }).collect()
}

fn workspace_of(store: &Store, project: &str) -> anyhow::Result<PathBuf> {
    let row = store.project(project)?.ok_or_else(|| anyhow::anyhow!("project {project} not found"))?;
    Ok(PathBuf::from(row.workspace))
}

fn setting_nonempty(store: &Store, key: &str) -> Option<String> {
    store.setting(key).ok().flatten().filter(|s| !s.is_empty())
}

fn closed_fingerprint(closed: &[PrTrackRow]) -> String {
    let mut keys: Vec<String> = closed.iter().map(|r| format!("{}:{}", r.repo, r.pr_number)).collect();
    keys.sort();
    keys.join(",")
}

fn notify_bot(store: &Store, events: &EventLog, t: &crate::store::TaskRow, kind: &str, text: &str, extra: Value) {
    let session = if let Some(sid) = t.created_by.strip_prefix("session:") {
        store.session(sid).ok().flatten()
    } else if let Some(bot) = t.owner.as_deref() {
        store.bot_by_name(&t.project, bot).ok().flatten()
    } else {
        None
    };
    if let Some(s) = session {
        let msg = crate::store::SessionMessageRow {
            id: 0,
            session_id: s.id.clone(),
            at: crate::store::now(),
            role: "user".to_owned(),
            text: text.to_owned(),
            source: Some(json!({"kind": kind, "task": t.id})),
            model: None,
            status: None,
            usage: None,
            turns: None,
            context: None,
            meter: None,
            history_cap: None,
            history_dropped: None,
            attachments: None,
            tool_calls: None,
            permission: None,
        };
        let _ = store.insert_session_message(&msg);
    }
    let mut payload = json!({"task": t.id, "detail": text, "kind": kind});
    if let Some(obj) = extra.as_object() {
        for (k, v) in obj {
            payload[k] = v.clone();
        }
    }
    events.push(&t.id, kind, payload);
}

fn close_notification_text(merged: &[PrTrackRow], closed: &[PrTrackRow], open: &[PrTrackRow]) -> String {
    let mut lines = vec![format!(
        "PR 跟踪：已合并 {} 张 / 被关闭未合并 {} 张 / 仍开放 {} 张。被关闭的 PR 已暂停自动返工；其余开放 PR 继续轮询状态。手动 continue 可恢复自动跟踪与返工。链接：",
        merged.len(),
        closed.len(),
        open.len()
    )];
    for r in merged.iter().chain(closed.iter()).chain(open.iter()) {
        lines.push(format!("- {} #{} [{}]: {}", r.repo, r.pr_number, r.last_state, r.url));
    }
    lines.join("\n")
}

pub fn pr_one_line_summary(rows: &[PrTrackRow], paused: bool) -> String {
    let total = rows.len();
    let merged = rows.iter().filter(|r| r.last_state.eq_ignore_ascii_case("MERGED")).count();
    let open: Vec<&PrTrackRow> = rows.iter().filter(|r| !r.last_state.eq_ignore_ascii_case("MERGED") && !r.last_state.eq_ignore_ascii_case("CLOSED")).collect();
    let closed_count = rows.iter().filter(|r| r.last_state.eq_ignore_ascii_case("CLOSED") && !r.last_state.eq_ignore_ascii_case("MERGED")).count();
    if paused {
        return format!("PR: {merged}/{total} merged · {closed_count} closed · {} open · paused after close", open.len());
    }
    let mut head = format!("PR: {merged}/{total} merged");
    if let Some(first) = open.first() {
        let st = if paused {
            "paused".to_owned()
        } else if first.merge_state.eq_ignore_ascii_case("DIRTY") {
            "merge conflict".to_owned()
        } else if first.ci_state.eq_ignore_ascii_case("FAILURE") {
            "CI failed".to_owned()
        } else if first.ci_state.eq_ignore_ascii_case("PENDING") {
            "CI running".to_owned()
        } else if first.review_state.eq_ignore_ascii_case("CHANGES_REQUESTED") {
            "changes requested".to_owned()
        } else {
            "waiting".to_owned()
        };
        head.push_str(&format!(" · {} #{} {st}", first.repo, first.pr_number));
    } else {
        let closed = rows.iter().filter(|r| r.last_state.eq_ignore_ascii_case("CLOSED") && !r.last_state.eq_ignore_ascii_case("MERGED")).count();
        if closed > 0 {
            head.push_str(&format!(" · {closed} closed unmerged"));
            if paused {
                head.push_str(" (paused)");
            }
        }
    }
    head
}

pub fn pr_track_step_recorded(store: &Store, events: &EventLog, task_id: &str, round_id: i64) -> anyhow::Result<PrTrackStepOut> {
    pr_track_step_recorded_for(store, events, "task", task_id, round_id)
}

pub fn pr_track_step_recorded_for(store: &Store, events: &EventLog, owner_kind: &str, task_id: &str, round_id: i64) -> anyhow::Result<PrTrackStepOut> {
    let owner_kind = owner_kind_or_default(owner_kind);
    let aid = store.start_activity(task_id, "pr_poll", Some(round_id))?;
    match pr_track_step_inner(store, events, owner_kind, task_id, &round_id.to_string()) {
        Ok(out) => {
            store.finish_activity(aid, 0.0, "green", None, None)?;
            let mut result = json!({
                "action": out.action,
                "rework_kind": out.rework_kind,
                "all_merged": out.all_merged,
                "paused_closed": out.paused_closed,
                "detail": out.detail,
            });
            let _ = store.set_activity_result(aid, &result);
            let rows = store.pr_tracks_for(owner_kind, task_id).unwrap_or_default();
            result["prs"] = prs_rows_json(&rows);
            let _ = store.set_activity_result(aid, &result);
            Ok(out)
        }
        Err(e) => {
            let msg = format!("{e:#}");
            store.finish_activity(aid, 0.0, "error", None, None)?;
            let _ = store.set_activity_result(aid, &json!({"error": msg}));
            Err(e)
        }
    }
}

fn agent_round_open(store: &Store, task_id: &str) -> bool {
    store.activities_of(task_id).map(|acts| acts.iter().any(|a| a.kind == "agent" && a.status.is_none())).unwrap_or(false)
}

fn pr_track_step_inner(store: &Store, events: &EventLog, owner_kind: &str, task_id: &str, round_id: &str) -> anyhow::Result<PrTrackStepOut> {
    let t = store.task(task_id)?.ok_or_else(|| anyhow::anyhow!("task {task_id} not found"))?;
    let home = store.data_dir();
    let ws = workspace_of(store, &t.project)?;
    let rows = store.pr_tracks_for(owner_kind, task_id)?;
    let mut closed_seen: HashMap<String, i64> = setting_nonempty(store, &format!("pr_track_closed_seen:{task_id}"))
        .and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();

    let mut next_rows: Vec<PrTrackRow> = Vec::new();
    let mut fetched: Vec<(PrTrackRow, GhClient, ViewData)> = Vec::new();
    for row in &rows {
        if row.pr_number <= 0 || row.last_state.eq_ignore_ascii_case("MERGED") {
            next_rows.push(row.clone());
            continue;
        }
        let known_closed = row.last_state.eq_ignore_ascii_case("CLOSED") && closed_seen.get(&row.repo).copied() == Some(row.pr_number);
        if known_closed {
            next_rows.push(row.clone());
            continue;
        }
        let repo_dir = ws.join(&row.repo);
        let gh = GhClient::for_repo(&home, &repo_dir)?;
        let slug = gh.remote.slug();
        let view_json = gh.gh_retry(&[
            "pr", "view", &row.pr_number.to_string(), "--repo", &slug, "--json",
            "number,url,state,title,headRefOid,mergeCommit,mergeStateStatus,reviewDecision,statusCheckRollup,mergeable",
        ])?;
        let view = parse_view_data(&view_json)?;
        let mut next = row.clone();
        next.last_state = view.state.clone();
        if !view.head_sha.is_empty() {
            next.last_head_sha = view.head_sha.clone();
        }
        if !view.merge_commit.is_empty() {
            next.merge_commit = view.merge_commit.clone();
        }
        if !view.merge_state.is_empty() {
            next.merge_state = view.merge_state.clone();
        }
        next.review_state = view.review_decision.clone();
        let mut ci_state = String::new();
        if !view.checks.is_empty() {
            if view.checks.iter().any(is_check_failure) {
                ci_state = "FAILURE".to_owned();
            } else if view.checks.iter().any(is_check_pending) {
                ci_state = "PENDING".to_owned();
            } else {
                ci_state = "SUCCESS".to_owned();
            }
        } else if let Some(c) = &view.ci_state_text {
            ci_state = c.clone();
        }
        next.ci_state = ci_state;
        if !view.title.is_empty() {
            next.title = view.title.clone();
        }
        next.updated_at = crate::store::now();
        fetched.push((next.clone(), gh, view));
        next_rows.push(next);
    }

    let total = next_rows.len();
    let merged_rows: Vec<PrTrackRow> = next_rows.iter().filter(|r| r.last_state.eq_ignore_ascii_case("MERGED")).cloned().collect();
    let closed_rows: Vec<PrTrackRow> = next_rows.iter().filter(|r| r.last_state.eq_ignore_ascii_case("CLOSED") && !r.last_state.eq_ignore_ascii_case("MERGED")).cloned().collect();
    let open_rows: Vec<PrTrackRow> = next_rows.iter().filter(|r| !r.last_state.eq_ignore_ascii_case("MERGED") && !r.last_state.eq_ignore_ascii_case("CLOSED")).cloned().collect();
    let all_merged = total > 0 && merged_rows.len() == total;
    let closed_fp = closed_fingerprint(&closed_rows);
    let resumed_fp = setting_nonempty(store, &format!("pr_track_resumed:{task_id}")).unwrap_or_default();
    let paused_closed = !closed_fp.is_empty() && resumed_fp != closed_fp;

    let mut signals_by_repo: HashMap<String, Signals> = HashMap::new();
    if !paused_closed {
        for (next, gh, view) in &fetched {
            if next.last_state.eq_ignore_ascii_case("OPEN") || (!next.last_state.eq_ignore_ascii_case("MERGED") && !next.last_state.eq_ignore_ascii_case("CLOSED")) {
                let sig = fetch_signals(gh, next, view)?;
                signals_by_repo.insert(next.repo.clone(), sig);
            }
        }
    }

    for row in &next_rows {
        store.upsert_pr_track(row)?;
    }

    if !closed_fp.is_empty() {
        let mut map_changed = false;
        for c in &closed_rows {
            if closed_seen.get(&c.repo).copied() != Some(c.pr_number) {
                closed_seen.insert(c.repo.clone(), c.pr_number);
                map_changed = true;
            }
        }
        if map_changed {
            store.set_setting(&format!("pr_track_closed_seen:{task_id}"), &json!(closed_seen).to_string())?;
        }
        let notify_key = format!("pr_track_closed_notify:{task_id}");
        if setting_nonempty(store, &notify_key).as_deref() != Some(closed_fp.as_str()) {
            let text = close_notification_text(&merged_rows, &closed_rows, &open_rows);
            notify_bot(store, events, &t, "pr_closed_unmerged", &text, json!({"urls": next_rows.iter().map(|r| r.url.clone()).collect::<Vec<_>>()}));
            store.set_setting(&notify_key, &closed_fp)?;
        }
    } else {
        store.set_setting(&format!("pr_track_closed_notify:{task_id}"), "")?;
        store.set_setting(&format!("pr_track_resumed:{task_id}"), "")?;
    }

    if all_merged {
        let landed_pairs: Vec<(String, String)> = merged_rows.iter().map(|r| {
            let sha = if !r.merge_commit.trim().is_empty() { r.merge_commit.clone() } else { r.last_head_sha.clone() };
            (r.repo.clone(), sha)
        }).collect();
        for (repo, sha) in &landed_pairs {
            if !sha.is_empty() {
                let _ = store.set_worktree_commit(task_id, repo, sha);
            }
        }
        let already = store.activities_of(task_id)?.into_iter().any(|a| a.kind == "land" && a.status.as_deref() == Some("green"));
        if !already {
            let lid = store.start_activity(task_id, "land", None)?;
            store.finish_activity(lid, 0.0, "green", None, None)?;
            store.set_activity_result(lid, &json!({
                "source": "pr_tracking",
                "delivery": "pull_request",
                "note": "landed on GitHub via pull requests",
                "prs": merged_rows.iter().map(|r| r.url.clone()).collect::<Vec<_>>(),
                "merge_commits": landed_pairs,
            }))?;
        }
        let detail = pr_one_line_summary(&next_rows, false);
        return Ok(PrTrackStepOut {
            all_merged: true,
            paused_closed: false,
            action: "close".to_owned(),
            rework_kind: String::new(),
            prompt: String::new(),
            detail,
            event_key: String::new(),
            landed_pairs,
        });
    }

    if paused_closed {
        return Ok(PrTrackStepOut {
            all_merged: false,
            paused_closed: true,
            action: "wait".to_owned(),
            rework_kind: String::new(),
            prompt: String::new(),
            detail: pr_one_line_summary(&next_rows, true),
            event_key: String::new(),
            landed_pairs: Vec::new(),
        });
    }

    let open_signals: Vec<(PrTrackRow, &Signals)> = next_rows.iter().filter(|r| row_open(r)).filter_map(|r| signals_by_repo.get(&r.repo).map(|s| (r.clone(), s))).collect();
    let actionable: Vec<(PrTrackRow, &Signals)> = open_signals.iter().filter(|(_, s)| s.actionable()).cloned().collect();
    if actionable.is_empty() || agent_round_open(store, task_id) {
        return Ok(PrTrackStepOut {
            all_merged: false,
            paused_closed: false,
            action: "wait".to_owned(),
            rework_kind: String::new(),
            prompt: String::new(),
            detail: pr_one_line_summary(&next_rows, false),
            event_key: String::new(),
            landed_pairs: Vec::new(),
        });
    }

    let auto_rows: Vec<(PrTrackRow, &Signals)> = actionable.iter().filter(|(r, _)| r.auto_rounds < MAX_PR_AUTO_ROUNDS).cloned().collect();
    let fresh_auto: Vec<&(PrTrackRow, &Signals)> = auto_rows.iter().filter(|(r, s)| s.event_key() != Some(r.last_event_key.clone()) && s.event_key().is_some()).collect();

    if !fresh_auto.is_empty() {
        let mut updated_map: HashMap<String, PrTrackRow> = HashMap::new();
        for (r, sig) in &auto_rows {
            let mut next = r.clone();
            next.last_event_key = sig.event_key().unwrap_or_default();
            next.auto_rounds += 1;
            next.last_notified_key.clear();
            mark_handled(&mut next, &handled_tokens_for(sig));
            next.updated_at = crate::store::now();
            updated_map.insert(next.repo.clone(), next);
        }
        let participating: Vec<(PrTrackRow, &Signals)> = open_signals.iter().filter(|(r, s)| s.actionable() && updated_map.contains_key(&r.repo)).map(|(r, s)| (updated_map.get(&r.repo).cloned().unwrap_or_else(|| r.clone()), *s)).collect();
        for r in &participating {
            store.upsert_pr_track(&r.0)?;
        }
        let combined_key = sha256_hex(&participating.iter().filter_map(|(r, _)| r.last_event_key.clone().into()).collect::<Vec<String>>().join("|"));
        let prompt = build_rework_prompt(task_id, round_id, "auto", None, &participating);
        return Ok(PrTrackStepOut {
            all_merged: false,
            paused_closed: false,
            action: "rework".to_owned(),
            rework_kind: "auto".to_owned(),
            prompt,
            detail: pr_one_line_summary(&next_rows, false),
            event_key: combined_key,
            landed_pairs: Vec::new(),
        });
    }

    let cap_rows: Vec<(PrTrackRow, &Signals)> = actionable.into_iter().filter(|(r, _)| r.auto_rounds >= MAX_PR_AUTO_ROUNDS).collect();
    if !cap_rows.is_empty() {
        let mut keys: Vec<String> = cap_rows.iter().map(|(_, s)| s.event_key().unwrap_or_default()).collect();
        keys.sort();
        let cap_fp = sha256_hex(&keys.join("|"));
        let notify_targets: Vec<String> = cap_rows.iter().filter(|(r, _)| r.last_notified_key != cap_fp).map(|(r, _)| r.repo.clone()).collect();
        if !notify_targets.is_empty() {
            for r in &next_rows {
                if notify_targets.contains(&r.repo) {
                    let mut next = r.clone();
                    next.last_notified_key = cap_fp.clone();
                    next.updated_at = crate::store::now();
                    store.upsert_pr_track(&next)?;
                }
            }
            let mut lines = vec![format!("PR 自动返工已达上限（{} 轮），停止自动触发并等待手动 continue 恢复。涉及 PR：", MAX_PR_AUTO_ROUNDS)];
            for (r, _) in &cap_rows {
                lines.push(format!("- {} #{}: {}", r.repo, r.pr_number, r.url));
            }
            notify_bot(store, events, &t, "pr_auto_cap", &lines.join("\n"), json!({"cap": MAX_PR_AUTO_ROUNDS}));
        }
        return Ok(PrTrackStepOut {
            all_merged: false,
            paused_closed: false,
            action: "wait".to_owned(),
            rework_kind: String::new(),
            prompt: String::new(),
            detail: format!("{} (auto round limit reached)", pr_one_line_summary(&next_rows, false)),
            event_key: String::new(),
            landed_pairs: Vec::new(),
        });
    }

    Ok(PrTrackStepOut {
        all_merged: false,
        paused_closed: false,
        action: "wait".to_owned(),
        rework_kind: String::new(),
        prompt: String::new(),
        detail: pr_one_line_summary(&next_rows, false),
        event_key: String::new(),
        landed_pairs: Vec::new(),
    })
}

fn row_open(r: &PrTrackRow) -> bool {
    r.pr_number > 0 && !r.last_state.eq_ignore_ascii_case("MERGED") && !r.last_state.eq_ignore_ascii_case("CLOSED")
}

fn red_lines(task_id: &str, branches: &[String], round_id: &str) -> String {
    format!(
        "红线：只推本 PR 跟踪的分支（分支：{branches}），绝不推 main 或其他共享分支；绝不 --force 强推覆盖远端外部提交；绝不执行 gh pr merge，绝不对自己的 PR 执行 gh pr review 或 gh pr approve；在 PR 发评论时末尾必须附上不可见标记 {marker}。\n处理完反馈后将改动 commit 并推送到远端分支（处理这个 PR 的上述反馈并推送到远端分支；遇到特殊情况自行用 git/gh 处理或说明原因交给人）。",
        branches = branches.join(", "),
        marker = pr_comment_marker(task_id, round_id),
    )
}

fn build_rework_prompt(task_id: &str, round_id: &str, _kind: &str, instruction: Option<&str>, rows: &[(PrTrackRow, &Signals)]) -> String {
    let mut links = Vec::new();
    let mut branches = Vec::new();
    for (r, _) in rows {
        links.push(format!("- 仓库 {} PR #{} {}（分支 {}，目标分支 {}）", r.repo, r.pr_number, r.url, r.branch, r.base_branch));
        if !branches.contains(&r.branch) {
            branches.push(r.branch.clone());
        }
    }
    let mut rules = String::from("指令：处理这个 PR 的上述反馈并推送到远端分支；遇到特殊情况自行用 git/gh 处理或说明原因交给人。\n");
    if let Some(ins) = instruction.map(str::trim).filter(|s| !s.is_empty()) {
        rules.push_str(&format!("手动 continue 附加指令：{ins}\n"));
    }
    rules.push_str(&links.join("\n"));
    rules.push('\n');
    rules.push_str(&red_lines(task_id, &branches, round_id));
    rules.push('\n');

    let mut body = String::new();
    let mut log_blob = String::new();
    for (r, s) in rows {
        if s.conflict {
            body.push_str(&format!("\n[冲突] 仓库 {} PR #{} mergeStateStatus={}：请 fetch 目标分支并解决合并冲突后推送 task 分支，不要强推覆盖远端提交。\n", r.repo, r.pr_number, s.merge_state));
        }
        for f in &s.feedback {
            let loc = match (&f.path, f.line) {
                (Some(p), Some(l)) => format!(" {p}:{l}"),
                (Some(p), None) => format!(" {p}"),
                _ => String::new(),
            };
            body.push_str(&format!("\n[评审/评论] 仓库 {} 来自 {} ({}):{}\n{}\n", r.repo, f.author, f.tag, loc, f.body));
        }
        if !s.failed_checks.is_empty() && !s.any_pending {
            body.push_str(&format!("\n[CI 失败] 仓库 {} 失败检查：", r.repo));
            for (n, c) in &s.failed_checks {
                body.push_str(&format!(" {n} ({c})"));
            }
            body.push('\n');
        }
        if !s.logs.is_empty() {
            log_blob.push_str(&s.logs.join("\n"));
            log_blob.push('\n');
        }
    }
    if !log_blob.is_empty() {
        let budget = LOG_TAIL_BUDGET_BYTES.min(MAX_PR_LOG_TAIL_BYTES / 2);
        let tail = tail_utf8(&log_blob, budget);
        body.push_str("\n[失败 check 日志尾部（已脱敏）]\n");
        body.push_str(&tail);
        body.push('\n');
    }
    let mut full = format!("{rules}{body}");
    if full.len() > MAX_PR_LOG_TAIL_BYTES {
        let allowed = MAX_PR_LOG_TAIL_BYTES.saturating_sub(rules.len() + 32);
        let body_budget = tail_utf8(&body, allowed);
        full = format!("{rules}{body_budget}");
        if full.len() > MAX_PR_LOG_TAIL_BYTES {
            full.truncate(MAX_PR_LOG_TAIL_BYTES);
        }
    }
    full
}

pub fn sync_pr_branches_after_round(store: &Store, task_id: &str) -> anyhow::Result<PrSyncOut> {
    sync_pr_branches_after_round_for(store, "task", task_id)
}

pub fn sync_pr_branches_after_round_for(store: &Store, owner_kind: &str, task_id: &str) -> anyhow::Result<PrSyncOut> {
    let owner_kind = owner_kind_or_default(owner_kind);
    let t = store.task(task_id)?.ok_or_else(|| anyhow::anyhow!("task {task_id} not found"))?;
    let home = store.data_dir();
    let ws = workspace_of(store, &t.project)?;
    let rows = store.pr_tracks_for(owner_kind, task_id)?;
    let mut out = PrSyncOut { pushed: Vec::new(), already_synced: Vec::new(), non_fast_forward: Vec::new(), detail: String::new(), nff_prompt: String::new() };
    for row in rows.iter().filter(|r| row_open(r) && (r.branch.starts_with("task/") || r.branch.starts_with("pr-batch/"))) {
        let repo_dir = ws.join(&row.repo);
        let local = crate::project::git(&repo_dir, &["rev-parse", "--verify", &format!("refs/heads/{}", row.branch)])
            .map(|s| s.trim().to_owned()).unwrap_or_default();
        if local.is_empty() {
            continue;
        }
        let gh = GhClient::for_repo(&home, &repo_dir)?;
        let remote = gh.remote_branch_sha(&row.branch)?;
        if remote.as_deref() == Some(local.as_str()) {
            out.already_synced.push(row.repo.clone());
            continue;
        }
        match gh.push_branch(&row.branch) {
            Ok(_) => out.pushed.push(row.repo.clone()),
            Err(e) if e.to_string().contains("non-fast-forward") => out.non_fast_forward.push(row.repo.clone()),
            Err(e) => return Err(e),
        }
    }
    out.detail = format!(
        "pushed: [{}] already synced: [{}] non-fast-forward: [{}]",
        out.pushed.join(", "), out.already_synced.join(", "), out.non_fast_forward.join(", ")
    );
    if !out.non_fast_forward.is_empty() {
        out.nff_prompt = nff_align_prompt(task_id, "pr-nff", &out, &rows);
    }
    Ok(out)
}

pub fn nff_align_prompt(task_id: &str, round_id: &str, sync: &PrSyncOut, rows: &[PrTrackRow]) -> String {
    let branches: Vec<String> = rows.iter().filter(|r| sync.non_fast_forward.contains(&r.repo)).map(|r| r.branch.clone()).collect();
    format!(
        "外部远端分支对齐返工：以下仓库的远端 PR 分支出现了外部新提交，普通 push 遇到 non-fast-forward（{repos}）。\n请先执行 git fetch origin，再把远端分支合入或 rebase 到本地 PR 分支（merge 或 rebase origin 上对应的 PR 分支），解决冲突后做一次普通 git push，绝不强推。\n{links}\n{rules}\n",
        repos = sync.non_fast_forward.join(", "),
        links = rows.iter().filter(|r| sync.non_fast_forward.contains(&r.repo)).map(|r| format!("- {} PR #{} {}", r.repo, r.pr_number, r.url)).collect::<Vec<_>>().join("\n"),
        rules = red_lines(task_id, &branches, round_id),
    )
}

pub fn manual_resume_pr_tracking(store: &Store, task_id: &str, instruction: Option<&str>, round_id: &str) -> anyhow::Result<PrResumeOut> {
    manual_resume_pr_tracking_for(store, "task", task_id, instruction, round_id)
}

pub fn manual_resume_pr_tracking_for(store: &Store, owner_kind: &str, task_id: &str, instruction: Option<&str>, round_id: &str) -> anyhow::Result<PrResumeOut> {
    let owner_kind = owner_kind_or_default(owner_kind);
    let rows = store.pr_tracks_for(owner_kind, task_id)?;
    let closed: Vec<PrTrackRow> = rows.iter().filter(|r| r.last_state.eq_ignore_ascii_case("CLOSED") && !r.last_state.eq_ignore_ascii_case("MERGED")).cloned().collect();
    let closed_fp = closed_fingerprint(&closed);
    store.set_setting(&format!("pr_track_resumed:{task_id}"), &closed_fp)?;
    for r in &rows {
        if !r.last_state.eq_ignore_ascii_case("MERGED") {
            let mut next = r.clone();
            next.auto_rounds = 0;
            next.last_notified_key.clear();
            next.updated_at = crate::store::now();
            store.upsert_pr_track(&next)?;
        }
    }

    let refreshed = store.pr_tracks_for(owner_kind, task_id).unwrap_or(rows);
    let mut signals: HashMap<String, Signals> = HashMap::new();
    let home = store.data_dir();
    let ws = workspace_of(store, &store.task(task_id)?.unwrap().project)?;
    for r in refreshed.iter().filter(|r| row_open(r)) {
        if let Ok(gh) = GhClient::for_repo(&home, &ws.join(&r.repo)) {
            let slug = gh.remote.slug();
            let num_s = r.pr_number.to_string();
            if let Ok(view_out) = gh.gh_retry(&["pr", "view", &num_s, "--repo", &slug, "--json", "number,url,state,title,headRefOid,mergeCommit,mergeStateStatus,reviewDecision,statusCheckRollup,mergeable"]) {
                if let Ok(view) = parse_view_data(&view_out) {
                    if let Ok(sig) = fetch_signals(&gh, r, &view) {
                        signals.insert(r.repo.clone(), sig);
                    }
                }
            }
        }
    }
    for r in refreshed.iter().filter(|r| row_open(r)) {
        if let Some(s) = signals.get(&r.repo) {
            let mut next = r.clone();
            if let Some(k) = s.event_key() {
                next.last_event_key = k;
            }
            mark_handled(&mut next, &handled_tokens_for(s));
            store.upsert_pr_track(&next)?;
        }
    }
    let empty_sig = Signals { failed_checks: Vec::new(), any_pending: false, logs: Vec::new(), feedback: Vec::new(), conflict: false, fallback_changes: false, merge_state: String::new(), head_sha: String::new() };
    let for_prompt: Vec<(PrTrackRow, &Signals)> = refreshed.iter().filter(|r| row_open(r)).map(|r| (r.clone(), signals.get(&r.repo).unwrap_or(&empty_sig))).collect();
    let prompt = build_rework_prompt(task_id, round_id, "manual", instruction, &for_prompt);
    let detail = pr_one_line_summary(&refreshed, false);
    Ok(PrResumeOut { prompt, detail })
}
