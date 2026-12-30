//! What a running round is doing right now, for the task view: the facts behind the step in
//! words (the tool call that is running and how long it has run, or that the model is
//! thinking), the files the round has touched in the task's worktrees, how far it got (model
//! calls, tool calls, tokens, elapsed) and the timeline of the run with the stage that is
//! current. The front-end turns the facts into words; the view carries none.
//!
//! Everything comes from what the round already writes: its transcript
//! (`sessions/tasks/<YYYY>/<MM>/<task id>/agent-<round>.jsonl`, rpi-harness's JSONL; a review
//! round's is `review-<round>.jsonl`), the progress sidecar beside it
//! (`<transcript>.progress.jsonl`: the frames of the assistant message being streamed, a
//! checkpoint line followed by appended records), `git status` of each worktree, and the
//! activity rows (which round is open, since when, and how the run before it went).
//!
//! Nothing is written and no state is kept: a view is one read of files the round's writer
//! owns, so a writer ahead of the reader is the normal case. A transcript's last line may be
//! half-written and a sidecar is republished under a read; both are read whole (one `read` of
//! one inode) and a line that does not parse is skipped, never a failure of the view. The
//! git calls take no lock and refresh no index: the round's own git must never find ours.
#![allow(unreachable_pub)]
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use crate::git_reads::{refs_raw, worktree_raw};
use crate::store::{ActivityRow, TaskRow};

/// The stages of a run, in order, as the timeline of the task view names them.
pub const STAGES: [&str; 6] = ["worked", "checks", "review", "approval", "land", "history"];
pub const WORKTREE_FILES_CAP: usize = 1000;
pub const LINE_COUNT_FILES_CAP: usize = 200;

// ---- the view ---------------------------------------------------------------

/// The tokens of the round so far, in the shape an activity row's `tokens` has: `input` is
/// the whole prompt the model read (fresh input plus cache reads and writes, what the gateway
/// accounts), `cached` the share of it read from the cache, `output` what the model wrote.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LiveTokens {
    pub input: u64,
    pub output: u64,
    pub cached: u64,
}

/// The tool call that is running now: its name and the arguments a step's words are made of
/// (the file a read, write or edit names; the command of a bash call and the description the
/// model gave it; the query of a search; the url of a fetch). An argument a tool does not
/// take is left out.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LiveTool {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// The step the round is on: its number (the model calls so far, the one in progress
/// counted), what is happening (`tool`: a tool call runs; `thinking`: the model is working
/// on its next message, or waiting to start; `writing`: the model is writing its text), how
/// long that has been going, and the tool call when one runs.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct LiveStep {
    pub number: u64,
    pub phase: String,
    pub for_s: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<LiveTool>,
}

/// One file the round has touched: `added`, `modified`, `deleted` or `renamed`, with the
/// lines added and removed (a binary file: `None`, not a zero that would read as "no change").
/// A renamed file carries the path it had (`from`) and counts as the whole file added and
/// removed, which is what its diff shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LiveFile {
    pub path: String,
    pub status: String,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
}

/// The files touched in one repository's worktree.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LiveChange {
    pub repo: String,
    pub files: Vec<LiveFile>,
    pub additions: u64,
    pub deletions: u64,
}

/// One stage of the run: `done`, `current`, `bad` (a check that went red) or `pending`, and
/// how long its rows took (the open one: so far).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LiveStage {
    pub id: &'static str,
    pub status: &'static str,
    pub elapsed_s: Option<f64>,
}

/// The live state of the open round.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LiveRound {
    /// `agent` (a developer round) or `review` (the reviewer's).
    pub kind: String,
    pub round: i64,
    pub activity_id: i64,
    pub started_at: String,
    /// Seconds since the round's row opened.
    pub elapsed_s: f64,
    /// The model that answered the round's calls, from the transcript.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub model_calls: u64,
    pub tool_calls: u64,
    pub tokens: LiveTokens,
    pub step: LiveStep,
    /// Every worktree that still exists, with its status (a repository whose worktree is
    /// gone, or that cannot be read, is left out).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<LiveChange>,
    pub timeline: Vec<LiveStage>,
}

/// The open round of a task: the last activity row, when it is an agent or review round
/// that has not finished. A row of another kind after it (a verification, a close) means the
/// open row is a crash's leftover and no round is running.
pub fn open_round(acts: &[ActivityRow]) -> Option<&ActivityRow> {
    let last = acts.last()?;
    (matches!(last.kind.as_str(), "agent" | "review") && last.status.as_deref().is_none_or(|s| s.is_empty())).then_some(last)
}

pub fn work_in_flight(acts: &[ActivityRow]) -> bool {
    acts.iter().any(|a| a.status.as_deref().is_none_or(|s| s.is_empty()) && !matches!(a.kind.as_str(), "slot" | "approval"))
}

/// The live state of the task's open round, or `None` when no round is running (the task is
/// closed, the run is between rounds, or the last row is not a round). `ws` is the project's
/// workspace, where the task's worktrees are (`<ws>/.sandbar/runs/<task>/`).
pub fn round(data_dir: &Path, ws: &Path, t: &TaskRow, acts: &[ActivityRow], now_ms: i64) -> Option<LiveRound> {
    round_with_files(data_dir, ws, t, acts, now_ms, true)
}

pub fn round_with_files(data_dir: &Path, ws: &Path, t: &TaskRow, acts: &[ActivityRow], now_ms: i64, include_files: bool) -> Option<LiveRound> {
    if t.close_state.is_some() {
        return None;
    }
    let row = open_round(acts)?;
    let kind = row.kind.as_str();
    let round_no = row.round.unwrap_or(1).max(1);
    let started_ms = ms(&row.started_at)?;
    let transcript = sandbar_agent::transcript::task_round_transcript_path(data_dir, &t.id, kind, round_no);
    let facts = read_facts(&transcript);
    let stream = read_stream(&sidecar_of(&transcript));
    let elapsed_s = ((now_ms - started_ms).max(0) as f64) / 1000.0;

    // The tool call running now: the latest one that started and has no result yet.
    let running = facts.tools.iter().filter(|c| c.ended_ms.is_none()).next_back();
    let (number, phase, since, tool) = match running {
        Some(c) => (facts.calls.len() as u64, "tool", c.started_ms, Some(live_tool(c))),
        None => {
            // The model is working on its next message. A stream with frames says what it is
            // writing and when it began; frames older than the transcript's last event belong
            // to a message committed since, and are not a stream any more.
            let last = facts.last_ms.unwrap_or(started_ms);
            match stream.filter(|s| s.last_ms >= last) {
                Some(s) => (facts.calls.len() as u64 + 1, if s.text { "writing" } else { "thinking" }, s.since_ms, None),
                None => (facts.calls.len() as u64 + 1, "thinking", last.max(started_ms), None),
            }
        }
    };
    let mut tokens = LiveTokens::default();
    for c in &facts.calls {
        tokens.input = tokens.input.saturating_add(c.input).saturating_add(c.cache_read).saturating_add(c.cache_write);
        tokens.output = tokens.output.saturating_add(c.output);
        tokens.cached = tokens.cached.saturating_add(c.cache_read);
    }
    Some(LiveRound {
        kind: kind.to_owned(),
        round: round_no,
        activity_id: row.id,
        started_at: row.started_at.clone(),
        elapsed_s,
        model: facts.calls.last().and_then(|c| c.model.clone()),
        model_calls: facts.calls.len() as u64,
        tool_calls: facts.tools.len() as u64,
        tokens,
        step: LiveStep { number, phase: phase.to_owned(), for_s: ((now_ms - since).max(0) as f64) / 1000.0, tool },
        files: if include_files { worktree_changes(ws, t) } else { Vec::new() },
        timeline: timeline(acts, now_ms),
    })
}

/// The timeline of a run from its rows: the stage whose row is open is `current`, the stages
/// before it `done` (a check that went red is `bad`), the ones after `pending`. With nothing
/// open (the run is between steps) the stage after the last one that ran is `current`.
pub fn timeline(acts: &[ActivityRow], now_ms: i64) -> Vec<LiveStage> {
    let mut stages: Vec<LiveStage> = STAGES.iter().map(|id| LiveStage { id, status: "pending", elapsed_s: None }).collect();
    let mut open_at: Option<usize> = None;
    let mut ran_through: Option<usize> = None;
    for (i, id) in STAGES.iter().enumerate() {
        let rows: Vec<&ActivityRow> = acts.iter().filter(|a| stage_of(&a.kind) == Some(*id)).collect();
        if rows.is_empty() {
            continue;
        }
        ran_through = Some(i);
        let mut elapsed = 0.0;
        let mut any = false;
        let mut open = false;
        let mut bad = false;
        for r in &rows {
            match r.status.as_deref().filter(|s| !s.is_empty()) {
                None => {
                    open = true;
                    if let Some(s) = ms(&r.started_at) {
                        elapsed += ((now_ms - s).max(0) as f64) / 1000.0;
                        any = true;
                    }
                }
                Some(status) => {
                    bad |= matches!(status, "red" | "failed" | "error");
                    if let Some(e) = r.elapsed_s {
                        elapsed += e.max(0.0);
                        any = true;
                    }
                }
            }
        }
        stages[i] = LiveStage { id, status: if bad { "bad" } else if open { "current" } else { "done" }, elapsed_s: any.then_some(elapsed) };
        if open {
            open_at = Some(i);
        }
    }
    if let Some(at) = open_at {
        for (i, stage) in stages.iter_mut().enumerate() {
            if i > at && stage.status == "done" {
                stage.status = "pending";
            }
        }
    } else if let Some(through) = ran_through {
        if let Some(next) = stages.get_mut(through + 1) {
            if next.status == "pending" {
                next.status = "current";
            }
        }
    }
    stages
}

/// The stage an activity row belongs to, by the timeline's names.
fn stage_of(kind: &str) -> Option<&'static str> {
    match kind {
        "agent" => Some("worked"),
        "review" => Some("review"),
        "approval" => Some("approval"),
        "land" => Some("land"),
        "close" => Some("history"),
        k if k.starts_with("verify") => Some("checks"),
        _ => None,
    }
}

fn ms(iso: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(iso).ok().map(|t| t.timestamp_millis())
}

fn live_tool(c: &ToolCall) -> LiveTool {
    let arg = |k: &str| c.args.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    LiveTool { name: c.name.clone(), path: arg("path"), command: arg("command"), description: arg("description"), query: arg("query"), url: arg("url") }
}

// ---- the transcript ---------------------------------------------------------

/// One model call of the round: when it began and ended, and what it used.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Call {
    end_ms: i64,
    /// The input the provider billed as fresh (the cached share is apart).
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    model: Option<String>,
}

/// One tool call: when it started and, once its result is in the transcript, when it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ToolCall {
    id: String,
    name: String,
    args: Value,
    started_ms: i64,
    ended_ms: Option<i64>,
}

/// What the transcript says so far.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Facts {
    calls: Vec<Call>,
    tools: Vec<ToolCall>,
    /// The newest moment the transcript records (a model call's end, a tool result).
    last_ms: Option<i64>,
}

/// The stream of the message being written, as the sidecar holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stream {
    since_ms: i64,
    last_ms: i64,
    /// The model is writing text (not only thinking, or preparing a tool call).
    text: bool,
}

fn sidecar_of(transcript: &Path) -> PathBuf {
    PathBuf::from(format!("{}.progress.jsonl", transcript.to_string_lossy()))
}

/// The facts of a round from its transcript. Only the lines that carry a fact are parsed:
/// a `tool_started` record, an assistant message (a model call and its usage) and a tool
/// result's identity and time (a result's text can be a whole file, and is not read). A
/// missing file is a round that has not written its first line yet: no facts.
fn read_facts(path: &Path) -> Facts {
    let Ok(bytes) = std::fs::read(path) else { return Facts::default() };
    let text = String::from_utf8_lossy(&bytes);
    let mut facts = Facts::default();
    for line in text.lines() {
        // The head of a line names its kind: the keys come in the writer's order, and a line's
        // text (a prompt, a result) comes after the head. What a head names is checked again
        // once the line is parsed, so a text that happens to spell a key is not mistaken.
        let head = line.get(..360).unwrap_or(line);
        if head.starts_with("{\"kind\":\"record\"") && head.contains("\"type\":\"tool_started\"") {
            let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
            if v["type"] != "tool_started" {
                continue;
            }
            let (id, name) = (v["toolCallId"].as_str().unwrap_or(""), v["toolName"].as_str().unwrap_or(""));
            if id.is_empty() {
                continue;
            }
            facts.tools.push(ToolCall { id: id.to_owned(), name: name.to_owned(), args: v["effectiveArgs"].clone(), started_ms: v["timestamp"].as_i64().unwrap_or(0), ended_ms: None });
        } else if head.starts_with("{\"kind\":\"entry\"") && head.contains("\"type\":\"message\"") {
            if head.contains("\"message\":{\"kind\":\"assistant\"") {
                let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
                let m = &v["message"];
                if m["kind"] != "assistant" {
                    continue;
                }
                let u = &m["usage"];
                let n = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
                let end_ms = v["timestamp"].as_i64().unwrap_or(0);
                facts.last_ms = Some(facts.last_ms.unwrap_or(i64::MIN).max(end_ms));
                facts.calls.push(Call {
                    end_ms,
                    input: n("input"),
                    output: n("output"),
                    cache_read: n("cacheRead").max(n("cache_read")),
                    cache_write: n("cacheWrite").max(n("cache_write")),
                    model: m["model"].as_str().map(str::to_owned),
                });
            } else if head.contains("\"message\":{\"kind\":\"tool_result\"") {
                let (Some(id), Some(at)) = (json_str_after(head, "toolCallId"), json_num_after(head, "timestamp")) else { continue };
                if let Some(c) = facts.tools.iter_mut().rev().find(|c| c.id == id && c.ended_ms.is_none()) {
                    c.ended_ms = Some(at);
                }
                facts.last_ms = Some(facts.last_ms.unwrap_or(i64::MIN).max(at));
            }
        }
    }
    facts
}

/// The value of a string field in the head of a JSON line (`"key":"value"`), without parsing
/// the line: a tool call id has no escapes.
fn json_str_after<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let i = s.find(&format!("\"{key}\":\""))? + key.len() + 4;
    let rest = &s[i..];
    let end = rest.find('"')?;
    Some(&rest[..end])
}

/// The value of an integer field in the head of a JSON line (`"key":123`).
fn json_num_after(s: &str, key: &str) -> Option<i64> {
    let i = s.find(&format!("\"{key}\":"))? + key.len() + 3;
    let digits: String = s[i..].trim_start().chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
    digits.parse().ok()
}

/// The assistant stream the sidecar holds, if any: the frames still in progress, reduced in
/// order (the checkpoint line, then the records appended after it). The newest stream says
/// whether the model is writing text and when it began.
fn read_stream(path: &Path) -> Option<Stream> {
    let bytes = std::fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let mut lines = text.lines();
    let checkpoint = serde_json::from_str::<Value>(lines.next()?).ok()?;
    let mut streams: BTreeMap<u64, Vec<(&str, i64)>> = BTreeMap::new();
    for frame in checkpoint["state"]["frames"].as_array().into_iter().flatten() {
        apply_frame(&mut streams, frame);
    }
    for line in lines {
        // The last line may be half-written: it is skipped like any other that does not parse.
        if let Ok(v) = serde_json::from_str::<Value>(line) {
            apply_frame(&mut streams, &v);
        }
    }
    let (_, frames) = streams.into_iter().max_by_key(|(_, f)| f.last().map(|(_, ts)| *ts).unwrap_or(i64::MIN))?;
    let first = frames.first()?.1;
    let (last_kind, last) = *frames.last()?;
    Some(Stream { since_ms: first, last_ms: last, text: last_kind.starts_with("text") })
}

/// Fold one progress record: a frame joins its stream; the clear markers retire one stream
/// or the whole run (their messages are committed, so they are not in progress any more).
fn apply_frame(streams: &mut BTreeMap<u64, Vec<(&str, i64)>>, v: &Value) {
    let index = v["streamIndex"].as_u64().unwrap_or(0);
    match v["op"].as_str().unwrap_or("") {
        "append" => {
            // The frame's kind as one of four words, so nothing borrows the record.
            let kind = match v["frame"]["type"].as_str().unwrap_or("") {
                k if k.starts_with("text") => "text",
                k if k.starts_with("thinking") => "thinking",
                k if k.starts_with("toolcall") => "toolcall",
                _ => "other",
            };
            let at = v["timestamp"].as_i64().unwrap_or(0);
            streams.entry(index).or_default().push((kind, at));
        }
        "clear_stream" => {
            streams.remove(&index);
        }
        "clear_run" => streams.clear(),
        _ => {}
    }
}

// ---- the worktrees ----------------------------------------------------------

/// The status of the task's worktrees: every repository whose worktree still exists, with
/// the files it touched. The paths are resolved the way every other step resolves them
/// (`<ws>/.sandbar/runs/<task>/<task>-<repo>`); a worktree that is gone or cannot be read
/// is left out.
fn worktree_changes(ws: &Path, t: &TaskRow) -> Vec<LiveChange> {
    let mut out = Vec::new();
    for w in t.worktrees.as_array().map(|a| a.iter().collect::<Vec<_>>()).unwrap_or_default() {
        let Some(repo) = w.get("repo").and_then(Value::as_str) else { continue };
        let dir = crate::types::task_worktree_dir(&ws.join(".sandbar/runs").join(&t.id), &t.id, repo);
        if !dir.join(".git").exists() {
            continue;
        }
        let Ok(mut files) = changed_files(&dir, true) else { continue };
        let additions = files.iter().filter_map(|f| f.additions).sum();
        let deletions = files.iter().filter_map(|f| f.deletions).sum();
        files.truncate(WORKTREE_FILES_CAP);
        out.push(LiveChange { repo: repo.to_owned(), files, additions, deletions });
    }
    out
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct WorktreeState {
    pub repo: String,
    pub head: String,
    pub files: Vec<LiveFile>,
    pub additions: u64,
    pub deletions: u64,
    pub total_files: usize,
    pub truncated: bool,
}

pub fn worktree_state(ws: &Path, t: &TaskRow, busy: bool) -> Vec<WorktreeState> {
    let mut out = Vec::new();
    for w in t.worktrees.as_array().map(|a| a.iter().collect::<Vec<_>>()).unwrap_or_default() {
        let Some(repo) = w.get("repo").and_then(Value::as_str) else { continue };
        let dir = crate::types::task_worktree_dir(&ws.join(".sandbar/runs").join(&t.id), &t.id, repo);
        if !dir.join(".git").exists() {
            continue;
        }
        let Ok(mut files) = changed_files(&dir, busy) else { continue };
        let head = refs_bytes(&dir, &["rev-parse", "HEAD"], &[0]).map(|b| String::from_utf8_lossy(&b).trim().to_owned()).unwrap_or_default();
        let additions = files.iter().filter_map(|f| f.additions).sum();
        let deletions = files.iter().filter_map(|f| f.deletions).sum();
        let total_files = files.len();
        let truncated = total_files > WORKTREE_FILES_CAP;
        files.truncate(WORKTREE_FILES_CAP);
        out.push(WorktreeState { repo: repo.to_owned(), head, files, additions, deletions, total_files, truncated });
    }
    out
}

/// The files a worktree's round touched, against HEAD: `git status` for what changed and
/// how, `git diff --numstat` for the lines of the tracked ones, a line count for the new
/// files (a binary file has no count). Renames are listed once, at their new path.
fn changed_files(dir: &Path, busy: bool) -> anyhow::Result<Vec<LiveFile>> {
    changed_files_under(dir, None, busy)
}

fn changed_files_under(dir: &Path, ceiling: Option<&Path>, busy: bool) -> anyhow::Result<Vec<LiveFile>> {
    let status = worktree_bytes(dir, ceiling, &["status", "--porcelain=v1", "-z", "--untracked-files=all"], &[0], busy)?;
    let numstat = worktree_bytes(dir, ceiling, &["diff", "--numstat", "--no-renames", "HEAD"], &[0], busy)?;
    let text = String::from_utf8_lossy(&numstat);
    let mut counted: BTreeMap<&str, (Option<u64>, Option<u64>)> = BTreeMap::new();
    for line in text.lines() {
        let mut it = line.splitn(3, '\t');
        let (Some(x), Some(y), Some(p)) = (it.next(), it.next(), it.next()) else { continue };
        let count = |s: &str| (s != "-").then(|| s.parse::<u64>().unwrap_or(0));
        counted.insert(p, (count(x), count(y)));
    }
    let mut files = Vec::new();
    let mut counted_lines = 0usize;
    for (code, path, from) in status_entries(&status) {
        let (x, y) = (code[0], code[1]);
        let any = |c: char| x == c || y == c;
        let (status, from) = if any('R') || any('C') {
            ("renamed", from)
        } else if x == '?' || any('A') {
            ("added", None)
        } else if any('D') {
            ("deleted", None)
        } else {
            ("modified", None)
        };
        let at = |p: &str| counted.get(p).copied();
        let (additions, deletions) = match status {
            // A new file is not in a diff against HEAD: its lines are counted here.
            "added" if counted_lines < LINE_COUNT_FILES_CAP => {
                counted_lines += 1;
                (line_count(&dir.join(&path)), Some(0))
            }
            "added" => (None, Some(0)),
            // A rename counts as the whole file added and removed, which is what its diff shows.
            "renamed" => (at(&path).and_then(|c| c.0), from.as_deref().and_then(at).and_then(|c| c.1)),
            _ => (at(&path).and_then(|c| c.0), at(&path).and_then(|c| c.1)),
        };
        files.push(LiveFile { path, status: status.to_owned(), additions, deletions, from });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

/// How many new files the standing diff patches in, and how large one may be. A round that
/// wrote a build tree no `.gitignore` covers must not turn every poll into thousands of
/// patches: the file list still names every file, the diff shows these first ones.
pub const NEW_FILE_PATCHES: usize = 200;
pub const NEW_FILE_PATCH_BYTES: u64 = 1024 * 1024;

/// The diff of a worktree as it stands against `base_commit`: what the rounds committed and
/// what is not committed yet (a running round's work), for every file or for `path` only.
/// A file the round added and has not committed is not in a diff against a commit, so each
/// is shown as the new file it is, after the tracked changes: at most `max_files` of them,
/// none larger than `max_bytes`.
pub fn standing_diff_bounded(dir: &Path, base: &str, path: Option<&str>, max_files: usize, max_bytes: u64, busy: bool) -> anyhow::Result<String> {
    let mut args = vec!["diff", base];
    if let Some(p) = path {
        args.extend(["--", p]);
    }
    let mut text = String::from_utf8_lossy(&worktree_bytes(dir, None, &args, &[0], busy)?).into_owned();
    // `git status` lists the files in path order, so the ones shown are a stable prefix.
    for file in untracked_files(dir, busy)?.iter().filter(|f| path.is_none_or(|p| p == f.as_str())).take(max_files) {
        let small = std::fs::symlink_metadata(dir.join(file)).map(|m| m.len() <= max_bytes).unwrap_or(false);
        if small {
            text.push_str(&new_file_patch(dir, file, busy)?);
        }
    }
    Ok(text)
}

/// `standing_diff_bounded` with the bounds every reader uses.
pub fn standing_diff(dir: &Path, base: &str, path: Option<&str>, busy: bool) -> anyhow::Result<String> {
    standing_diff_bounded(dir, base, path, NEW_FILE_PATCHES, NEW_FILE_PATCH_BYTES, busy)
}

/// The files `git status` lists as untracked (and not ignored): what a round added and has
/// not committed, which a diff against a commit cannot show.
pub fn untracked_files(dir: &Path, busy: bool) -> anyhow::Result<Vec<String>> {
    let status = worktree_bytes(dir, None, &["status", "--porcelain=v1", "-z", "--untracked-files=all"], &[0], busy)?;
    Ok(status_entries(&status).into_iter().filter(|(code, _, _)| *code == ['?', '?']).map(|(_, path, _)| path).collect())
}

/// The patch that shows a file as newly added (`git diff --no-index` against the empty
/// file). Git answers 1 for "there are differences", which here is the only good answer.
pub fn new_file_patch(dir: &Path, path: &str, busy: bool) -> anyhow::Result<String> {
    let bytes = worktree_bytes(dir, None, &["diff", "--no-index", "--", "/dev/null", path], &[0, 1], busy)?;
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(text)
}

/// The entries of `git status --porcelain=v1 -z`: the two status letters, the path, and the
/// path a rename or copy had (the record then carries both, the new one first).
fn status_entries(raw: &[u8]) -> Vec<([char; 2], String, Option<String>)> {
    let text = String::from_utf8_lossy(raw);
    let mut parts = text.split('\0').filter(|p| !p.is_empty());
    let mut out = Vec::new();
    while let Some(entry) = parts.next() {
        let mut chars = entry.chars();
        let (Some(x), Some(y)) = (chars.next(), chars.next()) else { continue };
        // One space separates the letters from the path; the path keeps its own leading spaces.
        let path = chars.skip(1).collect::<String>();
        let from = (matches!(x, 'R' | 'C') || matches!(y, 'R' | 'C')).then(|| parts.next().map(str::to_owned)).flatten();
        out.push(([x, y], path, from));
    }
    out
}

/// `git` in `dir`, its stdout as it came (a `-z` listing keeps its NULs); an exit status in
/// `ok` is as good as 0 (git answers 1 for a `--no-index` diff that found differences).
/// The call takes no optional lock and refreshes no index: the round's own git must never
/// find ours in its way.
fn git_bytes(dir: &Path, args: &[&str], ok: &[i32]) -> anyhow::Result<Vec<u8>> {
    git_bytes_under(dir, None, args, ok)
}

fn worktree_bytes(dir: &Path, ceiling: Option<&Path>, args: &[&str], ok: &[i32], busy: bool) -> anyhow::Result<Vec<u8>> {
    match ceiling {
        Some(ceiling) => git_bytes_under(dir, Some(ceiling), args, ok),
        None => worktree_raw(dir, args, busy, || git_bytes(dir, args, ok).map(|b| String::from_utf8_lossy(&b).into_owned())).map(|t| t.into_bytes()),
    }
}

fn refs_bytes(dir: &Path, args: &[&str], ok: &[i32]) -> anyhow::Result<Vec<u8>> {
    refs_raw(dir, args, || git_bytes(dir, args, ok).map(|b| String::from_utf8_lossy(&b).into_owned())).map(|t| t.into_bytes())
}

fn git_bytes_under(dir: &Path, ceiling: Option<&Path>, args: &[&str], ok: &[i32]) -> anyhow::Result<Vec<u8>> {
    let mut cmd = std::process::Command::new("git");
    cmd.args(["-C", &dir.to_string_lossy()]).args(args).env("GIT_TERMINAL_PROMPT", "0").env("GIT_OPTIONAL_LOCKS", "0");
    if let Some(ceiling) = ceiling {
        let ceiling = std::path::absolute(ceiling).unwrap_or_else(|_| ceiling.to_path_buf());
        cmd.env("GIT_CEILING_DIRECTORIES", ceiling);
    }
    let out = cmd.output().map_err(|e| anyhow::anyhow!("cannot run git in {}: {e}", dir.display()))?;
    let code = out.status.code().unwrap_or(-1);
    if !out.status.success() && !ok.contains(&code) {
        anyhow::bail!("git {} in {} exited {}: {}", args.join(" "), dir.display(), out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(out.stdout)
}

/// The lines of a new file, as the numstat of an addition counts them; a binary file or one
/// that cannot be read has no count.
fn line_count(path: &Path) -> Option<u64> {
    use std::io::Read;
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() {
        return Some(1);
    }
    if meta.len() > 32 * 1024 * 1024 {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    let n = file.by_ref().take(8000).read_to_end(&mut bytes).ok()?;
    if n == 0 {
        return Some(0);
    }
    if bytes.contains(&0) {
        return None;
    }
    std::io::copy(&mut file, &mut bytes).ok()?;
    let mut lines = bytes.iter().filter(|b| **b == b'\n').count() as u64;
    if bytes.last() != Some(&b'\n') {
        lines += 1;
    }
    Some(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const T0: i64 = 1_796_000_000_000;

    fn at(offset_ms: i64) -> i64 {
        T0 + offset_ms
    }

    /// The instant `offset_ms` into the fixture, as the rows' timestamps are.
    fn iso(offset_ms: i64) -> String {
        chrono::DateTime::<chrono::Utc>::from_timestamp_millis(at(offset_ms)).unwrap().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    }

    /// An assistant entry as rpi-harness writes it, with the tool calls it made and its usage
    /// (fresh input, output, cache read).
    fn assistant(offset_ms: i64, calls: &[(&str, &str, &str)], usage: (u64, u64, u64)) -> String {
        let calls: Vec<String> = calls.iter().map(|(id, name, args)| format!("{{\"type\":\"toolCall\",\"id\":\"{id}\",\"name\":\"{name}\",\"arguments\":{args}}}")).collect();
        format!(
            "{{\"kind\":\"entry\",\"lane\":\"main\",\"type\":\"message\",\"id\":\"a{offset_ms}\",\"seq\":1,\"parentId\":null,\"timestamp\":{},\"message\":{{\"kind\":\"assistant\",\"role\":\"assistant\",\"content\":[{{\"type\":\"thinking\",\"thinking\":\"hmm\"}}{}],\"api\":\"openai-completions\",\"provider\":\"sandbar-gateway\",\"model\":\"glm-5.4\",\"usage\":{{\"input\":{},\"output\":{},\"cacheRead\":{},\"cacheWrite\":0,\"totalTokens\":0}},\"stopReason\":\"tooluse\",\"timestamp\":{}}}}}",
            at(offset_ms),
            calls.iter().map(|c| format!(",{c}")).collect::<String>(),
            usage.0,
            usage.1,
            usage.2,
            at(offset_ms - 900),
        )
    }

    fn started(offset_ms: i64, id: &str, name: &str, args: &str) -> String {
        format!("{{\"kind\":\"record\",\"type\":\"tool_started\",\"id\":\"r{offset_ms}\",\"seq\":2,\"lane\":\"main\",\"timestamp\":{},\"runId\":\"run\",\"assistantEntryId\":\"a1\",\"toolIndex\":0,\"toolCallId\":\"{id}\",\"toolName\":\"{name}\",\"effectiveArgs\":{args},\"resultEntryId\":\"x\",\"replay\":\"never\"}}", at(offset_ms))
    }

    fn result(offset_ms: i64, id: &str, text: &str) -> String {
        format!("{{\"kind\":\"entry\",\"lane\":\"main\",\"type\":\"message\",\"id\":\"x{offset_ms}\",\"seq\":3,\"parentId\":\"a1\",\"timestamp\":{},\"message\":{{\"kind\":\"tool_result\",\"role\":\"toolResult\",\"toolCallId\":\"{id}\",\"toolName\":\"bash\",\"content\":[{{\"type\":\"text\",\"text\":\"{text}\"}}],\"details\":{{}},\"isError\":false,\"timestamp\":{}}}}}", at(offset_ms), at(offset_ms))
    }

    fn header() -> String {
        "{\"kind\":\"header\",\"version\":4,\"id\":\"261203-liv1-agent-1\",\"createdAt\":0,\"cwd\":\"/nowhere\",\"progressFormat\":\"assistant-progress-v1\"}".to_owned()
    }

    fn write(path: &Path, lines: &[String]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut text = lines.join("\n");
        text.push('\n');
        std::fs::write(path, text).unwrap();
    }

    fn task(id: &str, worktrees: Value) -> TaskRow {
        TaskRow {
            id: id.into(),
            project: "demo".into(),
            created_by: "host".into(),
            owner: None,
            created_at: iso(0),
            tags: json!([]),
            title: "Live".into(),
            desc: String::new(),
            spec_files: json!([]),
            model_overrides: json!({}),
            workflow: "quickdev".into(),
            workflow_id: Some("wf".into()),
            worktrees,
            rounds: 1,
            close_state: None,
            modified_at: iso(0),
            interrupts: 0, bases: serde_json::json!({}),
        }
    }

    fn row(task: &str, id: i64, kind: &str, round: i64, started_ms: i64, status: Option<&str>) -> ActivityRow {
        ActivityRow {
            id,
            task_id: task.into(),
            kind: kind.into(),
            round: Some(round),
            started_at: iso(started_ms),
            elapsed_s: status.map(|_| 0.0),
            tokens: None,
            turns: None,
            status: status.map(str::to_owned),
            result: None,
            attempts: None,
            reason: None,
            attempt: Some(1),
        }
    }

    fn frame(seq: u64, stream: u64, kind: &str, offset_ms: i64) -> String {
        format!("{{\"id\":\"f{seq}\",\"seq\":{seq},\"lane\":\"main\",\"timestamp\":{},\"runId\":\"run\",\"streamIndex\":{stream},\"op\":\"append\",\"frame\":{{\"type\":\"{kind}\",\"contentIndex\":0,\"delta\":\"x\"}}}}", at(offset_ms))
    }

    fn checkpoint(seq: u64, frames: &[String]) -> String {
        format!("{{\"format\":\"assistant-progress-v1\",\"session_id\":\"x\",\"state\":{{\"sequence\":{seq},\"frames\":[{}]}}}}", frames.join(","))
    }

    #[test]
    fn a_tool_call_running_is_the_step_with_how_long_it_has_run() {
        let d = crate::test_dir("live-tool");
        let t = task("261203-liv1", json!([]));
        let transcript = sandbar_agent::transcript::task_round_transcript_path(&d, &t.id, "agent", 1);
        let mut lines = vec![
            header(),
            "{\"kind\":\"record\",\"type\":\"operation_started\",\"id\":\"o\",\"seq\":1,\"lane\":\"main\",\"timestamp\":0,\"intent\":{\"kind\":\"run\",\"originalPrompt\":[{\"kind\":\"user\",\"role\":\"user\",\"content\":\"do it, even a line that says \\\"type\\\":\\\"tool_started\\\"\"}]}}".to_owned(),
            assistant(1_000, &[("c1", "read", "{\"path\":\"README.md\"}")], (3_000, 100, 64)),
            "{\"kind\":\"record\",\"type\":\"assistant_frame\",\"id\":\"b1\",\"seq\":4,\"lane\":\"main\",\"timestamp\":0,\"runId\":\"run\",\"streamIndex\":0,\"op\":\"commit_stream\",\"frame\":{\"entryId\":\"a1000\"}}".to_owned(),
            started(1_100, "c1", "read", "{\"path\":\"README.md\"}"),
            result(1_400, "c1", "readme text"),
            assistant(3_000, &[("c2", "edit", "{\"path\":\"ui/src/ui/chat.rs\",\"edits\":[{\"oldText\":\"a\",\"newText\":\"b\"}]}")], (10_000, 200, 9_000)),
            started(3_100, "c2", "edit", "{\"path\":\"ui/src/ui/chat.rs\",\"edits\":[{\"oldText\":\"a\",\"newText\":\"b\"}]}"),
        ];
        // The last line is half-written, as a reader ahead of the writer sees it.
        lines.push("{\"kind\":\"entry\",\"lane\":\"main\",\"type\":\"mes".to_owned());
        write(&transcript, &lines);
        let acts = vec![row(&t.id, 7, "agent", 1, 0, None)];

        let live = round(&d, &d, &t, &acts, at(15_000)).expect("a round is open");
        assert_eq!((live.kind.as_str(), live.round, live.activity_id), ("agent", 1, 7));
        assert_eq!(live.elapsed_s, 15.0);
        assert_eq!(live.model_calls, 2, "the half-written line is nothing");
        assert_eq!(live.tool_calls, 2);
        assert_eq!(live.tokens, LiveTokens { input: 3_000 + 64 + 10_000 + 9_000, output: 300, cached: 9_064 }, "the whole prompt the model read, as the gateway accounts it");
        assert_eq!(live.model.as_deref(), Some("glm-5.4"));
        assert_eq!((live.step.number, live.step.phase.as_str()), (2, "tool"), "the second model call's tool call is the step");
        assert_eq!(live.step.for_s, 11.9);
        let tool = live.step.tool.as_ref().expect("the running tool call");
        assert_eq!(tool.name, "edit");
        assert_eq!(tool.path.as_deref(), Some("ui/src/ui/chat.rs"));
        assert_eq!((tool.command.as_ref(), tool.description.as_ref()), (None, None));
        assert!(live.files.is_empty(), "no worktree: no files, not an error");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn while_the_model_thinks_the_step_is_the_next_one_and_the_sidecar_says_what_it_writes() {
        let d = crate::test_dir("live-thinking");
        let t = task("261203-liv1", json!([]));
        let transcript = sandbar_agent::transcript::task_round_transcript_path(&d, &t.id, "agent", 1);
        write(
            &transcript,
            &[
                header(),
                assistant(1_000, &[("c1", "bash", "{\"command\":\"cargo test\",\"description\":\"Run the tests\"}")], (3_000, 100, 64)),
                started(1_100, "c1", "bash", "{\"command\":\"cargo test\",\"description\":\"Run the tests\"}"),
                result(1_400, "c1", "a b c"),
            ],
        );
        let acts = vec![row(&t.id, 7, "agent", 1, 0, None)];

        // No sidecar: the model is thinking since the last thing that happened.
        let live = round(&d, &d, &t, &acts, at(9_000)).unwrap();
        assert_eq!((live.step.number, live.step.phase.as_str()), (2, "thinking"));
        assert_eq!(live.step.for_s, 7.6, "since the tool result at 1.4 s");
        assert_eq!(live.tokens.input, 3_064);

        // A sidecar whose stream holds thinking frames: the stream began at 2 000 ms.
        write(&sidecar_of(&transcript), &[checkpoint(4, &[]), frame(5, 1, "start", 2_000), frame(6, 1, "thinking_delta", 2_500)]);
        let live = round(&d, &d, &t, &acts, at(9_000)).unwrap();
        assert_eq!((live.step.number, live.step.phase.as_str()), (2, "thinking"));
        assert_eq!(live.step.for_s, 7.0, "since the stream's first frame");

        // Text frames in the checkpoint, then a half-written record: the model is writing.
        write(&sidecar_of(&transcript), &[checkpoint(6, &[frame(6, 1, "text_delta", 2_500)]), "{\"half-wri".to_owned()]);
        let live = round(&d, &d, &t, &acts, at(9_000)).unwrap();
        assert_eq!(live.step.phase, "writing");

        // Frames older than the transcript's last event belong to a message committed since.
        write(&sidecar_of(&transcript), &[checkpoint(4, &[frame(4, 0, "text_delta", 500)])]);
        let live = round(&d, &d, &t, &acts, at(9_000)).unwrap();
        assert_eq!((live.step.phase.as_str(), live.step.for_s), ("thinking", 7.6));

        // A tool call that streams its arguments is still the model thinking.
        write(&sidecar_of(&transcript), &[checkpoint(6, &[]), frame(7, 2, "toolcall_start", 5_000), frame(8, 2, "toolcall_delta", 5_100)]);
        let live = round(&d, &d, &t, &acts, at(9_000)).unwrap();
        assert_eq!((live.step.phase.as_str(), live.step.for_s), ("thinking", 4.0));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_open_round_is_the_last_row_and_only_while_it_is_open() {
        let t = "261203-liv1";
        assert_eq!(open_round(&[row(t, 1, "agent", 1, 0, None)]).map(|r| r.id), Some(1));
        assert_eq!(open_round(&[row(t, 1, "agent", 1, 0, Some("done")), row(t, 2, "verify:x", 1, 5, None)]).map(|r| r.id), None, "a verification is not a round");
        assert_eq!(open_round(&[row(t, 1, "agent", 1, 0, None), row(t, 2, "verify:x", 1, 5, None)]).map(|r| r.id), None, "an open agent row a later row follows is a crash's leftover");
        assert_eq!(open_round(&[row(t, 1, "review", 2, 0, None)]).map(|r| r.kind.as_str()), Some("review"), "a review round is a round");
        assert_eq!(open_round(&[]).map(|r| r.id), None);

        // A closed task has no live round, whatever its rows say.
        let d = crate::test_dir("live-closed");
        let mut closed = task(t, json!([]));
        closed.close_state = Some("completed".into());
        assert!(round(&d, &d, &closed, &[row(t, 1, "agent", 1, 0, None)], at(0)).is_none());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_timeline_marks_the_open_stage_current_and_the_rest_around_it() {
        let t = "261203-liv1";
        let acts = vec![row(t, 1, "agent", 1, 0, Some("done")), row(t, 2, "verify:tests", 1, 60_000, Some("green")), row(t, 3, "review", 1, 70_000, None)];
        let tl = timeline(&acts, at(100_000));
        let said: Vec<(&str, &str)> = tl.iter().map(|s| (s.id, s.status)).collect();
        assert_eq!(said, [("worked", "done"), ("checks", "done"), ("review", "current"), ("approval", "pending"), ("land", "pending"), ("history", "pending")]);
        assert_eq!(tl[2].elapsed_s, Some(30.0), "the open stage counts to now");
        assert_eq!(tl[3].elapsed_s, None, "a stage that did not run has no time");

        let acts = vec![row(t, 1, "agent", 2, 0, None), row(t, 2, "agent", 1, -50_000, Some("done")), row(t, 3, "verify:tests", 1, -40_000, Some("red"))];
        let tl = timeline(&acts, at(10_000));
        let said: Vec<(&str, &str)> = tl.iter().map(|s| (s.id, s.status)).collect();
        assert_eq!(said, [("worked", "current"), ("checks", "bad"), ("review", "pending"), ("approval", "pending"), ("land", "pending"), ("history", "pending")], "a red check stays red through the rework");
        assert_eq!(tl[0].elapsed_s, Some(10.0), "the stage's time is the open round's so far");
        assert_eq!(tl[1].elapsed_s, Some(0.0));

        let acts = vec![row(t, 1, "agent", 1, 0, Some("done")), row(t, 2, "preserve_wip", 1, 5_000, Some("done"))];
        let tl = timeline(&acts, at(10_000));
        assert_eq!(tl.iter().map(|s| s.status).collect::<Vec<_>>(), ["done", "current", "pending", "pending", "pending", "pending"], "between steps the run heads for the next stage; a row of no stage is nothing");
        assert!(timeline(&[], 0).iter().all(|s| s.status == "pending"));
    }

    #[test]
    fn the_worktree_status_lists_added_modified_and_deleted_files_with_their_counts() {
        let d = crate::test_dir("live-status");
        let repo = d.join("app");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        let g = |a: &[&str]| crate::project::git(&repo, a).unwrap();
        g(&["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("tracked.txt"), "a\nb\n").unwrap();
        std::fs::write(repo.join("src/main.rs"), "fn main(){}\n").unwrap();
        std::fs::write(repo.join(".gitignore"), "target/\n").unwrap();
        std::fs::write(repo.join("src/keep.txt"), "kept\n").unwrap();
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
        std::fs::write(repo.join("tracked.txt"), "a\nB\nc\n").unwrap();
        std::fs::write(repo.join("src/new file.rs"), "new\nfile\n\nno newline at the end").unwrap();
        std::fs::write(repo.join("src/blob.bin"), b"bin\0ary").unwrap();
        std::fs::remove_file(repo.join("src/main.rs")).unwrap();
        std::fs::create_dir_all(repo.join("target/debug")).unwrap();
        std::fs::write(repo.join("target/debug/ignored"), "x").unwrap();
        std::os::unix::fs::symlink("tracked.txt", repo.join("link.txt")).unwrap();
        g(&["mv", "src/keep.txt", "src/kept.txt"]);

        let files = changed_files(&repo, true).unwrap();
        let said: Vec<(&str, &str, Option<u64>, Option<u64>)> = files.iter().map(|f| (f.status.as_str(), f.path.as_str(), f.additions, f.deletions)).collect();
        assert_eq!(
            said,
            vec![
                ("added", "link.txt", Some(1), Some(0)),
                ("added", "src/blob.bin", None, Some(0)),
                ("renamed", "src/kept.txt", Some(1), Some(1)),
                ("deleted", "src/main.rs", Some(0), Some(1)),
                ("added", "src/new file.rs", Some(4), Some(0)),
                ("modified", "tracked.txt", Some(2), Some(1)),
            ],
            "by path; an unchanged tracked file and an ignored one are not listed; a path with a space is not quoted"
        );
        assert_eq!(files[2].from.as_deref(), Some("src/keep.txt"), "a rename says where it came from");

        // A directory that is not a git checkout cannot be read: not a worktree.
        let empty = d.join("not-a-repo");
        std::fs::create_dir_all(&empty).unwrap();
        assert!(changed_files_under(&empty, Some(d.as_path()), true).is_err());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_new_files_patch_and_the_untracked_list_are_what_a_diff_against_a_commit_cannot_show() {
        let d = crate::test_dir("live-untracked");
        let repo = d.join("app");
        std::fs::create_dir_all(repo.join("sub")).unwrap();
        let g = |a: &[&str]| crate::project::git(&repo, a).unwrap();
        g(&["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("f"), "one\n").unwrap();
        std::fs::write(repo.join(".gitignore"), "target/\n").unwrap();
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
        let base = g(&["rev-parse", "HEAD"]);
        std::fs::write(repo.join("g.rs"), "fn g(){}\n").unwrap();
        std::fs::write(repo.join("sub/h.rs"), "fn h(){}\n").unwrap();
        std::fs::create_dir_all(repo.join("target")).unwrap();
        std::fs::write(repo.join("target/ignored"), "x\n").unwrap();

        assert_eq!(untracked_files(&repo, true).unwrap(), vec!["g.rs".to_owned(), "sub/h.rs".to_owned()], "every untracked file, none that is ignored");
        let patch = new_file_patch(&repo, "g.rs", true).unwrap();
        assert!(patch.starts_with("diff --git a/g.rs b/g.rs\nnew file mode 100644\n"), "{patch}");
        assert!(patch.contains("--- /dev/null\n+++ b/g.rs\n@@ -0,0 +1 @@\n+fn g(){}\n"), "{patch}");
        assert!(patch.ends_with('\n'), "a patch ends where the next one can be appended");
        assert!(new_file_patch(&repo, "missing.rs", true).unwrap_or_default().is_empty(), "a file that is not there is no patch");

        // The worktree as it stands: the tracked change against the base commit, then each new file.
        std::fs::write(repo.join("f"), "one\ntwo\n").unwrap();
        let all = standing_diff(&repo, &base, None, true).unwrap();
        assert!(all.starts_with("diff --git a/f b/f\n"), "{all}");
        assert!(all.contains("+two\n"), "{all}");
        assert!(all.find("diff --git a/g.rs b/g.rs").unwrap() < all.find("diff --git a/sub/h.rs b/sub/h.rs").unwrap(), "the new files follow in path order: {all}");
        assert!(!all.contains("target/ignored"), "{all}");
        let one = standing_diff(&repo, &base, Some("sub/h.rs"), true).unwrap();
        assert!(one.starts_with("diff --git a/sub/h.rs b/sub/h.rs\nnew file mode") && !one.contains("b/g.rs"), "{one}");
        let tracked = standing_diff(&repo, &base, Some("f"), true).unwrap();
        assert!(tracked.contains("b/f") && !tracked.contains("h.rs"), "{tracked}");

        // The bounds: a count, and a size. The files beyond the count, and the ones too large,
        // are not patched in (the tracked change always is); one file asked for by name is
        // shown when it is within them, and is no patch when it is not.
        std::fs::write(repo.join("sub/big.txt"), "01234567890123456789\n").unwrap();
        let first_only = standing_diff_bounded(&repo, &base, None, 1, 1 << 20, true).unwrap();
        assert!(first_only.contains("+two") && first_only.contains("b/g.rs") && !first_only.contains("sub/"), "the files beyond the count are left out: {first_only}");
        let none = standing_diff_bounded(&repo, &base, None, 0, 1 << 20, true).unwrap();
        assert!(none.contains("+two") && !none.contains("b/g.rs") && !none.contains("sub/"), "the tracked change stays: {none}");
        let sized = standing_diff_bounded(&repo, &base, None, 200, 10, true).unwrap();
        assert!(sized.contains("b/g.rs") && sized.contains("b/sub/h.rs") && !sized.contains("big.txt"), "a file over the size is left out: {sized}");
        assert!(!standing_diff_bounded(&repo, &base, Some("sub/big.txt"), 200, 10, true).unwrap().contains("big.txt"), "one file asked for by name is no patch beyond the size");
        assert!(standing_diff_bounded(&repo, &base, Some("sub/big.txt"), 200, 1 << 20, true).unwrap().contains("b/sub/big.txt"));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_task_worktrees_that_exist_are_read_and_the_ones_gone_are_left_out() {
        let d = crate::test_dir("live-worktrees");
        let ws = d.join("ws");
        let repo = ws.join("app");
        std::fs::create_dir_all(&repo).unwrap();
        let g = |a: &[&str]| crate::project::git(&repo, a).unwrap();
        g(&["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("f"), "one\n").unwrap();
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
        let base = g(&["rev-parse", "HEAD"]);
        let id = "261203-liv2".to_owned();
        let wt = crate::types::task_worktree_dir(&ws.join(".sandbar/runs").join(&id), &id, "app");
        crate::worktrees::create(&repo, &wt, &base).unwrap();
        std::fs::write(wt.join("f"), "one\ntwo\n").unwrap();
        std::fs::write(wt.join("g.rs"), "fn g(){}\n").unwrap();
        let t = task(&id, json!([{"repo": "app", "branch": "main", "base_commit": base, "commit": null}, {"repo": "gone", "branch": "main", "base_commit": base, "commit": null}]));
        let acts = vec![ActivityRow { id: 3, task_id: id.clone(), kind: "agent".into(), round: Some(1), started_at: crate::store::now(), elapsed_s: None, tokens: None, turns: None, status: None, result: None, attempts: None, reason: None, attempt: Some(1) }];

        let live = round(&d.join("home"), &ws, &t, &acts, chrono::Utc::now().timestamp_millis()).unwrap();
        let repos: Vec<&str> = live.files.iter().map(|c| c.repo.as_str()).collect();
        assert_eq!(repos, ["app"], "the worktree that does not exist is left out, the other is read");
        let c = &live.files[0];
        let said: Vec<(&str, &str)> = c.files.iter().map(|f| (f.status.as_str(), f.path.as_str())).collect();
        assert_eq!(said, [("modified", "f"), ("added", "g.rs")]);
        assert_eq!((c.additions, c.deletions), (2, 0));
        assert_eq!(live.timeline[0].status, "current");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_worktrees_file_list_is_capped_and_keeps_totals_without_duplicating_live_files() {
        let d = crate::test_dir("live-worktree-cap");
        let ws = d.join("ws");
        let repo = ws.join("app");
        std::fs::create_dir_all(&repo).unwrap();
        let g = |a: &[&str]| crate::project::git(&repo, a).unwrap();
        g(&["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("f"), "one\n").unwrap();
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
        let base = g(&["rev-parse", "HEAD"]);
        let id = "261223-cap1".to_owned();
        let wt = crate::types::task_worktree_dir(&ws.join(".sandbar/runs").join(&id), &id, "app");
        crate::worktrees::create(&repo, &wt, &base).unwrap();
        let extra = WORKTREE_FILES_CAP + 50;
        std::fs::create_dir_all(wt.join(".sdk-tmp")).unwrap();
        for i in 0..extra {
            std::fs::write(wt.join(format!(".sdk-tmp/file-{i:05}-with-a-longer-name.rs")), "one\n").unwrap();
        }
        let t = task(&id, json!([{"repo": "app", "branch": "main", "base_commit": base, "commit": null}]));
        let state = worktree_state(&ws, &t, true);
        assert_eq!(state.len(), 1);
        assert_eq!(state[0].files.len(), WORKTREE_FILES_CAP);
        assert_eq!(state[0].total_files, extra);
        assert!(state[0].truncated);
        assert_eq!(state[0].additions, LINE_COUNT_FILES_CAP as u64);
        let bytes = serde_json::to_vec(&state).unwrap().len();
        assert!(bytes < 512 * 1024, "a capped worktree list stays small: {bytes} bytes");
        let live_files = worktree_changes(&ws, &t);
        assert_eq!(live_files[0].files.len(), WORKTREE_FILES_CAP);

        let acts = vec![ActivityRow { id: 3, task_id: id.clone(), kind: "agent".into(), round: Some(1), started_at: crate::store::now(), elapsed_s: None, tokens: None, turns: None, status: None, result: None, attempts: None, reason: None, attempt: Some(1) }];
        let without = round_with_files(&d.join("home"), &ws, &t, &acts, chrono::Utc::now().timestamp_millis(), false).unwrap();
        assert!(without.files.is_empty());
        let value = serde_json::to_value(&without).unwrap();
        assert!(value.get("files").is_none(), "empty live files are omitted from JSON: {value}");
        let with = round(&d.join("home"), &ws, &t, &acts, chrono::Utc::now().timestamp_millis()).unwrap();
        assert_eq!(with.files[0].files.len(), WORKTREE_FILES_CAP);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_worktree_state_is_read_with_no_round_open() {
        let d = crate::test_dir("live-worktree-state");
        let ws = d.join("ws");
        let repo = ws.join("app");
        std::fs::create_dir_all(&repo).unwrap();
        let g = |a: &[&str]| crate::project::git(&repo, a).unwrap();
        g(&["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("f"), "one\n").unwrap();
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
        let base = g(&["rev-parse", "HEAD"]);
        let id = "261203-liv3".to_owned();
        let wt = crate::types::task_worktree_dir(&ws.join(".sandbar/runs").join(&id), &id, "app");
        crate::worktrees::create(&repo, &wt, &base).unwrap();
        std::fs::write(wt.join("f"), "one\ntwo\n").unwrap();
        let t = task(&id, json!([{"repo": "app", "branch": "main", "base_commit": base, "commit": null}]));
        let acts = vec![row(&id, 1, "agent", 1, 0, Some("done")), row(&id, 2, "verify:tests", 1, 5_000, None)];

        assert!(round(&d.join("home"), &ws, &t, &acts, at(9_000)).is_none(), "a verification is not a round");
        let state = worktree_state(&ws, &t, true);
        assert_eq!(state.len(), 1, "{state:?}");
        assert_eq!(state[0].repo, "app");
        assert_eq!(state[0].head, base, "the worktree's HEAD is what a candidate was computed from");
        let said: Vec<(&str, &str)> = state[0].files.iter().map(|f| (f.status.as_str(), f.path.as_str())).collect();
        assert_eq!(said, [("modified", "f")]);
        assert_eq!((state[0].additions, state[0].deletions), (1, 0));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_round_without_a_transcript_yet_is_thinking_from_its_start() {
        let d = crate::test_dir("live-empty");
        let t = task("261203-liv1", json!([]));
        let acts = vec![row(&t.id, 7, "agent", 1, 0, None)];
        let live = round(&d, &d, &t, &acts, at(2_500)).unwrap();
        assert_eq!((live.model_calls, live.tool_calls), (0, 0));
        assert_eq!(live.tokens, LiveTokens::default());
        assert_eq!(live.model, None);
        assert_eq!((live.step.number, live.step.phase.as_str()), (1, "thinking"));
        assert_eq!(live.step.for_s, 2.5);
        let v = serde_json::to_value(&live).unwrap();
        assert!(v["step"].get("tool").is_none(), "no tool call: the field is left out, not a null");
        assert!(v.get("model").is_none());
        let _ = std::fs::remove_dir_all(d);
    }
}
