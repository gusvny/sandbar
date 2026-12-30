//! `sandbar task new | list | show | approve | continue | reject | diff | cancel | stop |
//! reopen | assign | keep | wait`.
#![allow(unreachable_pub)]
use std::time::Duration;

use anyhow::{Context as _, bail};
use serde_json::{Value, json};

use crate::cli::args::Args;
use crate::cli::client::{self as c, Api, arr, cut, s, tags_of, tokens_cell, u};
use crate::cli::paths::Paths;

fn flag_err(k: &str, v: &str) -> anyhow::Result<String> {
    if v.trim().is_empty() {
        bail!("--{k} must not be empty");
    }
    Ok(v.to_owned())
}

pub async fn new(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&["project", "title", "desc", "tag", "spec-file", "workflow", "repo", "as"], &["project", "title"])?;
    let mut body = json!({
        "project": flag_err("project", a.value("project").unwrap())?,
        "title": flag_err("title", a.value("title").unwrap())?,
        "desc": a.value("desc").unwrap_or(""),
        "tags": a.all("tag"),
        "spec_files": a.all("spec-file"),
        "repos": a.all("repo"),
    });
    if let Some(w) = a.value("workflow") {
        body["workflow"] = json!(flag_err("workflow", w)?);
    }
    // Before a task starts its first agent round: the round's build output (a front-end
    // `target/` is about 17 GB per worktree) is what fills the data disk. Say so when there
    // is no room; never refuse, the person may free it in another window.
    if let Ok(p) = Paths::new() {
        if let Some(warning) = crate::cli::lifecycle::low_disk_warning(&p) {
            eprintln!("{warning}");
        }
    }
    let v = api.post_as("/v1/tasks", body, a.value("as")).await?;
    println!("task {}  project {}  state {}", s(&v, "id"), s(&v, "project"), s(&v, "state"));
    if let Some(owner) = v.get("owner").and_then(Value::as_str).filter(|o| !o.is_empty()) {
        println!("  owner {owner}  branch {}", arr(&v, "worktrees").iter().map(|w| s(w, "branch").to_owned()).collect::<Vec<_>>().join(", "));
    }
    println!("  title {}", s(&v, "title"));
    let tags = tags_of(&v);
    if !tags.is_empty() {
        println!("  tags {tags}");
    }
    for f in arr(&v, "spec_files") {
        println!("  spec {f}");
    }
    for w in arr(&v, "worktrees") {
        println!("  worktree {}-{}  branch {}  base {}", s(&v, "id"), s(w, "repo"), s(w, "branch"), &cut(s(w, "base_commit"), 12));
    }
    Ok(())
}

pub async fn list(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&["project", "state", "tag", "limit"], &[])?;
    let mut q = String::new();
    if let Some(p) = a.value("project") {
        q.push_str(&format!("&project={}", urlencode(p)));
    }
    if let Some(st) = a.value("state") {
        q.push_str(&format!("&state={}", urlencode(st)));
    }
    let tags = a.all("tag").join(",");
    if !tags.is_empty() {
        q.push_str(&format!("&tags={}", urlencode(&tags)));
    }
    if let Some(l) = a.value("limit") {
        q.push_str(&format!("&limit={}", l.parse::<usize>().context("--limit must be a number")?));
    }
    let v = api.get(&format!("/v1/tasks?{q}")).await?;
    println!("{:<12} {:<10} {:<12} {:<12} {:<10} {:<8} {:<26} {}", "id", "project", "owner", "state", "close", "tags", "queue", "title");
    for t in c::list(&v, "") {
        let owner = t.get("owner").and_then(Value::as_str).filter(|o| !o.is_empty()).unwrap_or("-");
        println!("{:<12} {:<10} {:<12} {:<12} {:<10} {:<8} {:<26} {}", s(t, "id"), s(t, "project"), cut(owner, 12), s(t, "state"), if t["close_state"].is_null() { "-" } else { s(t, "close_state") }, cut(&tags_of(t), 8), cut(&queue_cell(t), 26), cut(s(t, "title"), 60));
        for w in row_warnings(t) {
            println!("    {w}");
        }
    }
    println!("{} task(s)", c::list(&v, "").len());
    Ok(())
}

/// The activity table as `task show` prints it: one line per step by default (rows of the
/// same kind and round grouped: attempt count, total time, the last row's status), or one
/// line per row with --attempts.
fn activity_lines(acts: &[Value], attempts: bool) -> Vec<String> {
    // `s` is right-aligned like the elapsed cells; every other column is left-aligned.
    const RIGHT_ALIGNED: usize = 4;
    let header = ["id", "kind", "rnd", "status", "s", "tokens i/o/c", "attempts", "turns"];
    let mut rows: Vec<(Vec<String>, String)> = Vec::new();
    if attempts {
        for x in acts {
            let reason = x.get("reason").and_then(Value::as_str).unwrap_or("");
            rows.push((
                vec![
                    u(x, "id").to_string(),
                    s(x, "kind").to_owned(),
                    round_cell(x),
                    s(x, "status").to_owned(),
                    elapsed_cell(x),
                    tokens_cell(x),
                    attempt_cell(x),
                    turns_cell(x),
                ],
                if reason.is_empty() { String::new() } else { cut(reason, 160) },
            ));
        }
    } else {
        let mut i = 0;
        while i < acts.len() {
            let x = &acts[i];
            let key = |v: &Value| (s(v, "kind").to_owned(), v.get("round").and_then(Value::as_i64));
            let k = key(x);
            let mut j = i;
            while j < acts.len() && key(&acts[j]) == k {
                j += 1;
            }
            let group = &acts[i..j];
            let last = group.last().unwrap();
            let total: f64 = group.iter().filter_map(|g| g.get("elapsed_s").and_then(Value::as_f64)).sum();
            let tokens: Vec<String> = group.iter().map(tokens_cell).filter(|t| t != "-").collect();
            let turns: i64 = group.iter().filter_map(|g| g.get("turns").and_then(Value::as_i64)).sum();
            let status = if group.len() > 1 { format!("{} ({} rows)", s(last, "status"), group.len()) } else { s(last, "status").to_owned() };
            rows.push((
                vec![
                    u(&group[0], "id").to_string(),
                    s(last, "kind").to_owned(),
                    round_cell(last),
                    status,
                    format!("{total:.2}"),
                    tokens.first().cloned().unwrap_or_else(|| "-".into()),
                    group.len().to_string(),
                    if turns > 0 { turns.to_string() } else { "-".into() },
                ],
                String::new(),
            ));
            i = j;
        }
    }
    // The widths come from the cells actually rendered, never from a fixed guess, so a
    // status such as "error (3 rows)" (or a longer one) cannot run into the time column.
    let mut widths: Vec<usize> = header.iter().map(|h| h.chars().count()).collect();
    for (cells, _) in &rows {
        for (i, cell) in cells.iter().enumerate() {
            widths[i] = widths[i].max(cell.chars().count());
        }
    }
    let render = |cells: &[String], pad_last: bool| {
        let mut line = String::from("  ");
        for (i, cell) in cells.iter().enumerate() {
            if i > 0 {
                line.push(' ');
            }
            let pad = widths[i].saturating_sub(cell.chars().count());
            let last = i + 1 == cells.len();
            if i == RIGHT_ALIGNED {
                for _ in 0..pad {
                    line.push(' ');
                }
                line.push_str(cell);
            } else {
                line.push_str(cell);
                if !last || pad_last {
                    for _ in 0..pad {
                        line.push(' ');
                    }
                }
            }
        }
        line
    };
    let mut out = Vec::with_capacity(rows.len() + 1);
    let header_cells: Vec<String> = header.iter().map(|h| (*h).to_owned()).collect();
    let mut head = render(&header_cells, attempts);
    if attempts {
        head.push_str("  reason");
    }
    out.push(head);
    for (cells, reason) in rows {
        let mut line = render(&cells, !reason.is_empty());
        if !reason.is_empty() {
            line.push_str("  ");
            line.push_str(&reason);
        }
        out.push(line);
    }
    out
}

fn round_cell(x: &Value) -> String {
    x.get("round").and_then(Value::as_i64).map(|r| r.to_string()).unwrap_or_else(|| "-".into())
}

fn turns_cell(x: &Value) -> String {
    x.get("turns").and_then(Value::as_i64).map(|r| r.to_string()).unwrap_or_else(|| "-".into())
}

fn elapsed_cell(x: &Value) -> String {
    x.get("elapsed_s").and_then(Value::as_f64).map(|e| format!("{e:.2}")).unwrap_or_else(|| "-".into())
}

fn attempt_cell(x: &Value) -> String {
    x.get("attempt").and_then(Value::as_i64).map(|n| n.to_string()).unwrap_or_else(|| "-".into())
}

/// Print a reason, with its continuation lines (a blocked agent's open questions) indented
/// under the `reason` line instead of being lost or printed unindented.
fn print_reason(r: &str) {
    let mut lines = r.lines();
    if let Some(first) = lines.next() {
        println!("  reason {first}");
    }
    for line in lines {
        println!("  {line}");
    }
}

/// The line `task show` prints for a task infrastructure interrupted at least once: how many
/// of the task's attempts the interruptions used, and where it asks a person. The detail on the
/// state line says the rest while a round is resuming ("interrupted · resuming (attempt 2 of
/// 3)").
fn interrupt_line(v: &Value) -> Option<String> {
    let n = v.get("interrupts").and_then(Value::as_i64).unwrap_or(0);
    (n > 0).then(|| format!("  interrupted by infrastructure {n} time{} (the task asks a person at {})", if n == 1 { "" } else { "s" }, crate::types::INTERRUPT_LIMIT))
}

fn slot_line(v: &Value) -> Option<String> {
    let slot = v.get("slot")?;
    (slot.get("waiting").and_then(Value::as_bool) == Some(true)).then(|| {
        let reason = slot.get("reason").and_then(Value::as_str).unwrap_or("");
        match slot.get("fronted").filter(|f| f.is_object()) {
            Some(f) => {
                let clock = |iso: &str| chrono::DateTime::parse_from_rfc3339(iso).map(|at| at.with_timezone(&chrono::Local).format("%H:%M").to_string()).unwrap_or_else(|_| iso.chars().take(5).collect());
                format!("  {reason}\n  moved to the front by {}{}", f["by"].as_str().unwrap_or("?"), f["at"].as_str().map(|at| format!(", {}", clock(at))).unwrap_or_default())
            }
            None => format!("  {reason}"),
        }
    })
}

fn queue_cell(t: &Value) -> String {
    let Some(slot) = t.get("slot").filter(|s| s.get("waiting").and_then(Value::as_bool) == Some(true)) else { return "-".into() };
    let place = slot.get("place").and_then(Value::as_i64).filter(|p| *p > 0);
    let running = slot.get("running").and_then(Value::as_i64);
    let max = slot.get("max").and_then(Value::as_i64);
    match (place, running, max) {
        (Some(p), Some(r), Some(m)) => format!("{} in line: {r} running, at most {m}", crate::types::ordinal(p)),
        _ => slot.get("reason").and_then(Value::as_str).map(str::trim).filter(|r| !r.is_empty()).unwrap_or("queued").to_owned(),
    }
}

fn row_warnings(t: &Value) -> Vec<String> {
    arr(t, "warnings").iter().filter_map(|w| w.as_str().map(|w| format!("warning {w}"))).collect()
}

/// The last owner change on a task's rows, as `task show` prints it (261204-G4Os): the
/// sentence the change recorded ("nightwatch took this task", "you took this back") and who
/// made it. `None` for a task whose owner was only ever set at creation.
pub fn last_owner_change(acts: &[Value]) -> Option<String> {
    let x = acts.iter().rev().find(|x| s(x, "kind") == "owner")?;
    let r = x.get("result")?;
    let line = r.get("line").and_then(Value::as_str).map(str::trim).filter(|l| !l.is_empty())?;
    let by = r.get("actor").and_then(Value::as_str).unwrap_or("");
    Some(if by.is_empty() { format!("  owner change: {line}") } else { format!("  owner change: {line}  by {by}") })
}

pub fn lands_on_line(v: &Value) -> String {
    let owner = v.get("owner").and_then(Value::as_str).filter(|o| !o.is_empty()).unwrap_or("-");
    let lands: Vec<String> = arr(v, "worktrees").iter().map(|w| s(w, "branch").to_owned()).filter(|b| !b.is_empty()).collect();
    format!("  owner {owner}  lands on {}", if lands.is_empty() { "-".to_owned() } else { lands.join(", ") })
}

pub fn model_lines(v: &Value) -> Vec<String> {
    let Some(m) = v.get(crate::api::MODEL_CHAIN_KEY).filter(|m| m.is_object()) else { return Vec::new() };
    let field = |k: &str| m.get(k).and_then(Value::as_str).unwrap_or("");
    let mut out = Vec::new();
    let (used, declared) = (field("used"), field("declared"));
    let switches = m.get("switches").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0);
    if !used.is_empty() || switches > 0 {
        let chain: Vec<&str> = m.get("chain").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
        out.push(format!(
            "  model {}  declared {}{}",
            if used.is_empty() { "-" } else { used },
            if declared.is_empty() { "-" } else { declared },
            if chain.len() > 1 { format!("  chain {}", chain.join(" -> ")) } else { String::new() }
        ));
    }
    for round in m.get("rounds").and_then(Value::as_array).into_iter().flatten() {
        let sources: Vec<String> = arr(round, "sources").iter().filter_map(Value::as_str).map(str::to_owned).collect();
        let model = match s(round, "model") {
            "" => "-",
            model => model,
        };
        out.push(match sources.is_empty() {
            true => format!("  round {}: {model}  (no source on record)", u(round, "round")),
            false => format!("  round {}: {model} on {}", u(round, "round"), sources.join(", ")),
        });
        for moved in arr(round, "moved_from") {
            out.push(format!("  moved from {} ({})", s(moved, "from"), s(moved, "why")));
        }
    }
    for sw in m.get("switches").and_then(Value::as_array).into_iter().flatten() {
        let round = sw.get("round").and_then(Value::as_i64).unwrap_or(0);
        let turn = match sw.get("after").and_then(Value::as_i64) {
            Some(failed) => format!("turn {failed}"),
            None => format!("turn {round}"),
        };
        let reset = sw.get("reset_at").and_then(Value::as_str).map(|r| format!("  resets at {r}")).unwrap_or_default();
        out.push(format!(
            "  model switch {turn}: {} -> {}  cause {}{reset}",
            sw.get("from").and_then(Value::as_str).unwrap_or("-"),
            sw.get("to").and_then(Value::as_str).unwrap_or("-"),
            sw.get("cause").and_then(Value::as_str).unwrap_or("-")
        ));
    }
    out
}

pub async fn show(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&["attempts"], &[])?;
    let Some(id) = a.pos(0) else { bail!("usage: sandbar task show <id>") };
    let v = api.get(&format!("/v1/tasks/{id}")).await?;
    let acts = api.get(&format!("/v1/tasks/{id}/activities")).await?;
    println!("task {}  project {}  state {}{}", s(&v, "id"), s(&v, "project"), s(&v, "state"), if s(&v, "detail").is_empty() { String::new() } else { format!(" ({})", s(&v, "detail")) });
    println!("  title {}  tags {}", s(&v, "title"), if tags_of(&v).is_empty() { "-".to_owned() } else { tags_of(&v) });
    if !s(&v, "desc").is_empty() {
        println!("  desc {}", s(&v, "desc"));
    }
    for f in arr(&v, "spec_files") {
        println!("  spec {f}");
    }
    for line in note_lines(&v) {
        println!("{line}");
    }
    let close_row = c::list(&acts, "").iter().rev().find(|x| s(x, "kind") == "close");
    let close_state = if v["close_state"].is_null() { "-".to_owned() } else { s(&v, "close_state").to_owned() };
    println!("  close_state {close_state}  workflow {}", v.get("workflow_status").and_then(Value::as_str).unwrap_or("-"));
    println!("{}", lands_on_line(&v));
    if let Some(line) = last_owner_change(c::list(&acts, "")) {
        println!("{line}");
    }
    for line in model_lines(&v) {
        println!("{line}");
    }
    if let Some(by) = v.get("approved_by").and_then(Value::as_str).filter(|b| !b.is_empty()) {
        println!("  approved_by {by}");
    }
    if let Some(line) = interrupt_line(&v) {
        println!("{line}");
    }
    if let Some(line) = slot_line(&v) {
        println!("{line}");
    }
    let close_reason = close_row.and_then(|c| c.get("result")).and_then(|r| r.get("reason")).and_then(Value::as_str);
    if let Some(r) = close_reason {
        print_reason(r);
    } else if s(&v, "state") == "awaiting_ruling" {
        if let Some(r) = v.get("reason").and_then(Value::as_str).filter(|r| !r.trim().is_empty()).map(str::to_owned).or_else(|| latest_waiting_reason(c::list(&acts, ""))) {
            print_reason(&r);
        }
    }
    // The task closed but its history is not there: said at the top, where a person reads the
    // close, not left to the close row's detail.
    if let Some(err) = v.get("history_error").and_then(Value::as_str) {
        println!("  closed, history not written: {err}");
    }
    for (repo, old, new, onto) in latest_rebases(c::list(&acts, "")) {
        println!("  rebased {repo}  {old} -> {new}  rebased onto {onto}");
    }
    // A reopen is a mutating call on this task: who reopened it, and which task it became.
    for x in c::list(&acts, "").iter().rev().filter(|x| s(x, "kind") == "reopen") {
        let as_id = x.pointer("/result/reopened_as").and_then(Value::as_str).unwrap_or("-");
        let by = x.pointer("/result/actor").and_then(Value::as_str).unwrap_or("-");
        println!("  reopened as {as_id}  by {by}");
    }
    for w in arr(&v, "worktrees") {
        println!("  worktree {}-{}  branch {}  base {}  commit {}", s(&v, "id"), s(w, "repo"), s(w, "branch"), &cut(s(w, "base_commit"), 12), if s(w, "commit").is_empty() { "- (not landed)".to_owned() } else { cut(s(w, "commit"), 12) });
        let wip_branch = w.get("wip_branch").and_then(Value::as_str).filter(|b| !b.is_empty());
        if let Some(b) = wip_branch {
            let tip = w.get("wip_commit").and_then(Value::as_str).unwrap_or("");
            let tip = if tip.is_empty() { "-".to_owned() } else { cut(tip, 12) };
            println!("  wip {}  branch {}  commit {}", s(w, "repo"), b, tip);
        }
        if let Some(p) = w.get("wip_patch").and_then(Value::as_str).filter(|p| !p.is_empty()) {
            println!("  wip {}  patch {p}", s(w, "repo"));
        }
        let kept_branch = w.get("kept_branch").and_then(Value::as_str).filter(|b| !b.is_empty());
        if let Some(b) = kept_branch {
            let tip = w.get("kept_commit").or_else(|| w.get("kept_sha")).and_then(Value::as_str).unwrap_or("");
            if w.get("kept").and_then(Value::as_bool) == Some(false) {
                println!("  kept {}  branch {b}  tip {}  NOT moved: {}", s(w, "repo"), cut(tip, 12), w.get("kept_note").and_then(Value::as_str).unwrap_or("the branch points at another commit"));
            } else {
                println!("  kept {}  branch {b}  tip {}", s(w, "repo"), cut(tip, 12));
            }
        }
    }
    for red in arr(&v, "reds") {
        println!("  red {red}");
    }
    for w in arr(&v, "warnings").iter().filter_map(|w| w.as_str()) {
        println!("  warning {w}");
    }
    for line in finding_lines(&v) {
        println!("{line}");
    }
    for line in review_lines(&v) {
        println!("{line}");
    }
    for line in approval_lines(&v) {
        println!("{line}");
    }
    println!("  activities{}:", if a.has("attempts") { " (one line per attempt)" } else { " (grouped per step; --attempts expands)" });
    for l in activity_lines(c::list(&acts, ""), a.has("attempts")) {
        println!("{l}");
    }
    for x in c::list(&acts, "").iter().rev().filter(|x| s(x, "kind") == "land") {
        if let Some(note) = x.pointer("/result/main_checkout").and_then(Value::as_str) {
            println!("  main checkout {}  {}", x.pointer("/result/repo").and_then(Value::as_str).unwrap_or(""), note);
        }
    }
    match close_row.and_then(|c| c.get("result")) {
        Some(r) if !r.get("history_path").and_then(Value::as_str).unwrap_or("").is_empty() => {
            println!("  history {}", s(r, "history_path"));
            if let Some(c) = r.get("history_committed").and_then(Value::as_str) {
                println!("  history committed {c}");
            }
            if let Some(sk) = r.get("history_skipped").and_then(Value::as_str) {
                println!("  history not committed: {sk}");
            }
        }
        // Closed without a history file: say what the row gives, never "the task is not closed".
        // When the write itself failed, the reason is the "closed, history not written" line
        // above; here it is enough to say there is no file.
        Some(r) => match r.get("history_error").and_then(Value::as_str) {
            Some(_) => println!("  history (not written)"),
            None => {
                let why = r.get("history_skipped").and_then(Value::as_str).unwrap_or("the close recorded no history path");
                println!("  history (not written: {why})");
            }
        },
        None => println!("  history (not written: the task is not closed)"),
    }
    Ok(())
}

/// `sandbar task keep <id>`: say where the task's work is kept, per repository. Refuses by
/// name when the task kept nothing (no repository changed, a branch of that name already
/// pointed elsewhere, or the task closed before sandbar kept work by task id).
pub async fn keep(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&[], &[])?;
    let Some(id) = a.pos(0) else { bail!("usage: sandbar task keep <id>") };
    let v = api.get(&format!("/v1/tasks/{id}")).await?;
    let mut found = 0usize;
    let mut notes = Vec::new();
    for w in arr(&v, "worktrees") {
        let repo = s(w, "repo");
        let branch = w.get("kept_branch").and_then(Value::as_str).filter(|b| !b.is_empty());
        let kept = w.get("kept").and_then(Value::as_bool).unwrap_or_else(|| branch.is_some() && w.get("kept_note").is_none());
        if let Some(b) = branch {
            let tip = w.get("kept_commit").or_else(|| w.get("kept_sha")).and_then(Value::as_str).unwrap_or("");
            if kept {
                println!("  {repo}  branch {b}  tip {tip}");
                found += 1;
            } else {
                notes.push(format!("{repo}: {}", w.get("kept_note").and_then(Value::as_str).unwrap_or("branch already existed and was not moved")));
            }
        } else if let Some(note) = w.get("kept_note").and_then(Value::as_str) {
            notes.push(format!("{repo}: {note}"));
        }
    }
    if found > 0 {
        for n in notes {
            println!("  not kept {n}");
        }
        return Ok(());
    }
    if v.get("close_state").map_or(true, Value::is_null) {
        bail!("not-closed: task {id} is not closed; its worktrees are still live, so there is no kept branch yet");
    }
    let old = arr(&v, "worktrees").iter().all(|w| w.get("kept_checked").is_none());
    if !notes.is_empty() {
        bail!("kept-nothing: task {id} kept no branch: {}", notes.join("; "));
    }
    if old {
        bail!("no-kept-branch: task {id} was closed before this change; it has no branch sandbar/{id}");
    }
    bail!("kept-nothing: task {id} kept no branch: no repository changed")
}

/// The decision `task show` prints: approved/rejected on the approval row, cancelled on the
/// close row. A decision with no recorded actor (an old task or a test helper) prints nothing.
pub fn decision_line(v: &Value) -> Option<String> {
    let a = v.get("approval").filter(|x| x.is_object())?;
    let actor = a.get("actor").and_then(Value::as_str).filter(|a| !a.is_empty())?;
    let verb = match a.get("decision").and_then(Value::as_str)? {
        "approve" | "approved" => "approved",
        "continue" | "continued" => "continued",
        "reject" | "rejected" => "rejected",
        "cancel" | "cancelled" | "canceled" => "cancelled",
        _ => return None,
    };
    Some(format!("  {verb} by {actor}"))
}

/// The line `task show` prints while the task waits: the two commands the wait takes. A
/// stopped round (or the rework limit) continues or rejects; a clean review waits for the
/// approval that lands. The word is the control plane's, read from the task's rows on every
/// execution (261203-cYsS); a server that says nothing takes the approve, as it always did.
fn waiting_line(id: &str, waiting_for: Option<&str>) -> String {
    if crate::types::WaitKind::parse(waiting_for.unwrap_or("")).is_some_and(crate::types::WaitKind::continues) {
        format!("  the round stopped; continue it: sandbar task continue {id} | sandbar task reject {id} --reason …")
    } else {
        format!("  waiting for your approval: sandbar task approve {id} | sandbar task reject {id} --reason …")
    }
}

/// The approval block of `task show`: one change summary line per repository, the
/// verifications as the reviewer sees them, who decided, and — when the task waits — the
/// two commands.
pub fn approval_lines(v: &Value) -> Vec<String> {
    let decision = decision_line(v);
    let a = match v.get("approval").filter(|x| x.is_object()) {
        Some(a) if a["required"] == true || a["waiting"] == true => a,
        _ => return decision.into_iter().collect(),
    };
    let mut out = Vec::new();
    for c in arr(a, "changes") {
        let files: Vec<String> = arr(c, "files").iter().map(|f| format!("{} +{} −{}", s(f, "path"), u(f, "additions"), u(f, "deletions"))).collect();
        out.push(format!("  changes {}  base {} -> {}  {} file(s), +{} −{}: {}", s(c, "repo"), cut(s(c, "base_commit"), 12), cut(s(c, "commit"), 12), files.len(), u(c, "additions"), u(c, "deletions"), files.join(", ")));
    }
    if out.is_empty() {
        out.push("  changes none".to_owned());
    }
    let vs: Vec<String> = arr(a, "verifications").iter().map(|x| format!("{}: {}", s(x, "id"), s(x, "status"))).collect();
    if !vs.is_empty() {
        out.push(format!("  verifications {}", vs.join(", ")));
    }
    if let Some(d) = decision {
        out.push(d);
    }
    if a["waiting"] == true {
        out.push(waiting_line(&s(v, "id"), a.get("waiting_for").and_then(Value::as_str)));
    }
    out
}

/// The findings of red verification rows, one line each: file, line, rule and the already
/// redacted excerpt. Built-in tools put them in their activity result; this reads the
/// task view's `verifications` array (also present on `approval.verifications`).
pub fn finding_lines(v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for x in arr(v, "verifications") {
        if s(x, "status").eq_ignore_ascii_case("green") {
            continue;
        }
        let findings = arr(x, "findings");
        if findings.is_empty() {
            if let Some(e) = x.get("error").and_then(Value::as_str).filter(|e| !e.is_empty()) {
                out.push(format!("  finding {}: {e}", s(x, "id")));
            } else if s(x, "status") == crate::builtin::NOT_RUN {
                out.push(format!("  not run {}  {}", s(x, "id"), x.get("reason").and_then(Value::as_str).filter(|r| !r.trim().is_empty()).unwrap_or(crate::builtin::NOT_KNOWN)));
            }
            continue;
        }
        for f in findings {
            let line = f.get("line").and_then(Value::as_u64).map(|n| n.to_string()).unwrap_or_else(|| "-".into());
            out.push(format!("  finding {} {}:{} {} {}", s(x, "id"), s(f, "file"), line, s(f, "rule"), s(f, "excerpt")));
        }
    }
    out
}

/// The review block of `task show`: how many rounds ran, how many findings block now, one
/// line per finding with its disposition, and one line per non-blocking note.
pub fn note_lines(v: &Value) -> Vec<String> {
    let notes = arr(v, "notes");
    if notes.is_empty() {
        return Vec::new();
    }
    let mut out = vec!["  notes (added after the brief; a note takes effect from the next round):".to_owned()];
    for n in notes {
        out.push(format!("  note {}  by {}: {}", s(n, "at"), s(n, "actor"), s(n, "text")));
    }
    out
}

pub fn review_lines(v: &Value) -> Vec<String> {
    let Some(r) = v.get("review").filter(|x| x.is_object()) else { return Vec::new() };
    let rounds = r.get("rounds").and_then(Value::as_i64).unwrap_or(0);
    let findings = arr(r, "findings");
    let notes = arr(r, "notes");
    if rounds == 0 && findings.is_empty() && notes.is_empty() {
        return Vec::new();
    }
    let mut out = vec![format!("  review {rounds} round(s), {} blocking now", r.get("blocking_now").and_then(Value::as_u64).unwrap_or(0))];
    for f in findings {
        let where_ = if s(f, "file").is_empty() { "-".to_owned() } else { format!("{}:{}", s(f, "file"), u(f, "line")) };
        let disposition = f.get("disposition").and_then(Value::as_str).filter(|d| !d.trim().is_empty()).unwrap_or("open");
        let disposition = match f.get("answer").and_then(Value::as_str).filter(|a| !a.trim().is_empty()) {
            Some(a) => format!("{disposition} ({a})"),
            None => disposition.to_owned(),
        };
        out.push(format!(
            "  finding round {} [{}] {} — {} — {}",
            f.get("round").and_then(Value::as_i64).unwrap_or(0),
            if f.get("blocking").and_then(Value::as_bool).unwrap_or(false) { "blocking" } else { "non-blocking" },
            where_,
            s(f, "title"),
            disposition,
        ));
    }
    for n in notes {
        let where_ = if s(n, "file").is_empty() { "-".to_owned() } else { format!("{}:{}", s(n, "file"), u(n, "line")) };
        out.push(format!(
            "  note round {} — {} — {}",
            n.get("round").and_then(Value::as_i64).unwrap_or(0),
            where_,
            s(n, "title"),
        ));
    }
    out
}

/// The last non-empty reason on an open task's rows: the conflict, the red check after a
/// rebase, or the landing refusal. `task show` prints it while the task waits again.
pub fn latest_waiting_reason(acts: &[Value]) -> Option<String> {
    acts.iter().rev().find_map(|a| a.get("reason").and_then(Value::as_str).map(str::trim).filter(|r| !r.is_empty()).map(str::to_owned))
}

/// Every clean rebase recorded on the task's rows, oldest first: (repo, approved commit,
/// rebased commit, the branch tip it was rebased onto).
pub fn latest_rebases(acts: &[Value]) -> Vec<(String, String, String, String)> {
    acts.iter().filter(|a| s(a, "kind") == "rebase" && s(a, "status") == "rebased").filter_map(|a| {
        let r = a.get("result")?;
        Some((s(r, "repo").to_owned(), s(r, "old_commit").to_owned(), s(r, "new_commit").to_owned(), s(r, "onto").to_owned()))
    }).collect()
}

/// `sandbar task approve <id>`: land a change its review found nothing blocking. Refused by
/// name (409) anywhere else: where a round stopped, `task continue` is the way on (the one
/// Approve button used to mean both, and closed a stalled task).
pub async fn approve(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&["as"], &[])?;
    let Some(id) = a.pos(0) else { bail!("usage: sandbar task approve <id> [--as <actor>]") };
    let v = api.post_as(&format!("/v1/tasks/{id}/approve"), json!({}), a.value("as")).await?;
    if !s(&v, "message").is_empty() {
        println!("{}", s(&v, "message"));
    }
    println!("task {}  state {}  close_state {}", s(&v, "id"), s(&v, "state"), if v["close_state"].is_null() { "- (still open)".to_owned() } else { s(&v, "close_state").to_owned() });
    println!("  follow it with: sandbar task wait {}", s(&v, "id"));
    for w in arr(&v, "worktrees") {
        if !s(w, "commit").is_empty() {
            println!("  landed {}  {} -> {}", s(w, "repo"), cut(s(w, "base_commit"), 12), cut(s(w, "commit"), 12));
        }
    }
    Ok(())
}

/// `sandbar task continue <id>`: start the next round of a task whose agent or review
/// round stopped (its budget, a stall, a failure) or that stopped at the rework limit. The
/// round runs from the work the stopped one left; nothing lands on it. Refused by name
/// (409) where nothing stopped: at the approval gate, `task approve` is the way on.
pub async fn continue_task(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&["as"], &[])?;
    let Some(id) = a.pos(0) else { bail!("usage: sandbar task continue <id> [--as <actor>]") };
    let v = api.post_as(&format!("/v1/tasks/{id}/continue"), json!({}), a.value("as")).await?;
    if !s(&v, "message").is_empty() {
        println!("{}", s(&v, "message"));
    }
    println!("task {}  state {}  close_state {}", s(&v, "id"), s(&v, "state"), if v["close_state"].is_null() { "- (still open)".to_owned() } else { s(&v, "close_state").to_owned() });
    println!("  follow it with: sandbar task wait {}", s(&v, "id"));
    Ok(())
}

pub async fn note(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&["as"], &[])?;
    let Some(id) = a.pos(0) else { bail!("usage: sandbar task note <id> \"<text>\" [--as <actor>]") };
    let Some(text) = a.pos(1) else { bail!("usage: sandbar task note <id> \"<text>\" [--as <actor>]") };
    let v = api.post_as(&format!("/v1/tasks/{id}/notes"), json!({ "text": text }), a.value("as")).await?;
    let note = v.get("note").cloned().unwrap_or(Value::Null);
    println!("task {}  note {}  by {} at {}", s(&v, "id"), s(&note, "text"), s(&note, "actor"), s(&note, "at"));
    if let Some(notice) = v.get("notice").and_then(Value::as_str).filter(|n| !n.is_empty()) {
        println!("  {notice}");
    }
    Ok(())
}

pub async fn set_jira(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&["as"], &[])?;
    let Some(id) = a.pos(0) else { bail!("usage: sandbar task set-jira <id> <JIRA>") };
    let Some(jira) = a.pos(1) else { bail!("usage: sandbar task set-jira <id> <JIRA>") };
    let v = api.patch_as(&format!("/v1/tasks/{id}"), json!({"jira": jira}), a.value("as")).await?;
    println!("task {}  jira {}", s(&v, "id"), v.get("jira").and_then(Value::as_str).unwrap_or(""));
    Ok(())
}

pub async fn reject(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&["reason", "as"], &[])?;
    let Some(id) = a.pos(0) else { bail!("usage: sandbar task reject <id> --reason \"…\" [--as <actor>]") };
    let reason = a.value("reason").map(str::trim).filter(|r| !r.is_empty()).context("reject needs --reason \"…\" (it goes on the task and in the history)")?;
    let v = api.post_as(&format!("/v1/tasks/{id}/reject"), json!({ "reason": reason }), a.value("as")).await?;
    println!("task {}  state {}  close_state {}  reason {}", s(&v, "id"), s(&v, "state"), s(&v, "close_state"), s(&v, "reason"));
    Ok(())
}

/// `sandbar task diff <id> [--repo <id>] [-- <path>]`: the unified diff, as text.
pub async fn diff(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&["repo"], &[])?;
    let Some(id) = a.pos(0) else { bail!("usage: sandbar task diff <id> [--repo <id>] [-- <path>]") };
    let mut q = String::new();
    if let Some(r) = a.value("repo") {
        q.push_str(&format!("&repo={}", urlencode(r)));
    }
    if let Some(p) = a.pos(1) {
        q.push_str(&format!("&path={}", urlencode(p)));
    }
    print!("{}", api.text(&format!("/v1/tasks/{id}/diff?{q}")).await?);
    Ok(())
}

/// `sandbar task stop <id> [--as <actor>]`: stop the running agent or review round. The
/// work is kept and the task stays open; cancel closes it.
pub async fn stop(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&["as"], &[])?;
    let Some(id) = a.pos(0) else { bail!("usage: sandbar task stop <id> [--as <actor>]") };
    let v = api.post_as(&format!("/v1/tasks/{id}/stop"), json!({}), a.value("as")).await?;
    println!("task {}  state {}  stop {}  actor {}", s(&v, "id"), s(&v, "state"), s(&v, "stop"), s(&v, "actor"));
    Ok(())
}

pub async fn front(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&["as"], &[])?;
    let Some(id) = a.pos(0) else { bail!("usage: sandbar task front <id> [--as <actor>]") };
    let v = api.post_as(&format!("/v1/tasks/{id}/front"), json!({}), a.value("as")).await?;
    let passed: Vec<&str> = v["front"]["passed"].as_array().map(|p| p.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    println!("task {}  state {}  {} in line  passed {}  actor {}", s(&v, "id"), s(&v, "state"), v["front"]["place"], if passed.is_empty() { "nothing".to_owned() } else { passed.join(", ") }, s(&v["slot"]["fronted"], "by"));
    Ok(())
}

pub async fn cancel(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&["as"], &[])?;
    let Some(id) = a.pos(0) else { bail!("usage: sandbar task cancel <id> [--as <actor>]") };
    let v = api.post_as(&format!("/v1/tasks/{id}/cancel"), json!({}), a.value("as")).await?;
    println!("task {}  state {}  close_state {}", s(&v, "id"), s(&v, "state"), s(&v, "close_state"));
    if !s(&v, "reason").is_empty() {
        println!("  reason {}", s(&v, "reason"));
    }
    println!("  history {}", s(&v, "history"));
    Ok(())
}

/// `sandbar task reopen <id> [--as <actor>]`: a closed task's subject opens again as a new
/// task, created as the actor — a bot's reopen is its own task on its own branch, a person's
/// has no owner. The closed task keeps its state, its history and its kept work (261204-xLfa).
pub async fn reopen(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&["as"], &[])?;
    let Some(id) = a.pos(0) else { bail!("usage: sandbar task reopen <id> [--as <actor>]") };
    let v = api.post_as(&format!("/v1/tasks/{id}/reopen"), json!({}), a.value("as")).await?;
    println!("task {}  project {}  state {}  reopened from {}  actor {}", s(&v, "id"), s(&v, "project"), s(&v, "state"), s(&v, "reopened_from"), s(&v, "actor"));
    println!("{}", lands_on_line(&v));
    println!("  title {}", s(&v, "title"));
    println!("  follow it with: sandbar task wait {}", s(&v, "id"));
    Ok(())
}

/// The body `sandbar task assign --to <value>` sends: `me` is the person, so `owner` is null;
/// any other word is a bot's name, which the control plane refuses by name when it is not a
/// bot of the task's project (261204-G4Os).
fn assign_owner(to: &str) -> Value {
    if to == "me" { json!({"owner": Value::Null}) } else { json!({"owner": to}) }
}

/// `sandbar task assign <id> --to <bot> [--as <actor>]`: hand an open task to a bot of its
/// project, or `--to me` to take it back. Only a person does this; the owner, the activity
/// row and each concerned bot's session line are the control plane's (261204-G4Os).
pub async fn assign(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&["to", "as"], &["to"])?;
    let Some(id) = a.pos(0) else { bail!("usage: sandbar task assign <id> --to <bot> | --to me [--as <actor>]") };
    let to = a.value("to").unwrap().trim();
    if to.is_empty() {
        bail!("--to must be a bot's name or `me`");
    }
    let body = assign_owner(to);
    let v = api.patch_as(&format!("/v1/tasks/{id}"), body, a.value("as")).await?;
    println!("task {}  project {}  state {}", s(&v, "id"), s(&v, "project"), s(&v, "state"));
    println!("{}", lands_on_line(&v));
    match v.get("owner_change").filter(|c| c.is_object()) {
        Some(c) => {
            let line = c.get("line").and_then(Value::as_str).unwrap_or("owner changed");
            let by = c.get("actor").and_then(Value::as_str).unwrap_or("-");
            println!("  {line}  by {by}");
        }
        None => println!("  owner unchanged"),
    }
    for err in arr(&v, "session_notice_errors") {
        println!("  not said in the bot's session: {}", err.as_str().unwrap_or("-"));
    }
    println!("  follow it with: sandbar task show {}", s(&v, "id"));
    Ok(())
}

/// Block until the task is closed; print state changes, then the final `close_state` alone on
/// the last line.
pub async fn wait(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&["timeout", "after-approval"], &[])?;
    let Some(id) = a.pos(0) else { bail!("usage: sandbar task wait <id>") };
    let timeout: Option<u64> = a.value("timeout").map(|t| t.parse().context("--timeout must be seconds")).transpose()?;
    let t0 = std::time::Instant::now();
    let mut last = String::new();
    loop {
        let v = api.get(&format!("/v1/tasks/{id}")).await?;
        let state = format!("{}{}", s(&v, "state"), if s(&v, "detail").is_empty() { String::new() } else { format!(" ({})", cut(s(&v, "detail"), 60)) });
        if state != last {
            println!("{:<12} {}", s(&v, "id"), state);
            last = state;
        }
        if s(&v, "state") == "closed" {
            // The safety net after an approval: a landing that could not refresh its main
            // checkout says so, with the command that repairs it, before the final state.
            if let Ok(acts) = api.get(&format!("/v1/tasks/{id}/activities")).await {
                for x in c::list(&acts, "").iter().filter(|x| s(x, "kind") == "land") {
                    if let Some(warning) = x.pointer("/result/main_checkout_warning").and_then(Value::as_str) {
                        println!("  warning {}  {}", x.pointer("/result/repo").and_then(Value::as_str).unwrap_or(""), warning);
                    }
                }
            }
            println!("{}", s(&v, "close_state"));
            return Ok(());
        }
        if let Some(t) = timeout {
            if t0.elapsed() > Duration::from_secs(t) {
                bail!("task {id} is still {} after {t} s", s(&v, "state"));
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

fn urlencode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: u64, kind: &str, round: i64, status: &str, elapsed: f64, attempt: i64, reason: Option<&str>) -> Value {
        json!({"id": id, "kind": kind, "round": round, "status": status, "elapsed_s": elapsed, "attempt": attempt, "reason": reason})
    }

    #[test]
    fn the_board_prints_a_row_s_warnings_under_the_row() {
        assert_eq!(row_warnings(&json!({})), Vec::<String>::new(), "a row with nothing to say prints nothing");
        let t = json!({"warnings": ["app: main checkout NOT refreshed: the checkout has uncommitted work (staged changes); the checkout is 2 landing(s) behind; run `git -C /w/app reset --hard main` after checking `git status`"]});
        assert_eq!(row_warnings(&t), vec!["warning app: main checkout NOT refreshed: the checkout has uncommitted work (staged changes); the checkout is 2 landing(s) behind; run `git -C /w/app reset --hard main` after checking `git status`".to_owned()]);
    }

    #[test]
    fn task_show_says_a_handed_back_bot_task_still_lands_on_its_branch() {
        let handed_back = json!({"owner": null, "worktrees": [{"repo": "app", "branch": "bot/nightwatch", "base_commit": "b", "commit": null}, {"repo": "lib", "branch": "bot/nightwatch", "base_commit": "b", "commit": null}]});
        assert_eq!(lands_on_line(&handed_back), "  owner -  lands on bot/nightwatch, bot/nightwatch");
        let persons = json!({"owner": "nightwatch", "worktrees": [{"repo": "app", "branch": "main", "base_commit": "b", "commit": null}]});
        assert_eq!(lands_on_line(&persons), "  owner nightwatch  lands on main", "a person's task handed to a bot lands where it was opened");
        assert_eq!(lands_on_line(&json!({})), "  owner -  lands on -");
    }

    #[test]
    fn rows_of_one_step_group_into_one_line_with_the_count_and_total_time() {
        let acts = vec![
            row(1, "agent", 1, "done", 5.0, 1, None),
            row(2, "verify:tests", 1, "green", 0.3, 1, None),
            row(3, "land", 1, "error", 0.4, 1, Some("not a fast-forward")),
            row(4, "land", 1, "error", 0.5, 2, Some("not a fast-forward")),
            row(5, "land", 1, "error", 0.6, 3, Some("not a fast-forward")),
        ];
        let lines = activity_lines(&acts, false);
        assert_eq!(lines.len(), 1 + 3, "header + agent + verify + one land line");
        let land = lines.last().unwrap();
        assert!(land.contains("land") && land.contains("1.50") && land.contains(" 3 ") && land.contains("(3 rows)"), "{land}");
        let all = activity_lines(&acts, true);
        assert_eq!(all.len(), 1 + 5, "every attempt is its own line with --attempts");
        assert!(all[5].contains("not a fast-forward"), "the refusal reason is readable: {}", all[5]);
    }

    #[test]
    fn grouped_land_row_sums_three_attempts_and_keeps_the_columns_aligned() {
        let acts = vec![
            row(1, "agent", 1, "done", 5.0, 1, None),
            row(2, "verify:tests", 1, "green", 0.3, 1, None),
            row(3, "land", 1, "error", 0.4, 1, Some("not a fast-forward")),
            row(4, "land", 1, "error", 0.4, 2, Some("not a fast-forward")),
            row(5, "land", 1, "error", 0.3, 3, Some("not a fast-forward")),
        ];
        let lines = activity_lines(&acts, false);
        assert_eq!(lines.len(), 1 + 3, "header + agent + verify + one grouped land line");
        let head = &lines[0];
        let land = lines.last().unwrap();
        assert!(land.contains("error (3 rows)"), "{land}");

        // Column starts come from the header; the time column is right-aligned, so its end
        // (not its start) is what lines up with the header's `s`.
        let labels = ["id", "kind", "rnd", "status", "s", "tokens i/o/c", "attempts", "turns"];
        let mut starts = Vec::new();
        let mut at = 0;
        for label in labels {
            let p = head[at..].find(label).unwrap() + at;
            starts.push(p);
            at = p + label.len();
        }
        assert_eq!(&land[starts[3]..starts[3] + "error".len()], "error", "{land}");
        let s_end = starts[4] + "s".len();
        assert_eq!(&land[s_end - "1.10".len()..s_end], "1.10", "{land}");
        assert_eq!(&land[starts[6]..starts[6] + 1], "3", "{land}");
        assert_eq!(&land[starts[7]..starts[7] + 1], "-", "{land}");

        let all = activity_lines(&acts, true);
        assert_eq!(all.len(), 1 + 5, "every attempt is its own line with --attempts");
        let land_rows: Vec<_> = all.iter().filter(|l| l.split_whitespace().nth(1) == Some("land")).collect();
        assert_eq!(land_rows.len(), 3, "{all:#?}");
        assert!(land_rows.iter().all(|l| l.contains("not a fast-forward")), "{land_rows:#?}");
    }

    #[test]
    fn show_prints_the_queue_line_and_the_list_says_the_place_and_what_holds_it() {
        let v = json!({"slot": {"waiting": true, "reason": "queued since 20:14: 3 running, at most 3 · 2nd in line"}});
        assert_eq!(slot_line(&v).as_deref(), Some("  queued since 20:14: 3 running, at most 3 · 2nd in line"));
        assert!(slot_line(&json!({"slot": {"waiting": false}})).is_none());
        assert!(slot_line(&json!({"id": "261208-noSlot"})).is_none());
        let moved = json!({"slot": {"waiting": true, "reason": "queued since 20:14: 3 running, at most 3 · 1st in line", "fronted": {"by": "host", "at": "2026-12-22T14:20:00Z", "from": 3}}});
        let line = slot_line(&moved).unwrap();
        assert!(line.starts_with("  queued since 20:14: 3 running, at most 3 · 1st in line\n  moved to the front by host, "), "the line says who moved it and when: {line}");
        assert!(slot_line(&json!({"slot": {"waiting": true, "reason": "queued", "fronted": null}})).as_deref() == Some("  queued"), "a task nobody moved has no such line");

        let queued = json!({"id": "261208-q", "state": "queued", "slot": {"waiting": true, "running": 3, "max": 3, "place": 2, "reason": "queued since 20:14: 3 running, at most 3 · 2nd in line"}});
        assert_eq!(queue_cell(&queued), "2nd in line: 3 running, at most 3");
        let first = json!({"slot": {"waiting": true, "running": 1, "max": 1, "place": 1}});
        assert_eq!(queue_cell(&first), "1st in line: 1 running, at most 1", "the head of the line says so");
        assert_eq!(queue_cell(&json!({"id": "261208-run", "state": "running"})), "-", "a running task is not in the queue");
        assert_eq!(queue_cell(&json!({"slot": {"waiting": true, "reason": "queued"}})), "queued", "a row without the counts keeps the sentence rather than inventing numbers");
    }

    #[test]
    fn show_prints_the_change_summary_and_the_waiting_line_only_while_waiting() {
        let mut v = json!({"id": "261129-ab12", "approval": {"required": true, "waiting": true, "changes": [{"repo": "app", "base_commit": "1111111111111111", "commit": "2222222222222222", "additions": 1, "deletions": 2, "files": [{"path": "calc.py", "additions": 1, "deletions": 2}]}], "verifications": [{"id": "tests", "status": "green"}]}});
        let l = approval_lines(&v);
        assert_eq!(l.len(), 3, "{l:?}");
        assert!(l[0].contains("changes app") && l[0].contains("calc.py +1 −2") && l[0].contains("1 file(s), +1 −2"), "{}", l[0]);
        assert!(l[1].contains("verifications tests: green"), "{}", l[1]);
        assert!(l[2].contains("waiting for your approval: sandbar task approve 261129-ab12 | sandbar task reject 261129-ab12 --reason …"), "{}", l[2]);
        v["approval"]["waiting"] = json!(false);
        assert_eq!(approval_lines(&v).len(), 2, "no waiting line once decided");
        v["approval"] = json!({"required": false, "waiting": false, "changes": [], "verifications": []});
        assert!(approval_lines(&v).is_empty(), "no approval block when the workflow asks for none");
        // A stopped round waits even when the project asks for no landing approval, and the
        // line names the two commands its wait takes: continue, or reject. Approve is not
        // one of them (261203-AWwZ).
        v["approval"]["waiting"] = json!(true);
        let waiting = approval_lines(&v);
        assert!(waiting.iter().any(|l| l.contains("waiting for your approval")), "a run that says nothing takes the approve: {waiting:?}");
        v["approval"]["waiting_for"] = json!("round");
        let stopped = approval_lines(&v);
        assert_eq!(stopped.last().unwrap(), "  the round stopped; continue it: sandbar task continue 261129-ab12 | sandbar task reject 261129-ab12 --reason …", "{stopped:?}");
        assert!(!stopped.iter().any(|l| l.contains("task approve")), "a stalled round is not approved: {stopped:?}");
        v["approval"]["waiting_for"] = json!("rework");
        assert!(approval_lines(&v).last().unwrap().contains("sandbar task continue"), "at the rework limit the way on is one more round");
        v["approval"]["waiting_for"] = json!("approval");
        assert!(approval_lines(&v).last().unwrap().contains("waiting for your approval"), "a clean review waits for the approval");
        assert_eq!(waiting_line("t1", Some("something-else")), "  waiting for your approval: sandbar task approve t1 | sandbar task reject t1 --reason …", "an unknown word is not a continue wait");
    }

    fn detail_with_chain(detail: Value) -> Value {
        let mut v = serde_json::Map::new();
        v.insert(crate::api::MODEL_CHAIN_KEY.to_owned(), detail);
        Value::Object(v)
    }

    #[test]
    fn show_prints_the_model_the_rounds_ran_on_and_every_switch() {
        let v = detail_with_chain(json!({
            "declared": "glm-5.4", "used": "deepseek-v4-flash",
            "chain": ["glm-5.4", "deepseek-v4-flash"],
            "switches": [{"role": "developer", "round": 2, "after": 1, "from": "glm-5.4", "to": "deepseek-v4-flash", "cause": "provider_quota", "reset_at": "2030-01-02 03:04:05"}]
        }));
        let lines = model_lines(&v);
        assert_eq!(lines[0], "  model deepseek-v4-flash  declared glm-5.4  chain glm-5.4 -> deepseek-v4-flash");
        assert_eq!(lines[1], "  model switch turn 1: glm-5.4 -> deepseek-v4-flash  cause provider_quota  resets at 2030-01-02 03:04:05");
        assert!(model_lines(&json!({"id": "261207-none"})).is_empty(), "a task with no model chain prints nothing");
        assert!(model_lines(&json!({"model": "glm-5.4"})).is_empty(), "`model` on a task detail is the string the front-end reads, never the chain");
        assert!(model_lines(&detail_with_chain(json!({"declared": "glm-5.4", "used": "", "chain": ["glm-5.4"], "switches": []}))).is_empty(), "a task whose first round has not run prints no model line");
    }

    #[test]
    fn show_prints_one_line_per_round_with_the_source_that_ran_it_and_each_move() {
        let v = detail_with_chain(json!({
            "declared": "glm-5.4", "used": "glm-5.4", "chain": ["glm-5.4"], "switches": [],
            "rounds": [
                {"round": 1, "role": "developer", "model": "glm-5.4", "sources": ["zai-a/glm-5.4"], "moved_from": []},
                {"round": 2, "role": "developer", "model": "glm-5.4", "sources": ["zai-a/glm-5.4", "zai-b/glm-5.4"], "moved_from": [{"from": "zai-a/glm-5.4", "why": "quota"}, {"from": "zai-c/glm-5.4", "why": "timed out"}]},
                {"round": 3, "role": "developer", "model": "glm-5.4", "sources": [], "moved_from": []}
            ]
        }));
        assert_eq!(
            model_lines(&v),
            vec![
                "  model glm-5.4  declared glm-5.4".to_owned(),
                "  round 1: glm-5.4 on zai-a/glm-5.4".to_owned(),
                "  round 2: glm-5.4 on zai-a/glm-5.4, zai-b/glm-5.4".to_owned(),
                "  moved from zai-a/glm-5.4 (quota)".to_owned(),
                "  moved from zai-c/glm-5.4 (timed out)".to_owned(),
                "  round 3: glm-5.4  (no source on record)".to_owned(),
            ],
            "under the model line: each round on its source, each move under its round, and a round the gateway answered nothing for gets no move line"
        );
        let rounds_only = detail_with_chain(json!({"declared": "glm-5.4", "used": "", "chain": ["glm-5.4"], "switches": [], "rounds": [{"round": 1, "model": "glm-5.4", "sources": [], "moved_from": []}]}));
        assert_eq!(model_lines(&rounds_only), vec!["  round 1: glm-5.4  (no source on record)".to_owned()], "a round is listed even when the model line has nothing to say");
    }

    #[test]
    fn show_names_the_interruptions_of_a_task_that_had_some_and_nothing_otherwise() {
        assert_eq!(interrupt_line(&json!({"interrupts": 0})), None, "a task never interrupted says nothing");
        assert_eq!(interrupt_line(&json!({})), None, "an older control plane's view has no counter");
        assert_eq!(interrupt_line(&json!({"interrupts": 1})), Some("  interrupted by infrastructure 1 time (the task asks a person at 3)".to_owned()));
        assert_eq!(interrupt_line(&json!({"interrupts": 3})), Some("  interrupted by infrastructure 3 times (the task asks a person at 3)".to_owned()));
    }

    #[test]
    fn show_prints_the_findings_of_a_red_builtin_row() {
        let v = json!({"verifications": [
            {"id": "no-secrets", "status": "red", "findings": [
                {"file": "notes.txt", "line": 3, "rule": "openai-key", "excerpt": "sk-a…"}
            ]},
            {"id": "frontmatter", "status": "red", "error": "builtin.frontmatter: cannot read the project file", "findings": []},
            {"id": "tests", "status": "green", "findings": []}
        ]});
        let l = finding_lines(&v);
        assert_eq!(l.len(), 2, "{l:?}");
        assert!(l[0].contains("no-secrets notes.txt:3 openai-key sk-a…"), "{}", l[0]);
        assert!(l[1].contains("frontmatter") && l[1].contains("cannot read the project file"), "{}", l[1]);
    }

    #[test]
    fn a_check_that_was_not_run_is_said_as_such_never_as_a_finding() {
        let v = json!({"verifications": [
            {"id": "tests", "status": "green", "findings": []},
            {"id": "no-comments", "status": "not-run", "findings": [], "error": null, "reason": "not run: unknown to this control plane"},
            {"id": "older", "status": "not-run", "findings": []}
        ]});
        assert_eq!(finding_lines(&v), vec![
            "  not run no-comments  not run: unknown to this control plane".to_owned(),
            "  not run older  not run: unknown to this control plane".to_owned(),
        ]);
    }

    #[test]
    fn show_prints_who_made_the_decision_and_nothing_when_the_actor_is_unknown() {
        let mut v = json!({"id": "261130-acto", "approval": {"required": true, "waiting": false, "changes": [], "verifications": [], "decision": "approve", "actor": "cli"}});
        assert_eq!(decision_line(&v).as_deref(), Some("  approved by cli"));
        v["approval"]["decision"] = json!("continue");
        assert_eq!(decision_line(&v).as_deref(), Some("  continued by cli"), "a continue is its own decision, never an approval");
        v["approval"]["decision"] = json!("reject");
        v["approval"]["actor"] = json!("ui");
        assert_eq!(decision_line(&v).as_deref(), Some("  rejected by ui"));
        v["approval"]["decision"] = json!("cancel");
        v["approval"]["actor"] = json!("cli");
        assert_eq!(decision_line(&v).as_deref(), Some("  cancelled by cli"));
        v["approval"]["actor"] = Value::Null;
        assert_eq!(decision_line(&v), None, "an approval with no recorded actor shows no line");
        v["approval"] = json!({"required": false, "waiting": false, "changes": [], "verifications": [], "decision": "cancel", "actor": "ui"});
        assert_eq!(approval_lines(&v), vec!["  cancelled by ui"], "a cancel of a task that needs no approval still shows the decision");
    }

    #[test]
    fn show_prints_the_last_owner_change_and_nothing_without_one() {
        let acts = vec![
            json!({"id": 1, "kind": "agent", "round": 1, "status": "done"}),
            json!({"id": 2, "kind": "owner", "status": "changed", "result": {"actor": "host", "from": null, "to": "nightwatch", "line": "nightwatch took this task"}}),
            json!({"id": 3, "kind": "verify:control-tests", "status": "green"}),
            json!({"id": 4, "kind": "owner", "status": "changed", "result": {"actor": "host", "from": "nightwatch", "to": null, "line": "you took this back from nightwatch"}}),
        ];
        assert_eq!(last_owner_change(&acts).as_deref(), Some("  owner change: you took this back from nightwatch  by host"), "the last change, not the first");
        assert_eq!(last_owner_change(&acts[..3]).as_deref(), Some("  owner change: nightwatch took this task  by host"));
        assert_eq!(last_owner_change(&acts[..1]), None, "no owner change, no line");
        assert_eq!(last_owner_change(&[]), None);
        assert_eq!(last_owner_change(&[json!({"kind": "owner", "result": {"actor": "host"}})]), None, "a row without the sentence prints nothing");
    }

    /// `sandbar task assign --to me` takes the task back to the person (`owner: null`); any
    /// other word is sent as a bot's name for the control plane to judge by name
    /// (261204-G4Os).
    #[test]
    fn assign_to_me_sends_a_null_owner_and_any_other_word_a_name() {
        assert_eq!(assign_owner("me"), json!({"owner": null}));
        assert_eq!(assign_owner("nightwatch"), json!({"owner": "nightwatch"}));
        assert_eq!(assign_owner("Me"), json!({"owner": "Me"}), "only the word `me` is the person: it is a name, and the control plane refuses it by name");
    }

    #[test]
    fn show_prints_one_line_per_review_finding_with_its_disposition() {
        let v = json!({"id": "261201-r7fG", "review": {"rounds": 2, "blocking_now": 0, "findings": [
            {"round": 1, "blocking": true, "file": "src/lib.rs", "line": 12, "title": "missing test", "disposition": "fixed", "answer": "added it"},
            {"round": 2, "blocking": false, "file": "", "line": 0, "title": "a remark", "disposition": null}
        ], "notes": [
            {"round": 2, "file": "src/lib.rs", "line": 20, "title": "a better name"}
        ]}});
        let l = review_lines(&v);
        assert_eq!(l[0], "  review 2 round(s), 0 blocking now");
        assert_eq!(l[1], "  finding round 1 [blocking] src/lib.rs:12 — missing test — fixed (added it)");
        assert_eq!(l[2], "  finding round 2 [non-blocking] - — a remark — open");
        assert_eq!(l[3], "  note round 2 — src/lib.rs:20 — a better name");
        assert!(review_lines(&json!({"review": {"rounds": 0, "findings": []}})).is_empty());
        assert_eq!(
            review_lines(&json!({"review": {"rounds": 1, "blocking_now": 0, "findings": [], "notes": [{"round": 1, "title": "only a note"}]}})),
            vec!["  review 1 round(s), 0 blocking now".to_owned(), "  note round 1 — - — only a note".to_owned()],
            "a notes-only review still shows its notes"
        );
    }

    #[test]
    fn a_different_round_is_a_different_step() {
        let acts = vec![row(1, "verify:tests", 1, "red", 0.3, 1, None), row(2, "verify:tests", 2, "green", 0.3, 1, None)];
        assert_eq!(activity_lines(&acts, false).len(), 1 + 2);
    }

    #[test]
    fn one_land_line_per_approval_with_its_own_attempt_and_time() {
        let acts = vec![
            row(1, "agent", 1, "done", 5.0, 1, None),
            row(2, "verify:tests", 1, "green", 0.3, 1, None),
            row(3, "land", 1, "error", 0.4, 1, Some("workspace is not clean")),
            row(4, "land", 2, "error", 0.5, 2, Some("workspace is not clean")),
            row(5, "land", 3, "error", 0.6, 3, Some("workspace is not clean")),
        ];
        let lines = activity_lines(&acts, false);
        let land: Vec<&String> = lines.iter().filter(|l| l.split_whitespace().nth(1) == Some("land")).collect();
        assert_eq!(land.len(), 3, "every approval is its own round: {lines:#?}");
        assert!(
            land.iter().all(|l| l.split_whitespace().rev().take(2).collect::<Vec<_>>() == vec!["-", "1"]),
            "one attempt per line: {land:#?}"
        );
        for (line, time) in land.iter().zip(["0.40", "0.50", "0.60"]) {
            assert!(line.contains(time), "the line carries its own row's time: {line}");
        }
        let all = activity_lines(&acts, true);
        let land_rows: Vec<&String> = all.iter().filter(|l| l.split_whitespace().nth(1) == Some("land")).collect();
        assert_eq!(land_rows.len(), 3);
        assert!(land_rows.iter().all(|l| l.contains("not clean")), "{land_rows:#?}");
    }

    #[test]
    fn a_waiting_task_shows_the_conflict_or_red_reason_and_the_rebase_target() {
        let acts = vec![
            json!({"kind": "rebase", "status": "conflict", "reason": "rebase conflict on main (onto abc): calc.py; the worktree was restored to the approved commit def"}),
            json!({"kind": "approval", "status": null, "reason": "rebase conflict on main (onto abc): calc.py; the worktree was restored to the approved commit def"}),
        ];
        assert!(latest_waiting_reason(&acts).unwrap().contains("calc.py"));
        let clean = vec![json!({"id": 7, "kind": "rebase", "status": "rebased", "result": {"repo": "app", "old_commit": "approved111", "new_commit": "rebased222", "onto": "main333"}})];
        assert_eq!(latest_rebases(&clean), vec![("app".into(), "approved111".into(), "rebased222".into(), "main333".into())]);
        assert!(latest_rebases(&acts).is_empty(), "an aborted conflict is not a rebase to print");
    }
    #[test]
    fn task_show_prints_the_notes_with_their_actor_and_time() {
        let v = json!({"notes": [
            {"id": 1, "actor": "host", "at": "2026-12-08T10:00:00Z", "text": "Please also cover the empty case."},
            {"id": 2, "actor": "nightwatch", "at": "2026-12-08T10:05:00Z", "text": "Second."}
        ]});
        assert_eq!(note_lines(&v), vec![
            "  notes (added after the brief; a note takes effect from the next round):".to_owned(),
            "  note 2026-12-08T10:00:00Z  by host: Please also cover the empty case.".to_owned(),
            "  note 2026-12-08T10:05:00Z  by nightwatch: Second.".to_owned(),
        ]);
        assert!(note_lines(&json!({"notes": []})).is_empty());
        assert!(note_lines(&json!({})).is_empty());
    }

}
