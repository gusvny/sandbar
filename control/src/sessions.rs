//! Sessions: a plain chat with a role, working in the project ROOT. Product state, not ledger
//! facts: the database keeps only the index (`session.kind` + `session.path`); the
//! conversation is Pi-format JSONL written by rpi-harness under the data directory.
//!
//! The turn itself (the harness loop, the sandbox, the transcript reader and writer) now
//! lives in the `sandbar-agent` crate and is re-exported at the bottom of this module under
//! the names it always had; what stays here is what needs the store, the API's session
//! choices and the project: the session rows, the transcript reads the API serves, the
//! working-tree context, role and model selection, titles, and ending or stopping a turn.
//!
//! One turn runs IN PROCESS: the control plane links rpi as a library and calls the
//! gateway's OpenAI-compatible endpoint with a per-turn token. Commands run locally through
//! `sandbox-exec` with a Seatbelt profile made for the session's permission. Read-only turns
//! get the `read` tool only; workspace-write and extended add `write`, `edit` and `bash`.
//! A bash command that outlives its call is a job (`sandbar_agent::jobs`): the model is never
//! held, the job's table lives under the session's control directory, and a restart settles it.
//! The permission is the session's own (`read-only`, `workspace-write`, or `full-access`, which
//! runs the turn's commands without any sandbox: 261203), set when the session opens and
//! changeable until then; a change applies from the next turn.
#![allow(unreachable_pub)]
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex as StdMutex;
use std::sync::Arc;
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ring::digest::{SHA256, digest};
use rpi_ai::types::ImageContent;
use serde_json::{Value, json};

use crate::gateway::{Gateway, tokens_from_usage};
use crate::project::LoadedProject;
use crate::agent_runtime::SessionInfo;
use crate::store::{SessionMessageRow, SessionRow, Store};

/// The rules appended to a session's system prompt. The workspace is substituted for
/// `{workspace}`; the rest is the same standing rule the adapter used before.
pub const SESSION_PREAMBLE: &str = "You are in a sandbar session: a conversation with a person, working directly in the project root at {workspace}. The project's repositories and knowledge sit beside you. You may read, edit and run commands here. `grep`, `find` and `ls` are commands: run them through bash. Never run git commit, git push, git reset, git checkout or anything that changes history or remotes: the person decides what lands, through sandbar. One git write is yours: when a rebase of your own task or your own merge ticket has stopped on a conflict, you resolve the files in its worktree and stage them yourself with `git add <those files>`, then ask `resolve_rebase`. Nothing else is ever staged by hand. Answer in plain text; the person sees what you write as it arrives.\n\nYou may open a task for this project when the person asks for work to be done as a tracked task: use the `open_task` tool with a clear English title, a clear English description and, when the project defines several, a workflow key. Use `list_tasks` to see this project's open tasks and `show_task` with a task id to see one. Do not claim a task exists unless `open_task` returned an id. You do not approve, reject or cancel tasks: those are a person's decisions; a bot's session is the one exception, signing and cancelling a task it owns through `bot_action`, never with a command.\n\nA message that arrives mid-turn (a steer) is added work, not a cancellation: before you end the round, answer every person message this turn, including the one a steer arrived during; if you defer one, say which and why in one line.";

/// The session preamble with this turn's workspace filled in.
pub fn session_preamble(workspace: &str) -> String {
    SESSION_PREAMBLE.replace("{workspace}", workspace)
}

/// The only form of the token the database keeps: its SHA-256, lowercase hex.
pub fn api_token_hash(token: &str) -> String {
    digest(&SHA256, token.as_bytes()).as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// The raw token of each open session in this serve process. It is never written to the
/// database (only its hash is). The API still shows a token once when a session is created;
/// the in-process session tools need no token.
fn api_tokens() -> &'static StdMutex<BTreeMap<String, String>> {
    static TOKENS: std::sync::OnceLock<StdMutex<BTreeMap<String, String>>> = std::sync::OnceLock::new();
    TOKENS.get_or_init(|| StdMutex::new(BTreeMap::new()))
}

pub fn remember_api_token(session_id: &str, token: &str) {
    api_tokens().lock().unwrap().insert(session_id.to_owned(), token.to_owned());
}

pub fn forget_api_token(session_id: &str) {
    api_tokens().lock().unwrap().remove(session_id);
}

/// A session's working directory: the project root, where `sandbox.project` and every

pub fn session_workspace(loaded: &LoadedProject) -> PathBuf {
    PathBuf::from(&loaded.workspace)
}

/// The per-session directory under the data directory. It holds the sandbox's state (the
/// only other writable place besides the project root) and the small control files that

/// Read a session's transcript, or its old rows when it has none (an un-migrated session).
pub async fn session_messages_read(store: &Store, session: &SessionRow) -> anyhow::Result<Vec<SessionMessageRow>> {
    if let Some(path) = session.path.as_deref().map(PathBuf::from) {
        let mut rows = read_transcript(&path).await?;
        for row in &mut rows {
            row.session_id = session.id.clone();
        }
        return Ok(rows);
    }
    store.blocking().session_messages(&session.id).await
}

pub async fn session_preview(store: &Store, session: &SessionRow) -> Option<String> {
    if let Some(path) = session.path.as_deref().map(PathBuf::from) {
        return transcript_last_message(&path).await.ok().flatten().map(|m| preview_of(&m));
    }
    store.blocking().session_messages(&session.id).await.ok().and_then(|m| m.into_iter().next_back()).map(|m| preview_of(&m))
}

pub const SESSION_PAGE_LIMIT: usize = 1000;
pub const SESSION_PAGE_CHARS: usize = 120_000;

pub fn message_chars(row: &SessionMessageRow) -> usize {
    let calls = row.tool_calls.as_ref().map(|calls| calls.to_string().chars().count()).unwrap_or(0);
    row.text.chars().count() + calls
}

#[derive(Debug, Clone)]
pub struct SessionPage {
    pub messages: Vec<SessionMessageRow>,
    pub older: usize,
    pub total: usize,
    pub limit: usize,
    pub cursor: Option<i64>,
}

pub fn session_page(rows: Vec<SessionMessageRow>, before: Option<i64>, limit: Option<usize>) -> Result<SessionPage, String> {
    let total = rows.len();
    let limit = limit.filter(|n| *n > 0).unwrap_or(SESSION_PAGE_LIMIT).min(SESSION_PAGE_LIMIT);
    let end = match before {
        Some(id) => rows.iter().position(|r| r.id == id).ok_or_else(|| format!("message {id} is not in this session"))?,
        None => total,
    };
    let mut start = end;
    let mut carried = 0usize;
    while start > 0 && end - start < limit {
        let size = message_chars(&rows[start - 1]);
        if start < end && carried + size > SESSION_PAGE_CHARS {
            break;
        }
        carried += size;
        start -= 1;
    }
    let messages: Vec<SessionMessageRow> = rows.into_iter().skip(start).take(end - start).collect();
    let cursor = if start > 0 { messages.first().map(|m| m.id) } else { None };
    Ok(SessionPage { messages, older: start, total, limit, cursor })
}

/// A session's context usage from its transcript, or its old rows when it has none.
pub async fn session_context(store: &Store, session: &SessionRow, window_tokens: u64) -> anyhow::Result<ContextUsage> {
    if let Some(path) = session.path.as_deref().map(PathBuf::from) {
        return read_context(&path, window_tokens).await;
    }
    let rows = store.blocking().session_messages(&session.id).await.unwrap_or_default();
    let last = rows.iter().rev().find(|r| r.role == "assistant");
    let used = last.and_then(|r| r.usage.as_ref()).map(|u| {
        u.get("input").and_then(Value::as_i64).unwrap_or(0) + u.get("cached").and_then(Value::as_i64).unwrap_or(0)
    }).unwrap_or(0);
    let turns = rows.iter().filter(|r| r.role == "assistant").map(|r| r.turns.unwrap_or(1)).sum();
    Ok(ContextUsage { used_tokens: used, window_tokens, turns, summarised_tokens: 0 })
}

/// The most lines one repository may contribute to the context block (header included).
const MAX_REPO_CONTEXT_LINES: usize = 40;

/// The working-tree context of every main checkout: a short block per repository, built
/// from the branch, `git status --porcelain`, and the file line counts of `git diff HEAD`
/// (the staged and unstaged changes against the last commit). A clean checkout is one
/// line; a missing checkout or a git failure is one line naming it. Never fails a turn.
/// The project root may not be a repository at all: it contributes no line, and only the
/// repositories' checkouts are summarised.
pub fn working_tree_context(loaded: &LoadedProject) -> String {
    loaded
        .project
        .repositories
        .iter()
        .map(|r| repository_changes(&r.id, &Path::new(&loaded.workspace).join(&r.id)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// One repository's part of the working-tree context. Public so the block is testable on a
/// scratch checkout without loading a whole project.
pub fn repository_changes(repo: &str, dir: &Path) -> String {
    if !dir.is_dir() {
        return format!("Cannot read changes in {repo}: the main checkout directory {} is missing.", dir.display());
    }
    let branch = match crate::project::git(dir, &["rev-parse", "--abbrev-ref", "HEAD"]) {
        Ok(b) if !b.is_empty() => b,
        Ok(_) => "HEAD".into(),
        Err(e) => return git_failure(repo, &e),
    };
    let status = match crate::project::git_raw(dir, &["status", "--porcelain"]) {
        Ok(s) => s,
        Err(e) => return git_failure(repo, &e),
    };
    // --stat is what the block summarizes; --numstat supplies the same file counts in a
    // form that stays exact (--stat compresses them into +/- glyphs).
    if let Err(e) = crate::project::git_raw(dir, &["diff", "--stat", "HEAD"]) {
        return git_failure(repo, &e);
    }
    let numstat = match crate::project::git_raw(dir, &["diff", "--numstat", "HEAD"]) {
        Ok(s) => s,
        Err(e) => return git_failure(repo, &e),
    };
    let stats = parse_numstat(&numstat);
    let lines: Vec<&str> = status.lines().filter(|l| !l.trim().is_empty()).collect();
    if lines.is_empty() {
        return format!("No uncommitted changes in {repo}.");
    }
    let mut out = vec![format!("Changes in the working tree since the last commit (main checkout of {repo}, branch {branch}):")];
    let shown = MAX_REPO_CONTEXT_LINES.saturating_sub(out.len());
    for line in lines.iter().take(shown) {
        let path = status_path(line).unwrap_or("");
        let key = path.replace(" -> ", " => ");
        match stats.get(&key) {
            Some(counts) => out.push(format!("{line} | {counts}")),
            None => out.push((*line).to_owned()),
        }
    }
    if lines.len() > shown {
        out.push(format!("... and {} more changed path(s)", lines.len() - shown));
    }
    out.join("\n")
}

fn git_failure(repo: &str, e: &anyhow::Error) -> String {
    let msg = format!("{e:#}").lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ");
    format!("Cannot read changes in {repo}: {msg}")
}

/// `git diff --numstat HEAD` → path to "N +, M -" (binary entries have no numeric counts).
fn parse_numstat(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let mut parts = line.splitn(3, '\t');
        let (Some(add), Some(del), Some(path)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let (Ok(add), Ok(del)) = (add.parse::<u64>(), del.parse::<u64>()) else { continue };
        let counts = match (add, del) {
            (0, 0) => "0 +, 0 -".to_owned(),
            (a, 0) => format!("{a} +"),
            (0, d) => format!("{d} -"),
            (a, d) => format!("{a} +, {d} -"),
        };
        out.insert(path.to_owned(), counts);
    }
    out
}

/// The path field of a porcelain v1 line (after `XY `), keeping a rename's `old -> new`.
fn status_path(line: &str) -> Option<&str> {
    line.get(3..).map(str::trim).filter(|p| !p.is_empty())
}

/// The role as the control plane uses it. Kept here because sessions resolve it; the
/// implementation (validation, defaults, prompt text) lives in `crate::roles`.
pub use crate::roles::RoleSpec;

/// Resolve a role of a project by name; the refusal lists the declared roles.
pub fn resolve_role(loaded: &LoadedProject, role_id: &str) -> Result<RoleSpec, String> {
    crate::roles::resolve_role(loaded, role_id)
}

/// The role a new session uses: the request's choice, else the project's `[sessions] role`.
/// With neither, the refusal names the roles the project has.
pub fn session_role_id(loaded: &LoadedProject, requested: Option<&str>) -> Result<String, String> {
    if let Some(role) = requested.map(str::trim).filter(|r| !r.is_empty()) {
        return Ok(role.to_owned());
    }
    if let Some(role) = loaded.project.sessions.as_ref().and_then(|s| s.role.as_deref()).map(str::trim).filter(|r| !r.is_empty()) {
        return Ok(role.to_owned());
    }
    let known = crate::roles::role_ids(&loaded.project);
    Err(format!(
        "the project {:?} declares no [sessions] role and the request names none; the roles are {}",
        loaded.name,
        if known.is_empty() { "none".to_owned() } else { known.join(", ") }
    ))
}

/// The ids of a few models, for a refusal that tells the caller what would work.
pub fn few_models(available: &[String]) -> String {
    if available.is_empty() {
        return "none".to_owned();
    }
    let shown: Vec<&str> = available.iter().take(6).map(String::as_str).collect();
    if available.len() > shown.len() {
        format!("{} (and {} more)", shown.join(", "), available.len() - shown.len())
    } else {
        shown.join(", ")
    }
}

/// Refuse a model the gateway does not list, naming a few valid ids.
pub fn check_model(model: &str, available: &[String]) -> Result<(), String> {
    if available.iter().any(|m| m == model) {
        Ok(())
    } else {
        Err(format!("model {model:?} is not served by the gateway; the models are {}", few_models(available)))
    }
}

/// The model a new session starts with: the request's model, else the role's model from
/// the project file. Either way it must be one the gateway lists.
pub fn choose_session_model(requested: Option<&str>, role: &RoleSpec, available: &[String]) -> Result<String, String> {
    let model = requested.map(str::trim).filter(|m| !m.is_empty()).map(str::to_owned).or_else(|| {
        role.model.as_deref().map(str::trim).filter(|m| !m.is_empty()).map(str::to_owned)
    });
    let Some(model) = model else {
        return Err(format!(
            "role {:?} has no model in the project file and no model was given; the gateway lists {}",
            role.id, few_models(available)
        ));
    };
    check_model(&model, available)?;
    Ok(model)
}

/// The thinking level a new session starts at: the role's pin from the project file, else
/// `medium` (today's default). The API can change it afterwards with `POST`/`PATCH
/// /v1/sessions/{id}`.
pub fn choose_session_thinking(role: &RoleSpec) -> String {
    role.thinking.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(str::to_ascii_lowercase).unwrap_or_else(|| sandbar_agent::model::DEFAULT_THINKING.to_owned())
}

/// The permission a session's turn runs under when nothing chose one for the session: the
/// project's `[sessions] permission`, else the role's permission (a session has no `extended`:
/// it is the same sandbox as `workspace-write`), else `workspace-write`. So a project whose
/// `[sessions] role` is a read-only role keeps read-only sessions until it or the person says
/// otherwise; no project gets wider access than it had by default.
pub fn default_session_permission(loaded: &LoadedProject, role: &RoleSpec) -> String {
    if let Some(p) = loaded.project.sessions.as_ref().and_then(|s| s.permission.as_deref()).map(str::trim).filter(|p| sandbar_agent::types::is_session_permission(p)) {
        return p.to_owned();
    }
    match role.permission.as_deref().map(str::trim) {
        Some("read-only") => "read-only".to_owned(),
        Some(p) if sandbar_agent::types::is_session_permission(p) => p.to_owned(),
        _ => sandbar_agent::types::default_session_permission(),
    }
}

/// The permission a new session starts with: the request's choice, else the project's
/// `[sessions] permission`, else the role's, else `workspace-write`. An unknown word is
/// refused by name: a session never falls back from a typo to a wider permission.
pub fn choose_session_permission(requested: Option<&str>, loaded: &LoadedProject, role: &RoleSpec) -> Result<String, String> {
    match requested.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => check_session_permission(p),
        None => Ok(default_session_permission(loaded, role)),
    }
}

/// A permission word as the API accepts it: one of the session vocabulary, trimmed. Anything
/// else is refused by name (what `full-access` means is in the message, so the refusal itself
/// warns).
pub fn check_session_permission(raw: &str) -> Result<String, String> {
    let p = raw.trim();
    if sandbar_agent::types::is_session_permission(p) {
        Ok(p.to_owned())
    } else {
        Err(format!(
            "permission {raw:?} is not one of {}; full-access runs the session's commands without the sandbox",
            sandbar_agent::types::SESSION_PERMISSIONS.join(", ")
        ))
    }
}

/// The permission a message's turn runs under: the session's own when it is one sandbar
/// knows (a row from before the column existed reads the default), else the default chain.
pub fn session_turn_permission(session: &SessionRow, loaded: &LoadedProject, role: &RoleSpec) -> String {
    match choose_session_permission(Some(session.permission.as_str()), loaded, role) {
        Ok(p) => p,
        Err(_) => default_session_permission(loaded, role),
    }
}

pub fn session_readonly_git(loaded: &LoadedProject, session: &SessionRow) -> Vec<PathBuf> {
    if session.kind != "bot" {
        return Vec::new();
    }
    let ws = session_workspace(loaded);
    loaded.project.repositories.iter().map(|r| ws.join(&r.id).join(".git")).collect()
}

/// A title refusal: the named reason and the sentence the API returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TitleError {
    pub code: &'static str,
    pub message: String,
}

/// The title of a new session or a rename. A person's title is trimmed, checked for length
/// and must not be an open session's title; without one a fresh sea-animal name is drawn
/// from every name not used by an open session in ANY project.
pub fn choose_session_title(provided: Option<&str>, used: &BTreeSet<String>) -> Result<String, TitleError> {
    let Some(raw) = provided else { return Ok(crate::names::generate(used)) };
    let title = crate::names::validate_title(raw).map_err(|message| TitleError { code: "session-title-invalid", message })?;
    if used.contains(&title) {
        let next = crate::names::generate(used);
        return Err(TitleError {
            code: "session-title-taken",
            message: format!("title {title:?} is already used by an open session; the next free generated name is {next:?}"),
        });
    }
    Ok(title)
}

/// An ended session's title is frozen; the named refusal is the same wherever a rename is
/// attempted.
pub fn ended_title_refusal(session: &SessionRow) -> Option<TitleError> {
    session.ended_at.as_ref().map(|_| TitleError {
        code: "session-ended",
        message: format!("session {} has ended; its title cannot change", session.id),
    })
}

/// The system row a rename leaves in the conversation (not shown as a user or assistant
/// message).
pub fn title_change_message(old: &str, new: &str) -> String {
    format!("renamed from {old} to {new}")
}

/// The system row a hand-over or a take-back leaves in a bot's session (261204-G4Os), in the
/// same quiet shape as a rename or a model change: what changed, on which task.
pub fn ownership_notice(task: &str, change: &str) -> String {
    format!("task {task}: {change}")
}

/// The system row a goal change leaves in a bot's session (261205-1EkY): what its goal is now
/// and who set it, in the same quiet shape as a rename or a model change. `None` is a goal
/// cleared.
pub fn goal_change_message(goal: Option<&str>, by: &str) -> String {
    match goal {
        Some(goal) => format!("goal set by {by}: {goal}"),
        None => format!("goal cleared by {by}"),
    }
}

/// Set a session's title and record the old and new names as a system row.
pub async fn rename_session(store: &Store, data_dir: &Path, session: &SessionRow, old: &str, new: &str) -> anyhow::Result<()> {
    store.blocking().set_session_title(&session.id, new).await?;
    append_notice(store, data_dir, &SessionInfo::from(session), &title_change_message(old, new)).await
}

/// Change the session's model for the next turn and record the change as a system row.
pub async fn change_session_model(store: &Store, data_dir: &Path, session: &SessionRow, model: &str) -> anyhow::Result<()> {
    store.blocking().set_session_model(&session.id, model).await?;
    append_notice(store, data_dir, &SessionInfo::from(session), &model_change_message(model)).await
}

/// Change the session's thinking level for the next turn and record the change as a system
/// row, like a model change.
pub async fn change_session_thinking(store: &Store, data_dir: &Path, session: &SessionRow, thinking: &str) -> anyhow::Result<()> {
    store.blocking().set_session_thinking(&session.id, thinking).await?;
    append_notice(store, data_dir, &SessionInfo::from(session), &thinking_change_message(thinking)).await
}

/// Change the permission the session's next turn runs under and record the change as a system
/// row. The caller has checked the word and (for full access) asked the person.
pub async fn change_session_permission(store: &Store, data_dir: &Path, session: &SessionRow, permission: &str) -> anyhow::Result<()> {
    store.blocking().set_session_permission(&session.id, permission).await?;
    append_notice(store, data_dir, &SessionInfo::from(session), &permission_change_message(permission)).await
}

pub(crate) fn image_blocks(store: &Store, data_dir: &Path, kind: &str, project: &str, session_id: &str, ids: &[String]) -> Vec<ImageContent> {
    let mut out = Vec::new();
    for id in ids {
        let Ok(Some(a)) = store.session_attachment(session_id, id) else { continue };
        let ext = crate::attachments::extension(&a.media_type).unwrap_or("bin");
        let path = crate::attachments::session_dir(data_dir, kind, project, session_id).join(format!("{id}.{ext}"));
        let Ok(bytes) = fs::read(&path) else { continue };
        out.push(ImageContent {
            kind: Default::default(),
            data: Arc::from(STANDARD.encode(bytes).as_str()),
            mime_type: a.media_type,
        });
    }
    out
}

/// Turn the stored conversation into rpi messages. The message the person just sent carries
/// the per-turn working-tree context intro; every image the row names becomes an
/// `Content::Image` block. System notices (rename, model change) are not chat messages.
/// Kept for the old-row projection test; new turns let rpi-harness build the context.

/// Every gateway token id a session's turns used (on the messages and the session row).
pub async fn session_token_ids(store: &Store, id: &str) -> Vec<String> {
    let mut ids: Vec<String> = store.blocking().session_messages(id).await.unwrap_or_default().iter().filter_map(|m| m.usage.as_ref().and_then(|u| u.get("token_id")).and_then(Value::as_str).map(str::to_owned)).collect();
    let row = store.blocking().session(id).await.ok().flatten();
    if let Some(path) = row.as_ref().and_then(|s| s.path.as_deref()) {
        ids.extend(transcript_token_ids(Path::new(path)).await);
    }
    if let Some(t) = row.and_then(|s| s.gateway_token_id) {
        ids.push(t);
    }
    ids.sort();
    ids.dedup();
    ids
}

/// End a session: stop a running turn (and every job it started), revoke its token, mark
/// `ended_at`. Idempotent. The turn is given a moment to end, so its jobs are stopped and
/// their rows written before the session's files go; a job a restarted control plane still
/// watches for this session (no turn of its own) is stopped by its table.
pub async fn end_session(store: &Store, gateway: &Gateway, running: &RunningTurns, data_dir: &Path, id: &str) -> anyhow::Result<bool> {
    retire_session_turns(store, gateway, running, data_dir, id).await;
    store.blocking().end_session(id).await
}

pub async fn retire_session_turns(store: &Store, gateway: &Gateway, running: &RunningTurns, data_dir: &Path, id: &str) {
    if stop_turn_reason(running, id, "the session ended").await {
        running.wait_empty(Duration::from_secs(3)).await;
    }
    sandbar_agent::jobs::stop_jobs_under(&[&sandbar_agent::sandbox::session_root(data_dir, id)], Duration::from_secs(2), "the session ended");
    forget_api_token(id);
    for t in session_token_ids(store, id).await {
        let _ = gateway.revoke(&t).await;
    }
}

/// Stop the running turn of a session: flag it and abort its agent. The agent's abort cancels
/// the provider stream and the bash tool kills the running command's process group; a command
/// that became a job is stopped with it. Whether a turn was running.
pub async fn stop_turn(running: &RunningTurns, id: &str) -> bool {
    stop_turn_reason(running, id, "stopped by a person").await
}

/// The same stop, naming on each stopped job's row who stopped the turn.
pub async fn stop_turn_reason(running: &RunningTurns, id: &str, reason: &str) -> bool {
    let Some(r) = running.get(id).await else { return false };
    r.stop.store(true, std::sync::atomic::Ordering::SeqCst);
    r.abort_reason(reason);
    true
}

/// Abort every turn in flight (serve shutdown), then wait briefly for their tasks to release
/// the sessions and their children.
pub async fn stop_all(running: &RunningTurns) {
    for id in running.ids().await {
        stop_turn_reason(running, &id, "the serve process stopped").await;
    }
    running.wait_empty(Duration::from_secs(5)).await;
}

/// Serve start: the job tables a restart finds (`sandbar_agent::jobs::recover_jobs`). A job
/// whose process is gone is marked finished and its exit queued for its session's next turn;
/// one still running is watched until it ends and queued then. How many rows each way.
pub async fn recover_jobs(data_dir: &Path) -> sandbar_agent::jobs::Recovered {
    let home = data_dir.to_path_buf();
    sandbar_agent::jobs::recover_jobs(
        data_dir,
        move |session_id: String, record: sandbar_agent::jobs::JobRecord, text: String| {
            let home = home.clone();
            async move {
                let queued = async {
                    let opened = home.clone();
                    let store = tokio::task::spawn_blocking(move || Store::open(&opened)).await.map_err(anyhow::Error::from)??;
                    let Some(row) = store.blocking().session(&session_id).await? else { return Ok(false) };
                    // An ended session has no next turn: its exit stays in the job table.
                    if row.ended_at.is_some() {
                        return Ok(false);
                    }
                    let path = sandbar_agent::transcript::ensure_session_transcript(&store, &home, &SessionInfo::from(&row)).await?;
                    sandbar_agent::transcript::queue_job_exit(&path, &record, &text).await?;
                    Ok::<bool, anyhow::Error>(true)
                }
                .await;
                match queued {
                    Ok(true) => eprintln!("[serve] queued the exit of {} for session {session_id}'s next turn", record.name()),
                    Ok(false) => eprintln!("[serve] session {session_id} is gone or ended; the exit of {} is recorded in its job table only", record.name()),
                    Err(e) => eprintln!("[serve] cannot queue the exit of {} for session {session_id}: {e:#}", record.name()),
                }
            }
        },
    )
    .await
    .unwrap_or_default()
}

/// Build a turn's `done` payload and charge its token usage to the bot's day when the session
/// belongs to a bot. Both the scheduler's wake-up and a person's message end here, so a person
/// driving a bot spends its daily ceiling exactly as a wake-up does; a person's own chat has no
/// bot day and is not charged. The transcript already holds the assistant message, so nothing
/// is written to `session_message` any more.
fn done_payload(outcome: &TurnOutcome) -> Value {
    let mut done = json!({ "status": outcome.status, "usage": outcome.usage.as_ref().map(tokens_from_usage), "turns": outcome.turns });
    if let Some(e) = &outcome.error {
        done["error"] = json!(e);
    }
    if let Some(meter) = &outcome.meter {
        done["meter"] = meter.row();
    }
    if let Some(sweep) = &outcome.processes_stopped {
        done["processes_stopped"] = sweep.clone();
    }
    done
}

pub fn finish_turn(store: &Store, id: &str, outcome: &TurnOutcome, _context: Option<&str>, _model: &str) -> anyhow::Result<Value> {
    let done = done_payload(outcome);
    charge_bot_day_sync(store, id, &done);
    Ok(done)
}

pub async fn finish_turn_async(store: &Store, id: &str, outcome: &TurnOutcome, _context: Option<&str>, _model: &str) -> anyhow::Result<Value> {
    let done = done_payload(outcome);
    charge_bot_day(store, id, &done).await;
    Ok(done)
}

/// Charge one finished turn's usage to its session's bot day. A person's own chat is not a bot
/// and is not charged; a bot's wake-up and a person's instruction to the bot both are (the
/// daily ceiling is the bot's authorization, however the turn was started). A missing or zero
/// usage adds nothing, and a store failure never fails the turn.
fn charge_bot_day_sync(store: &Store, session_id: &str, done: &Value) {
    let Ok(Some(row)) = store.session(session_id) else { return };
    if let Some(tokens) = bot_day_tokens(&row, done) {
        let _ = store.add_bot_day_tokens(session_id, &crate::subscriptions::day_of(chrono::Utc::now()), tokens);
    }
}

async fn charge_bot_day(store: &Store, session_id: &str, done: &Value) {
    let Ok(Some(row)) = store.blocking().session(session_id).await else { return };
    if let Some(tokens) = bot_day_tokens(&row, done) {
        let _ = store.blocking().add_bot_day_tokens(session_id, &crate::subscriptions::day_of(chrono::Utc::now()), tokens).await;
    }
}

fn bot_day_tokens(row: &SessionRow, done: &Value) -> Option<u64> {
    if row.bot_name.is_none() {
        return None;
    }
    let tokens = done
        .get("usage")
        .map(|u| {
            u.get("input").and_then(Value::as_u64).unwrap_or(0)
                + u.get("output").and_then(Value::as_u64).unwrap_or(0)
                + u.get("cached").and_then(Value::as_u64).unwrap_or(0)
        })
        .unwrap_or(0);
    (tokens > 0).then_some(tokens)
}

/// A session with its messages, as `GET /v1/sessions/{id}` returns it.
pub fn session_view(s: &SessionRow, preview: Option<String>, messages: Option<Vec<SessionMessageRow>>) -> Value {
    let mut v = serde_json::to_value(s).unwrap_or(Value::Null);
    if let Some(o) = v.as_object_mut() {
        o.insert("ended".into(), json!(s.ended_at.is_some()));
        if let Some(p) = preview {
            o.insert("preview".into(), json!(p));
        }
        if let Some(m) = messages {
            o.insert("messages".into(), serde_json::to_value(m).unwrap_or(Value::Null));
        }
    }
    v
}

/// The last message's preview: role, status and the first line of text, cut.
pub fn preview_of(m: &SessionMessageRow) -> String {
    let first = m.text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    let cut: String = first.chars().take(80).collect();
    format!("{}: {}", m.role, cut)
}

// ---- re-exported from the agent runtime --------------------------------------
//
// The turn runner, the sandbox, the transcript helpers and the model entry moved to the
// `sandbar-agent` crate (`engine restructure, step 2`). Every caller keeps its old path.
pub use sandbar_agent::model::{FAKE_MODEL, fake_model_url, gateway_model, recorded_model};
pub use sandbar_agent::sandbox::{
    SANDBOX_EXEC, SandboxRuntime, create_session_library, prepare_review_sandbox, prepare_sandbox,
    prepare_sandbox_for, remove_session_state, review_sandbox_profile, sandbox_exec_available,
    sandbox_profile, sandbox_profile_for, sandbox_shell_env, session_control_dir, session_root,
    session_shell_env, session_state_dir,
};
pub use sandbar_agent::jobs::{JobRecord, Jobs, stop_jobs_under};
pub use sandbar_agent::tools::{permission_tools, permission_tools_with, review_shell_env, review_tools};
pub use sandbar_agent::transcript::{
    CONTEXT_ENTRY_TYPE, CONTEXT_INTRO, NOTICE_ROLE, STEER_ENTRY_TYPE, USER_META_ENTRY_TYPE,
    USAGE_ENTRY_TYPE, ContextUsage, append_notice, at_from_ms, attachments_dir, chat_transcript_path,
    clear_transcript_locks, create_transcript, custom_data_text, ensure_session_transcript,
    gateway_usage_fields, gateway_usage_measured, migrate_legacy_sessions,
    migrate_session, model_change_message, permission_change_message, thinking_change_message, new_api_token, new_turn_id, now_ms,
    prepare_transcript_writer, queue_job_exit, queue_leftover_steers, read_context, read_pending_steers, read_transcript,
    record_transcript_lock_owner, remove_session_files, remove_transcript_lock, session_transcript_dir,
    PendingSteer,
    take_over_stale_transcript_lock, task_round_transcript_path, text_of_user, transcript_fs,
    transcript_header, transcript_last_message, transcript_lock_owner_path, transcript_lock_path, transcript_path,
    transcript_token_ids, year_month_of_id,
};
pub use sandbar_agent::turn::{
    HISTORY_TOKEN_BUDGET, HistorySelection, Running, RunningTurns, SESSION_TTL_S, SessionTurnInput, TURN_END_WAIT,
    StreamEvent, TurnOutcome, adapter_line_to_event, assemble_history, estimate_tokens,
    gateway_task_id, outcome_from_result, running, run_turn, tool_summary, turn_prompt,
};

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    fn msg(id: i64, role: &str, text: &str) -> SessionMessageRow {
        SessionMessageRow {
            meter: None,
            id, session_id: "s".into(), at: String::new(), role: role.into(), text: text.into(),
            source: None, model: None, status: None, usage: None, turns: None, context: None,
            history_cap: None, history_dropped: None, attachments: None, tool_calls: None, permission: None,
        }
    }

    #[test]
    fn a_page_is_bounded_by_the_text_it_carries_and_before_walks_back_without_overlap() {
        let long = "x".repeat(40_000);
        let rows: Vec<SessionMessageRow> = (1..=450).map(|id| msg(id, if id % 2 == 0 { "assistant" } else { "user" }, &long)).collect();
        let total = rows.len();
        let tail = session_page(rows.clone(), None, None).unwrap();
        assert_eq!(tail.limit, SESSION_PAGE_LIMIT);
        assert_eq!(tail.messages.len(), 3, "three long messages fill the page's text budget");
        assert_eq!(tail.messages.iter().map(message_chars).sum::<usize>(), SESSION_PAGE_CHARS);
        assert_eq!(tail.messages.first().map(|m| m.id), Some((total - 2) as i64));
        assert_eq!(tail.messages.last().map(|m| m.id), Some(total as i64));
        assert_eq!(tail.older, total - 3);
        assert_eq!(tail.total, total);
        assert_eq!(tail.cursor, tail.messages.first().map(|m| m.id), "the tail names the cursor its first row pages before");

        let cursor = tail.messages.first().unwrap().id;
        let page = session_page(rows.clone(), Some(cursor), Some(2)).unwrap();
        assert_eq!(page.messages.len(), 2, "a limit asked for is the most the page carries");
        assert_eq!(page.messages.last().map(|m| m.id), Some(cursor - 1));
        assert_eq!(page.older, total - 5);
        assert!(page.messages.iter().all(|m| m.id < cursor), "the page is before the cursor");

        let huge: Vec<SessionMessageRow> = (1..=3).map(|id| msg(id, "user", &"y".repeat(SESSION_PAGE_CHARS * 2))).collect();
        let one = session_page(huge, None, None).unwrap();
        assert_eq!(one.messages.len(), 1, "a message longer than the budget is still carried");
        assert_eq!(one.messages.first().map(|m| m.id), Some(3));

        let short: Vec<SessionMessageRow> = (1..=450).map(|id| msg(id, "user", &format!("m{id}"))).collect();
        let whole = session_page(short.clone(), None, None).unwrap();
        assert_eq!((whole.messages.len(), whole.older, whole.cursor), (450, 0, None), "short messages are not cut short at 200 when there is room for more");

        let limited = session_page(short.clone(), None, Some(100)).unwrap();
        assert_eq!(limited.messages.len(), 100);
        assert_eq!(limited.messages.first().map(|m| m.id), Some(351));
        assert_eq!(limited.messages.last().map(|m| m.id), Some(450));
        assert_eq!(limited.older, 350);
        assert_eq!(limited.cursor, Some(351));

        let mid = session_page(short.clone(), Some(351), Some(100)).unwrap();
        assert_eq!(mid.messages.len(), 100);
        assert_eq!(mid.messages.last().map(|m| m.id), Some(350));
        assert_eq!(mid.older, 250);

        let first = mid.messages.first().unwrap().id;
        let rest = session_page(short.clone(), Some(first), None).unwrap();
        assert_eq!(rest.older, 0);
        assert_eq!(rest.cursor, None, "nothing older than the first page: no cursor");
        assert_eq!(rest.messages.first().map(|m| m.id), Some(1));
        assert_eq!(rest.messages.last().map(|m| m.id), Some(first - 1));

        let mut seen = std::collections::BTreeSet::new();
        for m in limited.messages.iter().chain(mid.messages.iter()).chain(rest.messages.iter()) {
            assert!(seen.insert(m.id), "message {} was returned twice", m.id);
        }
        assert_eq!(seen.len(), 450, "the pages together hold every message once");

        let few: Vec<SessionMessageRow> = (1..=5).map(|id| msg(id, "user", &format!("m{id}"))).collect();
        let tiny = session_page(few, None, None).unwrap();
        assert_eq!((tiny.messages.len(), tiny.older, tiny.cursor), (5, 0, None));

        let many: Vec<SessionMessageRow> = (1..=SESSION_PAGE_LIMIT as i64 + 50).map(|id| msg(id, "user", "z")).collect();
        let capped = session_page(many.clone(), None, None).unwrap();
        assert_eq!(capped.messages.len(), SESSION_PAGE_LIMIT, "the hard cap of messages still bounds a page");
        let big = session_page(many.clone(), None, Some(10_000)).unwrap();
        assert_eq!(big.messages.len(), SESSION_PAGE_LIMIT, "a larger limit is still bounded");
        assert!(session_page(many, Some(9_999), None).is_err(), "an unknown cursor is refused");
    }

    #[test]
    fn the_session_view_prints_a_wakes_source_and_no_source_for_a_person() {
        let s = session("261207-s0ur", "demo", "Orca", false);
        let wake = SessionMessageRow {
            source: Some(json!({"kind": "task", "subscription": "261207-sub1", "condition": "landed", "coalesced": 3})),
            ..msg(1, "user", "📋 261207-tA01 landing completed\nlook")
        };
        let person = msg(2, "user", "go left");
        let view = session_view(&s, None, Some(vec![wake, person]));
        assert_eq!(view["messages"][0]["source"]["kind"], "task");
        assert_eq!(view["messages"][0]["source"]["subscription"], "261207-sub1");
        assert_eq!(view["messages"][0]["source"]["condition"], "landed");
        assert_eq!(view["messages"][0]["source"]["coalesced"], 3);
        assert!(view["messages"][1].get("source").is_none(), "a person's message carries no source: {}", view["messages"][1]);
        let json = serde_json::to_string(&view).unwrap();
        assert!(json.contains("\"source\""), "GET /v1/sessions/{{id}} prints the difference: {json}");
    }

    #[test]
    fn a_queued_steer_is_part_of_the_session_view_with_its_status() {
        let s = session("251202-qu3u", "demo", "Orca", false);
        let queued = SessionMessageRow {
            status: Some("queued".into()),
            ..msg(2, "user", "go left")
        };
        let view = session_view(&s, None, Some(vec![queued]));
        assert_eq!(view["messages"][0]["role"], "user");
        assert_eq!(view["messages"][0]["text"], "go left");
        assert_eq!(view["messages"][0]["status"], "queued", "GET /v1/sessions/:id shows an undelivered steer as queued");
    }

    #[test]
    fn session_tokens_are_random_urlsafe_32_byte_values_with_a_sha256_hash() {
        let a = new_api_token();
        let b = new_api_token();
        assert_ne!(a, b);
        assert_eq!(URL_SAFE_NO_PAD.decode(&a).unwrap().len(), 32);
        assert!(!a.contains('='), "base64url has no padding");
        let h = api_token_hash(&a);
        assert_eq!(h.len(), 64);
        assert!(h.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(h, api_token_hash(&b));
    }

    #[test]
    fn the_preamble_keeps_its_standing_rules_and_names_the_task_tools() {
        let p = session_preamble("/work/repo");
        assert!(p.starts_with("You are in a sandbar session:"), "{p}");
        assert!(p.contains("project root at /work/repo"), "{p}");
        assert!(p.contains("repositories and knowledge sit beside you"), "{p}");
        assert!(p.contains("Never run git commit, git push, git reset, git checkout or anything that changes history or remotes: the person decides what lands, through sandbar."), "{p}");
        assert!(p.contains("stage them yourself with `git add <those files>`, then ask `resolve_rebase`"), "the one git write a session has is named where the forbidding sentence is: {p}");
        assert!(p.contains("`grep`, `find` and `ls` are commands"), "{p}");
        assert!(p.contains("`open_task` tool"), "{p}");
        assert!(p.contains("`list_tasks`") && p.contains("`show_task`"), "{p}");
        assert!(p.contains("Do not claim a task exists unless `open_task` returned an id"), "{p}");
        assert!(p.contains("You do not approve, reject or cancel tasks: those are a person's decisions; a bot's session is the one exception, signing and cancelling a task it owns through `bot_action`"), "{p}");
        assert!(!p.contains("only people do that"), "a bot's session cancels a task it owns; the preamble no longer says it cannot: {p}");
        assert!(!p.contains("task.mjs"), "the task command is gone");
    }

    #[test]
    fn the_preamble_leaves_one_git_write_to_the_bot_and_it_is_staging_its_own_resolution() {
        let p = session_preamble("/work/repo");
        let never = "Never run git commit, git push, git reset, git checkout or anything that changes history or remotes: the person decides what lands, through sandbar.";
        assert!(p.contains(never) && p.matches(never).count() == 1, "commit, push, reset and checkout stay forbidden, with everything that changes history or remotes: {p}");
        assert!(p.contains("stage them yourself with `git add <those files>`"), "the one git write a bot has is named in the preamble every session reads: {p}");
        assert!(!p.contains("git commit, git add"), "`git add` is not among the forbidden writes any more: {p}");
        let own = "One git write is yours: when a rebase of your own task or your own merge ticket has stopped on a conflict, you resolve the files in its worktree and stage them yourself with `git add <those files>`, then ask `resolve_rebase`. Nothing else is ever staged by hand.";
        assert!(p.contains(own) && p.matches(own).count() == 1, "the write is one: staging what the bot resolved in the worktree of its own task or its own merge ticket, and nothing else: {p}");
        let (rule, write, rest) = (p.find(never).unwrap(), p.find(own).unwrap(), p.find("Answer in plain text").unwrap());
        assert!(rule < write && write < rest, "the one write follows the rule it carves out, in the same paragraph: {p}");
    }

    /// A steer delivered mid-turn is added work, not a cancellation (261205-3oCD): the
    /// preamble says so in one sentence, after the opening-tasks paragraph, and the sentence
    /// carries no `{workspace}` of its own: the one placeholder is still substituted.
    #[test]
    fn the_preamble_says_a_mid_turn_steer_is_added_work_and_still_names_the_workspace() {
        let p = session_preamble("/work/repo");
        let rule = "A message that arrives mid-turn (a steer) is added work, not a cancellation: before you end the round, answer every person message this turn, including the one a steer arrived during; if you defer one, say which and why in one line.";
        assert!(p.contains(rule), "the steer rule is a standing rule of every session: {p}");
        assert_eq!(p.matches(rule).count(), 1, "said once: {p}");
        let open = p.find("You may open a task").expect("the opening-tasks paragraph");
        let steer = p.find(rule).unwrap();
        assert!(open < steer, "the rule follows the opening-tasks paragraph: {p}");
        assert!(p.contains("project root at /work/repo"), "the workspace is substituted: {p}");
        assert!(!p.contains("{workspace}"), "no placeholder is left unsubstituted: {p}");
    }

    #[test]
    fn a_new_session_row_keeps_its_kind_and_transcript_path() {
        let store = Store::open(&crate::test_dir("sessions-index-row")).unwrap();
        let mut s = session("251202-1ndx", "demo", "Orca", false);
        s.path = Some("/data/sessions/chat/demo/2025/12/251202-1ndx/transcript.jsonl".into());
        store.insert_session(&s).unwrap();
        let got = store.session(&s.id).unwrap().unwrap();
        assert_eq!(got.kind, "chat");
        assert_eq!(got.path.as_deref(), Some("/data/sessions/chat/demo/2025/12/251202-1ndx/transcript.jsonl"));
    }


    fn scratch_repo(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let ws = crate::test_dir(tag);
        let repo = ws.join("app");
        std::fs::create_dir_all(&repo).unwrap();
        let g = |args: &[&str]| crate::project::git(&repo, args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("calc.py"), "a\nb\nc\n").unwrap();
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "init"]);
        (ws, repo)
    }

    fn git_under(dir: &Path, ceiling: &Path, args: &[&str]) -> anyhow::Result<String> {
        let ceiling = std::path::absolute(ceiling).unwrap_or_else(|_| ceiling.to_path_buf());
        let out = std::process::Command::new("git")
            .args(["-C", &dir.to_string_lossy()])
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CEILING_DIRECTORIES", ceiling)
            .output()?;
        if !out.status.success() {
            anyhow::bail!("git {} in {} exited {}", args.join(" "), dir.display(), out.status.code().unwrap_or(-1));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    }

    fn loaded_with(ws: &Path, repos: &[&str]) -> LoadedProject {
        LoadedProject {
            name: "demo".into(),
            workspace: ws.to_string_lossy().into_owned(),
            file: String::new(),
            repo: repos.first().copied().unwrap_or("").into(),
            commit: String::new(),
            branch: "main".into(),
            file_text: String::new(), declaration: String::new(),
            overrides: Vec::new(),
            project: crate::project::ProjectFile {
                version: 1,
                name: "demo".into(),
                repositories: repos.iter().map(|id| crate::project::Repository { id: (*id).into(), branch: "main".into(), mode: "fast-forward".into() }).collect(),
                workflows: BTreeMap::new(),
                verifications: Vec::new(),
                roles: json!({}),
                sessions: None,
                bots: None,
                knowledges: Vec::new(),
                history_as_knowledge: None,
            },
            origins: BTreeMap::new(),
            origin_files: BTreeMap::new(),
        }
    }

    #[test]
    fn a_bot_session_s_commands_cannot_write_the_declared_repositories_git_directories_and_a_person_s_can() {
        let (ws, _repo) = scratch_repo("sessions-readonly-git");
        let loaded = loaded_with(&ws, &["app", "knowledge"]);
        let mut bot = session("261223-b0t3", "demo", "Nightwatch", false);
        bot.kind = "bot".into();
        bot.bot_name = Some("nightwatch".into());
        assert_eq!(session_readonly_git(&loaded, &bot), vec![ws.join("app").join(".git"), ws.join("knowledge").join(".git")], "the main checkouts' git directories and nothing else: their working trees stay writable");
        bot.kind = "chat".into();
        bot.bot_name = None;
        assert_eq!(session_readonly_git(&loaded, &bot), Vec::<PathBuf>::new(), "a person's session owns its checkouts");
    }

    #[test]
    fn a_sessions_thinking_starts_at_the_roles_pin_else_medium() {
        let pinned = RoleSpec { id: "developer".into(), thinking: Some("High".into()), ..Default::default() };
        assert_eq!(choose_session_thinking(&pinned), "high");
        let plain = RoleSpec { id: "developer".into(), ..Default::default() };
        assert_eq!(choose_session_thinking(&plain), "medium");
    }

    #[test]
    fn a_sessions_permission_is_the_request_s_else_the_projects_else_the_roles_else_the_sandbox() {
        let (ws, _repo) = scratch_repo("sessions-default-permission");
        let mut loaded = loaded_with(&ws, &["app"]);
        let writer = RoleSpec { id: "developer".into(), permission: Some("workspace-write".into()), ..Default::default() };
        let reader = RoleSpec { id: "reviewer".into(), permission: Some("read-only".into()), ..Default::default() };
        let extended = RoleSpec { id: "wide".into(), permission: Some("extended".into()), ..Default::default() };
        let bare = RoleSpec { id: "bare".into(), ..Default::default() };
        // Nothing declared: today's behaviour, the role's permission, else the sandbox.
        assert_eq!(choose_session_permission(None, &loaded, &writer).unwrap(), "workspace-write");
        assert_eq!(choose_session_permission(None, &loaded, &reader).unwrap(), "read-only", "a read-only role keeps read-only sessions by default");
        assert_eq!(choose_session_permission(None, &loaded, &extended).unwrap(), "workspace-write", "extended is the same sandbox for a session");
        assert_eq!(choose_session_permission(None, &loaded, &bare).unwrap(), "workspace-write", "no role permission: the default");
        // The request chooses, among the session's vocabulary only.
        assert_eq!(choose_session_permission(Some(" full-access "), &loaded, &reader).unwrap(), "full-access");
        for bad in ["extended", "root"] {
            let e = choose_session_permission(Some(bad), &loaded, &writer).unwrap_err();
            assert!(e.contains(&format!("{bad:?}")) && e.contains("full-access"), "{e}");
        }
        assert_eq!(choose_session_permission(Some("  "), &loaded, &reader).unwrap(), "read-only", "a blank request is no request");
        // The project's [sessions] permission is the default over the role's.
        loaded.project.sessions = Some(crate::project::SessionsDef { role: Some("reviewer".into()), bot_role: None, permission: Some("full-access".into()) });
        assert_eq!(choose_session_permission(None, &loaded, &reader).unwrap(), "full-access", "the declaration's default wins over the role");
        assert_eq!(choose_session_permission(Some("read-only"), &loaded, &reader).unwrap(), "read-only", "the request still wins over the declaration");
        loaded.project.sessions = Some(crate::project::SessionsDef { role: None, bot_role: None, permission: None });
        assert_eq!(choose_session_permission(None, &loaded, &reader).unwrap(), "read-only", "a [sessions] table without a permission changes nothing");
        // A message's turn reads the session row; a row from before the column existed falls back.
        let mut s = session("251203-fUl1", "demo", "Orca", false);
        s.permission = "full-access".into();
        assert_eq!(session_turn_permission(&s, &loaded, &reader), "full-access");
        s.permission = String::new();
        assert_eq!(session_turn_permission(&s, &loaded, &reader), "read-only", "an empty row is the default chain, never a refusal of the message");
    }

    #[tokio::test]
    async fn a_permission_change_updates_the_next_turn_and_leaves_a_system_row_in_the_transcript() {
        let data = crate::test_dir("sessions-permission-change");
        let store = Store::open(&data).unwrap();
        let id = "251203-fUl2";
        let s = session(id, "demo", "Dolphin", false);
        store.insert_session(&s).unwrap();
        change_session_permission(&store, &data, &s, "full-access").await.unwrap();
        let session = store.session(id).unwrap().unwrap();
        assert_eq!(session.permission, "full-access", "the next turn runs without the sandbox");
        assert_eq!(session_view(&session, None, None)["permission"], "full-access", "the session view shows it: the header's badge follows the view");
        let messages = session_messages_read(&store, &session).await.unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!((messages[0].role.as_str(), messages[0].text.as_str()), ("system", "permission set to full-access: commands run without the sandbox"), "the transcript records what the person chose");
        change_session_permission(&store, &data, &session, "read-only").await.unwrap();
        let messages = session_messages_read(&store, &store.session(id).unwrap().unwrap()).await.unwrap();
        assert_eq!(messages[1].text, "permission set to read-only");
    }

    #[test]
    fn an_ownership_notice_names_the_task_and_the_change() {
        assert_eq!(ownership_notice("261204-abCD", "handed to you by host"), "task 261204-abCD: handed to you by host");
        assert_eq!(ownership_notice("261204-abCD", "taken back by host; it is not yours any more"), "task 261204-abCD: taken back by host; it is not yours any more");
    }

    #[test]
    fn a_goal_change_says_the_line_and_who_set_it() {
        assert_eq!(goal_change_message(Some("daily: the whole fault suite green"), "host"), "goal set by host: daily: the whole fault suite green");
        assert_eq!(goal_change_message(None, "host"), "goal cleared by host");
    }

    #[test]
    fn a_project_root_that_is_not_a_repository_is_not_summarised() {
        let (ws, repo) = scratch_repo("sessions-context-root");
        std::fs::write(repo.join("calc.py"), "a\nB\n").unwrap();
        std::fs::write(ws.join("notes.md"), "a root note that is not in any repository\n").unwrap();
        assert!(git_under(&ws, ws.parent().unwrap(), &["rev-parse", "--verify", "HEAD"]).is_err(), "the scratch root is not a git checkout");
        let block = working_tree_context(&loaded_with(&ws, &["app"]));
        assert_eq!(block, "Changes in the working tree since the last commit (main checkout of app, branch main):\n M calc.py | 1 +, 2 -");
        assert!(!block.contains("notes.md") && !block.contains(&ws.to_string_lossy().into_owned()), "the root contributes no line: {block}");
    }

    #[test]
    fn the_context_block_lists_modified_and_untracked_files_with_their_counts() {
        let (ws, repo) = scratch_repo("sessions-context-dirty");
        std::fs::write(repo.join("calc.py"), "a\nB\n").unwrap();
        std::fs::write(repo.join("notes.txt"), "remember this\n").unwrap();
        let block = working_tree_context(&loaded_with(&ws, &["app"]));
        assert_eq!(
            block,
            "Changes in the working tree since the last commit (main checkout of app, branch main):\n M calc.py | 1 +, 2 -\n?? notes.txt"
        );
    }

    #[test]
    fn a_clean_checkout_is_one_line() {
        let (ws, _repo) = scratch_repo("sessions-context-clean");
        assert_eq!(working_tree_context(&loaded_with(&ws, &["app"])), "No uncommitted changes in app.");
    }

    #[test]
    fn a_missing_checkout_is_one_line() {
        let ws = crate::test_dir("sessions-context-missing");
        let missing = ws.join("gone");
        let expected = format!("Cannot read changes in gone: the main checkout directory {} is missing.", missing.display());
        assert_eq!(working_tree_context(&loaded_with(&ws, &["gone"])), expected);
    }

    #[tokio::test]
    async fn the_user_message_stays_exactly_typed_and_a_finished_turn_adds_no_database_row() {
        let (ws, repo) = scratch_repo("sessions-context-message");
        std::fs::write(repo.join("calc.py"), "a\nB\n").unwrap();
        let context = working_tree_context(&loaded_with(&ws, &["app"]));
        let user_text = "what did you just change?";
        let prompt = turn_prompt(&context, user_text);
        assert!(prompt.starts_with(CONTEXT_INTRO), "the context is introduced first: {prompt}");
        assert!(prompt.find(&context).unwrap() < prompt.rfind(user_text).unwrap(), "the context comes before the user's message");

        let store = Store::open(&crate::test_dir("sessions-context-store")).unwrap();
        let id = "251130-c0nt";
        store.insert_session(&session(id, "demo", "Orca", false)).unwrap();
        store.insert_session_message(&SessionMessageRow { session_id: id.into(), history_cap: None, history_dropped: None, ..msg(0, "user", user_text) }).unwrap();
        let outcome = TurnOutcome { status: "done".into(), text: "I changed calc.py.".into(), turns: 1, ..Default::default() };
        let done = finish_turn_async(&store, id, &outcome, Some(&context), "deepseek-v4-flash").await.unwrap();
        assert_eq!(done["status"], "done");
        let msgs = store.session_messages(id).unwrap();
        assert_eq!(msgs.len(), 1, "finish_turn no longer writes session_message");
        assert_eq!(msgs[0].text, user_text, "the stored user text is exactly what the person typed");
    }

    #[tokio::test]
    async fn a_done_payload_carries_the_meter_its_turn_wrote_and_nothing_when_none_was_written() {
        let store = Store::open(&crate::test_dir("sessions-done-meter")).unwrap();
        let id = "251202-m3tr";
        store.insert_session(&session(id, "demo", "Orca", false)).unwrap();
        let meter = sandbar_agent::transcript::Meter {
            turn: 1, input_tokens: Some(11), output_tokens: Some(7), measured_turns: 1, session_input_tokens: Some(11), session_output_tokens: Some(7), elapsed_s: 1, ..Default::default()
        };
        let outcome = TurnOutcome { status: "done".into(), meter: Some(meter.clone()), ..Default::default() };
        let done = finish_turn_async(&store, id, &outcome, None, "m").await.unwrap();
        assert_eq!(done["meter"], meter.row(), "the stream's done frame hands the reader the line without a reload");
        assert_eq!(done["meter"]["line"], "turn 1 · this turn 11 in · 7 out · session 11 in · 7 out · 1 s");
        let unopened = TurnOutcome { status: "error".into(), ..Default::default() };
        let done = finish_turn_async(&store, id, &unopened, None, "m").await.unwrap();
        assert!(done.get("meter").is_none(), "a turn that opened no transcript wrote no meter, and the frame says so by its absence");
    }

    /// A bot's daily ceiling counts every turn in its session: the scheduler's wake-up and a
    /// person's message both end at `finish_turn`, which charges the gateway's usage to the
    /// bot's local day. A person's own chat has no bot day. 261204-P9w9 review, finding 2.
    #[tokio::test]
    async fn a_finished_turn_in_a_bot_session_charges_the_bots_day_and_a_persons_does_not() {
        let store = Store::open(&crate::test_dir("sessions-bot-day-charge")).unwrap();
        let mut b = session("261204-b0tn", "demo", "nightwatch", false);
        b.kind = "bot".into();
        b.bot_name = Some("nightwatch".into());
        b.bot_goal = Some("watch the fault suite".into());
        store.insert_session(&b).unwrap();
        let person = session("261204-p3rs", "demo", "Orca", false);
        store.insert_session(&person).unwrap();
        let outcome = TurnOutcome {
            status: "done".into(),
            text: "looked".into(),
            turns: 1,
            usage: Some(json!({"prompt_tokens": 11, "completion_tokens": 7, "cache_read_tokens": 3})),
            ..Default::default()
        };
        let day = crate::subscriptions::day_of(chrono::Utc::now());
        finish_turn_async(&store, &b.id, &outcome, None, "m").await.unwrap();
        assert_eq!(store.bot_day_tokens(&b.id, &day).unwrap(), 21, "input, output and cached tokens are charged to the bot's day");
        finish_turn_async(&store, &person.id, &outcome, None, "m").await.unwrap();
        assert_eq!(store.bot_day_tokens(&person.id, &day).unwrap(), 0, "a person's own chat is not a bot's day");
        finish_turn_async(&store, &b.id, &outcome, None, "m").await.unwrap();
        assert_eq!(store.bot_day_tokens(&b.id, &day).unwrap(), 42, "each turn adds to the day: a person's instruction as much as a wake-up");
        let empty = TurnOutcome { status: "done".into(), ..Default::default() };
        finish_turn_async(&store, &b.id, &empty, None, "m").await.unwrap();
        assert_eq!(store.bot_day_tokens(&b.id, &day).unwrap(), 42, "a turn with no usage adds nothing");
    }

    #[test]
    fn a_session_role_defaults_to_the_projects_sessions_role_and_refuses_with_the_roles_it_has() {
        let (ws, _repo) = scratch_repo("sessions-default-role");
        let mut loaded = loaded_with(&ws, &["app"]);
        loaded.project.roles = json!({
            "developer": {"agent": "pi", "model": "deepseek-v4-flash", "permission": "workspace-write"},
            "assistant": {"agent": "pi", "model": "deepseek-v4-pro", "permission": "read-only"}
        });
        loaded.project.sessions = Some(crate::project::SessionsDef { role: Some("assistant".into()), bot_role: None, permission: None });
        assert_eq!(session_role_id(&loaded, None).unwrap(), "assistant", "the project's [sessions] role is the default");
        assert_eq!(session_role_id(&loaded, Some("developer")).unwrap(), "developer", "the request still chooses");

        loaded.project.sessions = None;
        let e = session_role_id(&loaded, None).unwrap_err();
        assert!(e.contains("developer") && e.contains("assistant") && e.contains("[sessions]"), "{e}");
    }

    #[test]
    fn the_model_defaults_to_the_roles_model_and_an_unknown_model_lists_valid_ids() {
        let available = vec!["deepseek-flash".to_owned(), "deepseek-v4-flash".to_owned(), "deepseek-v4-pro".to_owned()];
        let role = RoleSpec { id: "developer".into(), model: Some("deepseek-v4-flash".into()), ..Default::default() };
        assert_eq!(choose_session_model(None, &role, &available).unwrap(), "deepseek-v4-flash");
        assert_eq!(choose_session_model(Some("deepseek-v4-pro"), &role, &available).unwrap(), "deepseek-v4-pro");
        let refusal = choose_session_model(Some("not-a-model"), &role, &available).unwrap_err();
        assert!(refusal.contains("not-a-model"), "{refusal}");
        assert!(refusal.contains("deepseek-v4-flash") && refusal.contains("deepseek-v4-pro"), "the refusal lists valid ids: {refusal}");
        let no_role_model = RoleSpec { id: "empty".into(), model: None, ..Default::default() };
        assert!(choose_session_model(None, &no_role_model, &available).unwrap_err().contains("no model"));
    }

    #[tokio::test]
    async fn a_model_change_updates_the_next_turn_and_leaves_a_system_row_in_the_transcript() {
        let data = crate::test_dir("sessions-model-change");
        let store = Store::open(&data).unwrap();
        let id = "251130-m0d3";
        let s = session(id, "demo", "Dolphin", false);
        store.insert_session(&s).unwrap();
        change_session_model(&store, &data, &s, "deepseek-v4-pro").await.unwrap();
        let session = store.session(id).unwrap().unwrap();
        assert_eq!(session.model, "deepseek-v4-pro", "the next turn uses the new model");
        assert!(session.path.is_some());
        let messages = session_messages_read(&store, &session).await.unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!((messages[0].role.as_str(), messages[0].text.as_str()), ("system", "model set to deepseek-v4-pro"));
        assert!(!matches!(messages[0].role.as_str(), "user" | "assistant"), "the change is not a chat message");
        assert!(store.session_messages(id).unwrap().is_empty(), "new system rows are in the transcript, not session_message");
    }

    fn session(id: &str, project: &str, title: &str, ended: bool) -> SessionRow {
        SessionRow {
            id: id.into(), project: project.into(), role: "developer".into(), title: title.into(),
            model: "deepseek-v4-flash".into(), thinking: sandbar_agent::model::DEFAULT_THINKING.into(), permission: "workspace-write".into(), created_at: crate::store::now(),
            ended_at: ended.then(crate::store::now), agent_session: None,
            gateway_token_id: None, kind: "chat".into(), path: None, bot_name: None, bot_goal: None, api_token_hash: None,
        history_window: None,
        history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None,
        }
    }

    #[test]
    fn new_sessions_in_different_projects_get_different_names_from_the_list() {
        let store = Store::open(&crate::test_dir("sessions-title-projects")).unwrap();
        let mut titles = Vec::new();
        for (id, project) in [("251201-aAaa", "alpha"), ("251201-bBbb", "beta")] {
            let used = store.open_session_titles(None).unwrap();
            let title = choose_session_title(None, &used).unwrap();
            assert!(crate::names::NAMES.contains(&title.as_str()), "{title}");
            store.insert_session(&session(id, project, &title, false)).unwrap();
            titles.push(title);
        }
        assert_ne!(titles[0], titles[1], "the second project cannot reuse the first project's open name");
        let open: Vec<String> = store.sessions(None, 10).unwrap().into_iter().map(|s| s.title).collect();
        assert_eq!(open.len(), 2);
        assert!(open.contains(&titles[0]) && open.contains(&titles[1]));
    }

    #[test]
    fn when_every_name_is_taken_the_lowest_free_numbered_fallback_is_used() {
        let mut used: BTreeSet<String> = crate::names::NAMES.iter().map(|n| (*n).to_owned()).collect();
        assert_eq!(choose_session_title(None, &used).unwrap(), "Orca 2");
        used.insert("Orca 2".into());
        assert_eq!(choose_session_title(None, &used).unwrap(), "Orca 3");
    }

    #[test]
    fn a_provided_title_is_validated_and_refused_when_an_open_session_anywhere_has_it() {
        let store = Store::open(&crate::test_dir("sessions-title-taken")).unwrap();
        store.insert_session(&session("251201-aLph", "alpha", "Orca", false)).unwrap();
        let used = store.open_session_titles(None).unwrap();
        assert_eq!(used, BTreeSet::from(["Orca".to_owned()]));

        let e = choose_session_title(Some("  Orca  "), &used).unwrap_err();
        assert_eq!(e.code, "session-title-taken");
        assert!(e.message.contains("Orca") && e.message.contains("next free generated name"), "{}", e.message);
        let offered = e.message.split('"').nth(3).unwrap().to_owned();
        assert!(!used.contains(&offered), "the offered name is free: {offered}");

        let empty = choose_session_title(Some("   "), &used).unwrap_err();
        assert_eq!(empty.code, "session-title-invalid");
        assert!(empty.message.contains("empty"));
        let long = "x".repeat(61);
        let too_long = choose_session_title(Some(&long), &used).unwrap_err();
        assert_eq!(too_long.code, "session-title-invalid");
        assert!(too_long.message.contains("60"));

        let ok = choose_session_title(Some("  Harbor Seal  "), &used).unwrap();
        assert_eq!(ok, "Harbor Seal");

        store.end_session("251201-aLph").unwrap();
        let after_end = store.open_session_titles(None).unwrap();
        assert!(after_end.is_empty(), "an ended session frees its name");
        assert_eq!(choose_session_title(Some("Orca"), &after_end).unwrap(), "Orca", "only open sessions reserve a name");
    }

    #[tokio::test]
    async fn a_rename_changes_the_title_and_leaves_a_system_row_in_the_transcript() {
        let data = crate::test_dir("sessions-title-rename");
        let store = Store::open(&data).unwrap();
        let s = session("251201-r3n4", "demo", "Orca", false);
        store.insert_session(&s).unwrap();
        let used = store.open_session_titles(Some(&s.id)).unwrap();
        let title = choose_session_title(Some("Manta"), &used).unwrap();
        rename_session(&store, &data, &s, &s.title, &title).await.unwrap();
        let fresh = store.session(&s.id).unwrap().unwrap();
        assert_eq!(fresh.title, "Manta");
        let messages = session_messages_read(&store, &fresh).await.unwrap();
        assert_eq!((messages[0].role.as_str(), messages[0].text.as_str()), ("system", "renamed from Orca to Manta"));
    }

    /// A restart finds the job table and delivers finished jobs: a job whose process is gone
    /// is marked finished, its exit is queued for the session's next turn (as a steer a turn
    /// ended under is), and the transcript shows the job row on the turn that started it.
    #[tokio::test]
    async fn a_restart_finds_the_job_table_and_queues_finished_jobs_for_the_next_turn() {
        let data = crate::test_dir("sessions-recover-jobs");
        let store = Store::open(&data).unwrap();
        let id = "251203-r3c0";
        let mut s = session(id, "demo", "Orca", false);
        let path = chat_transcript_path(&data, "demo", id);
        create_transcript(&path, id, &data).await.unwrap();
        s.path = Some(path.to_string_lossy().into_owned());
        store.insert_session(&s).unwrap();
        // The previous process left a job running: its process is gone now.
        let jobs_dir = sandbar_agent::sandbox::session_control_dir(&data, id).join("jobs");
        std::fs::create_dir_all(&jobs_dir).unwrap();
        let output = jobs_dir.join("7.log");
        std::fs::write(&output, "built\ntested\n").unwrap();
        let mut dead = std::process::Command::new("sh").args(["-c", "exit 0"]).spawn().unwrap();
        let dead_pid = dead.id();
        dead.wait().unwrap();
        sandbar_agent::jobs::write_table(&jobs_dir, &[sandbar_agent::jobs::JobRecord {
            id: 7, pid: dead_pid, command: "make".into(), started_ms: sandbar_agent::transcript::now_ms() - 60_000, output,
            status: "running".into(), exit_code: None, finished_ms: None, reason: None, turn: format!("chat:{id}:1"),
        }]);
        // What `serve` does at start, after the leftover steers.
        let recovered = recover_jobs(&data).await;
        assert_eq!(recovered, sandbar_agent::jobs::Recovered { finished: 1, watching: 0 });
        let table = sandbar_agent::jobs::read_table(&jobs_dir);
        assert_eq!(table[0].status, "finished");
        let pending = read_pending_steers(&path).await.unwrap();
        assert_eq!(pending.len(), 1, "the exit is queued for the next turn");
        assert_eq!(pending[0].text, "job 7 finished · exit unknown · last 2 lines:\nbuilt\ntested");
        let rows = session_messages_read(&store, &store.session(id).unwrap().unwrap()).await.unwrap();
        let queued = rows.iter().find(|r| r.text.starts_with("job 7 finished")).expect("the session view shows the queued exit");
        assert_eq!(queued.status.as_deref(), Some("queued"));
        assert_eq!(recover_jobs(&data).await, sandbar_agent::jobs::Recovered::default(), "a second start finds nothing to settle");
    }

    /// Ending a session stops the jobs its table still names running: the process group is
    /// killed and the row says why. (A running turn stops its own jobs with it; this is a
    /// job nothing else watched, as one a restarted control plane left for the session.)
    #[tokio::test]
    async fn ending_a_session_stops_the_jobs_its_table_names() {
        use std::os::unix::process::CommandExt as _;
        let data = crate::test_dir("sessions-end-jobs");
        let store = Store::open(&data).unwrap();
        let id = "251203-eNdJ";
        store.insert_session(&session(id, "demo", "Orca", false)).unwrap();
        let jobs_dir = sandbar_agent::sandbox::session_control_dir(&data, id).join("jobs");
        std::fs::create_dir_all(&jobs_dir).unwrap();
        // A job still running, in its own process group as the bash tool starts it; a thread
        // reaps it as the serve process's watcher would.
        let mut child = std::process::Command::new("/bin/sh").args(["-c", "sleep 20"]).process_group(0).spawn().unwrap();
        let pid = child.id();
        let reaper = std::thread::spawn(move || child.wait());
        let output = jobs_dir.join("3.log");
        std::fs::write(&output, "").unwrap();
        sandbar_agent::jobs::write_table(&jobs_dir, &[JobRecord {
            id: 3, pid, command: "sleep 20".into(), started_ms: now_ms() - 5_000, output,
            status: "running".into(), exit_code: None, finished_ms: None, reason: None, turn: format!("chat:{id}:2"),
        }]);
        assert!(end_session(&store, &Gateway::new("http://127.0.0.1:1"), &RunningTurns::default(), &data, id).await.unwrap());
        let table = sandbar_agent::jobs::read_table(&jobs_dir);
        assert_eq!((table[0].status.as_str(), table[0].reason.as_deref()), ("stopped", Some("the session ended")));
        // The process is gone where this process may signal its children; a sandbox that
        // allows signals only to self refuses the kill, and the row is stopped all the same.
        let mut exited = false;
        for _ in 0..60 {
            if reaper.is_finished() {
                exited = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if exited {
            assert!(!sandbar_agent::procs::alive(pid), "the job's process is gone");
        } else {
            // The command ends by itself shortly; its reaper is left to finish with it.
            eprintln!("this process cannot signal its children (it runs under a sandbox); the kill itself waits for the host");
        }
        let _ = std::fs::remove_dir_all(data);
    }

    #[test]
    fn an_ended_session_cannot_be_renamed() {
        let ended = session("251201-eNd3", "demo", "Orca", true);
        let e = ended_title_refusal(&ended).unwrap();
        assert_eq!(e.code, "session-ended");
        assert!(e.message.contains("has ended"));
        assert!(ended_title_refusal(&session("251201-oP3n", "demo", "Dolphin", false)).is_none());
    }

}
