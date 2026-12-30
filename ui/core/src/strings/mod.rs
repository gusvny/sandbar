//! The string table, one module per surface. Every user-visible word of the UI comes from
//! here, keyed by id; views never hold a sentence. English only for now; the layout leaves
//! room for longer words.
//!
//! **Why it is split.** This was one table, and every front-end ticket edits it, so two
//! tickets that land in the same week collide here at rebase time even when they touch
//! nothing else in common. Now it is one table per surface — `chat`, `task`, `rail`,
//! `sidebar`, `bot`, `knowledge`, `settings`, and `common` for the shell's own words and the
//! ones no single surface owns — so a ticket adding words touches exactly one file and lands
//! without colliding with a ticket working on another surface.
//!
//! A key's module follows from its id: the first word names the surface (`chat.`, `task.`,
//! `rail.`, `sidebar.`, `session.`, `bot.`, `know.`, `settings.`, and the `model.` and
//! `permission.` names that surface gives, `file.` and `time.` with the rail, `live.` with the
//! task, `tool.` (a trace row's verb and its noun) with the chat, `attach.` and `livehtml.` with
//! the chat). The words the shell itself draws — the tab strip, the centre, the health banner,
//! the status bar, the notices — and the ones no single surface owns — `copy.`, `chip.`, the
//! `n.` counters, and the sheets that add or remove a project — live in `common`. The public
//! API does not change: `t`, `tf`, `count`, the formatting helpers and `table_map` are
//! re-exported from here, which keeps the lookup by id, the named placeholders, the plural
//! forms' noun and the missing-key behaviour. Plurals go through `count` (one form per number
//! class), dates and durations through the formatting helpers at the bottom.
//!
//! The word lists themselves hold no logic: a module is `TABLE` (its sentences) and
//! `PLURALS` (its `{n} {noun}` forms), and this file walks them in the order below. A key
//! lives in exactly one table, and a module is never empty: a surface with no words has no
//! module here.

mod bot;
mod chat;
mod common;
mod knowledge;
mod rail;
mod settings;
mod sidebar;
mod task;

use chrono::{Datelike, TimeZone};
use std::collections::BTreeMap;

/// The surface tables `t` searches, by module name, in the order it searches them. Every key
/// lives in exactly one of them: `no_key_lives_twice_and_every_key_has_a_home` holds that.
const TABLES: &[(&str, &[(&str, &str)])] = &[
    ("common", common::TABLE),
    ("chat", chat::TABLE),
    ("task", task::TABLE),
    ("rail", rail::TABLE),
    ("sidebar", sidebar::TABLE),
    ("bot", bot::TABLE),
    ("knowledge", knowledge::TABLE),
    ("settings", settings::TABLE),
];

/// The surface tables' plural forms, by module name, in the same order. `count` fills them;
/// a key here is not a `t` sentence (as before the split, when the plural forms sat apart
/// from the sentences).
const PLURALS: &[(&str, &[(&str, &str)])] = &[
    ("common", common::PLURALS),
    ("chat", chat::PLURALS),
    ("task", task::PLURALS),
    ("rail", rail::PLURALS),
    ("sidebar", sidebar::PLURALS),
    ("bot", bot::PLURALS),
    ("knowledge", knowledge::PLURALS),
    ("settings", settings::PLURALS),
];

/// The one sentence for an id, or `None` when no surface holds it.
fn lookup(id: &str) -> Option<&'static str> {
    TABLES.iter().find_map(|(_, table)| table.iter().find(|(k, _)| *k == id).map(|(_, v)| *v))
}

/// The one plural form for an id, or `None` when no surface holds it.
fn lookup_plural(id: &str) -> Option<&'static str> {
    PLURALS.iter().find_map(|(_, table)| table.iter().find(|(k, _)| *k == id).map(|(_, v)| *v))
}

#[cfg(feature = "fixtures")]
mod spoken {
    use std::cell::RefCell;

    thread_local! {
        static WORDS: RefCell<Vec<(&'static str, &'static str)>> = const { RefCell::new(Vec::new()) };
    }

    pub fn word(id: &str) -> Option<&'static str> {
        WORDS.with(|words| words.borrow().iter().rev().find(|(key, _)| *key == id).map(|(_, word)| *word))
    }

    pub struct Rewritten(&'static str);

    impl Drop for Rewritten {
        fn drop(&mut self) {
            WORDS.with(|words| {
                let mut words = words.borrow_mut();
                if let Some(at) = words.iter().rposition(|(key, _)| *key == self.0) {
                    words.remove(at);
                }
            });
        }
    }

    pub fn rewrite(id: &'static str, word: &'static str) -> Rewritten {
        WORDS.with(|words| words.borrow_mut().push((id, word)));
        Rewritten(id)
    }
}

#[cfg(feature = "fixtures")]
pub use spoken::{rewrite, Rewritten};

#[cfg(feature = "fixtures")]
fn said(id: &str) -> Option<&'static str> {
    spoken::word(id)
}

#[cfg(not(feature = "fixtures"))]
fn said(_: &str) -> Option<&'static str> {
    None
}

/// Look a sentence up by id. A missing id is a programming error: it shows as the id itself
/// (never a crash, and the unit test catches it before release).
pub fn t(id: &str) -> &'static str {
    said(id).or_else(|| lookup(id)).unwrap_or(MISSING)
}

/// What a missing id shows as (the unit test catches it before release).
pub const MISSING: &str = "<missing string>";

/// A sentence with named placeholders: `tf("step.tried_times", &[("n", "3")])`.
pub fn tf(id: &str, args: &[(&str, &str)]) -> String {
    let template = lookup(id).or_else(|| lookup_plural(id)).unwrap_or(MISSING);
    let mut s = template.to_owned();
    for (k, v) in args {
        s = s.replace(&format!("{{{k}}}"), v);
    }
    s
}

/// Plural forms: `count("n.files_changed", 2, "file", "files")` picks the noun by number
/// and fills `{n}` and `{noun}` in the table sentence.
pub fn count(id: &str, n: u64, one: &str, other: &str) -> String {
    let noun = if n == 1 { one } else { other };
    tf(id, &[("n", &n.to_string()), ("noun", noun)])
}

pub fn rows_line(shown: usize, total: usize) -> Option<String> {
    (shown < total).then(|| count("file.rows_shown", shown as u64, "row", "rows").replace("{of}", &total.to_string()))
}

// ---- formatting helpers ----------------------------------------------------

/// A duration in seconds as the UI says it: `58 s`, `3 m 38 s`, `1 h 2 m`.
pub fn duration(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    let (h, m, s) = (s / 3600, (s % 3600) / 60, s % 60);
    if h > 0 {
        format!("{h} h {m} m")
    } else if m > 0 {
        format!("{m} m {s} s")
    } else {
        format!("{s} s")
    }
}

/// A duration in seconds as a rail row says it, in one unit: `10 s`, `26 m`, `7 h`. The
/// rail is a glance, not a stopwatch: a 26-minute age reads `26 m`, never `26 m 0 s`.
pub fn duration_short(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    if s >= 3600 {
        format!("{} h", s / 3600)
    } else if s >= 60 {
        format!("{} m", s / 60)
    } else {
        format!("{s} s")
    }
}

/// `14:02` from an RFC 3339 timestamp in the viewer's local time.
pub fn clock(iso: &str) -> String {
    match chrono::DateTime::parse_from_rfc3339(iso) {
        Ok(t) => t.with_timezone(&chrono::Local).format("%H:%M").to_string(),
        Err(_) => iso.chars().take(5).collect(),
    }
}

pub fn clock_secs(secs: i64) -> String {
    let Some(t) = chrono::Local.timestamp_opt(secs, 0).single() else { return secs.to_string() };
    let now = chrono::Local::now();
    if t.date_naive() == now.date_naive() {
        t.format("%H:%M").to_string()
    } else if t.year() == now.year() {
        t.format("%-d %b %H:%M").to_string()
    } else {
        t.format("%-d %b %Y %H:%M").to_string()
    }
}

pub fn ordinal(n: i64) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// Whether an RFC 3339 timestamp is today, in the viewer's local time.
pub fn is_today(iso: &str) -> bool {
    match chrono::DateTime::parse_from_rfc3339(iso) {
        Ok(t) => t.with_timezone(&chrono::Local).date_naive() == chrono::Local::now().date_naive(),
        Err(_) => false,
    }
}

/// A local date as `26 Nov` (or with the year when it is not this year).
pub fn day(iso: &str) -> String {
    match chrono::DateTime::parse_from_rfc3339(iso) {
        Ok(t) => {
            let l = t.with_timezone(&chrono::Local);
            if l.year() == chrono::Local::now().year() {
                l.format("%-d %b").to_string()
            } else {
                l.format("%-d %b %Y").to_string()
            }
        }
        Err(_) => iso.to_owned(),
    }
}

/// A commit or task id shortened for display.
pub fn short(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Tokens as the Details line says them: `1.19M in (1.13M cached) · 21.7k out`.
pub fn tokens(v: &serde_json::Value) -> Option<String> {
    let inp = v.get("input")?.as_u64()?;
    let out = v.get("output")?.as_u64()?;
    let cached = v.get("cached").and_then(|c| c.as_u64()).unwrap_or(0);
    Some(format!("{} in ({} cached) · {} out", big(inp), big(cached), big(out)))
}

pub fn big(n: u64) -> String {
    match n {
        n if n >= 1_000_000 => format!("{:.2}M", n as f64 / 1_000_000.0),
        n if n >= 1_000 => format!("{:.1}k", n as f64 / 1_000.0),
        n => n.to_string(),
    }
}

/// Parse a frame count into a map for tests.
pub fn table_map() -> BTreeMap<&'static str, &'static str> {
    TABLES.iter().flat_map(|(_, table)| table.iter().copied()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key and the sentence it must keep, byte for byte: every string a test in either
    /// workspace names by its id (the front-end's event tests and `ui/core`'s own tests) or
    /// reads by its words (`WORDS_TESTS_READ` below), plus a few from every surface, so the
    /// split is proved a move and not an edit. Rewording a string is a ticket of its own and
    /// must change this list in the same commit. A template is pinned as it is written
    /// (`tf(id, &[])` leaves it whole), which is what a test that reads the filled words out
    /// of a frame needs: it would not catch a re-word of the sentence behind them.
    ///
    /// The sample is a sample on purpose: it lives in this file, the one every front-end
    /// ticket shares, so it holds the strings a test reads, not the whole table (a ticket
    /// adding words edits its surface module alone).
    const PINNED: &[(&str, &str)] = &[
        ("task.pr_section", "Pull Requests"),
        ("task.pr_chip_label", "{repo} #{n}"),
        ("task.pr_open_label", "PR #{n}"),
        ("task.pr_tip", "{repo} #{n} · CI {ci} · review {review} · merge {ms}"),
        ("task.pr_copy", "Copy link"),
        ("task.pr_more", "+{n} PR"),
        ("task.pr_merged", "Merged"),
        ("task.pr_status_line", "CI {ci} · review {review}"),
        ("add.missing_why", "sandbar can write a minimal one: the folder's name, one repository per git subdirectory, and a developer role."),
        ("app.name", "sandbar"),
        ("app.quit", "Quit sandbar"),
        ("attach.keep_waiting", "Still adding the image…"),
        ("bot.clear_goal", "Clear goal"),
        ("bot.gave_back", "{name} gave this task back, {time}"),
        ("bot.goal_heading", "Goal"),
        ("bot.reopen", "Reopen"),
        ("bot.queue.head", "{n} waiting for a slot"),
        ("bot.row.queued", "{n} queued"),
        ("bot.row.running", "{n} running"),
        ("chat.end_session", "End session"),
        ("bot.goal", "Goal"),
        ("bot.hand_to", "Hand to bot…"),
        ("bot.header", "{goal} · {branch}"),
        ("bot.header_goal_landings", "{goal} · {branch} · {n} landings"),
        ("bot.header_branch", "{branch}"),
        ("bot.header_branch_ahead", "{branch} +{n}"),
        ("bot.header_branch_landings", "{branch} · {n} landings"),
        ("bot.mark_name", "{name}"),
        ("bot.wake.due", "due now"),
        ("bot.wake.last", "last {time}"),
        ("bot.wake.group.time", "Time"),
        ("bot.wake.group.task", "Task"),
        ("bot.wake.group.message", "Message"),
        ("bot.wake.group.other", "Other"),
        ("bot.wake.line", "{condition} · {when}"),
        ("bot.wake.line_inactive", "{condition} · {when} · not active"),
        ("bot.wake.never", "not fired yet"),
        ("bot.wake.next", "next {time}"),
        ("bot.wake.none", "this bot only runs when a person talks to it"),
        ("bot.wake.every_second", "every second"),
        ("bot.wake.every_seconds", "every {n} seconds"),
        ("bot.wake.every_minute", "every minute"),
        ("bot.wake.every_minutes", "every {n} minutes"),
        ("bot.wake.every_hour", "every hour"),
        ("bot.wake.every_hours", "every {n} hours"),
        ("bot.wake.every_day", "every day"),
        ("bot.wake.every_days", "every {n} days"),
        ("bot.wake.round", "woken by {kind} · {condition}"),
        ("bot.wake.round_fires", "woken by {kind} · {condition} · {n} fires"),
        ("bot.wake.unknown_condition", "no condition given"),
        ("bot.merge_into", "{n} commits into {target}"),
        ("bot.merge_into_one", "1 commit into {target}"),
        ("bot.merge_into_repos", "{n} commits into {target} ({repos})"),
        ("bot.merge_repo", "{repo} {n}"),
        ("bot.model", "Model"),
        ("bot.name", "Name"),
        ("bot.name.host", "“host” is a person's name, so it cannot be a bot's."),
        ("bot.new", "New bot"),
        ("bot.new_hint", "The bot starts on its own branch, bot/<name>, and owns the tasks it opens."),
        ("bot.new_title", "New bot"),
        ("bot.rail_prefix", "{name} · "),
        ("bot.role", "Role"),
        ("bot.role_hint", "A bot is created with the bot role."),
        ("bot.role_source_builtin", "The built-in bot role."),
        ("bot.role_source_project", "Declared by {file}."),
        ("bot.status.ended", "ended"),
        ("bot.status.idle", "idle"),
        ("bot.status.reopened", "reopened"),
        ("bot.status.working", "working"),
        ("bot.take_back", "Take back"),
        ("chip.queued", "Queued"),
        ("bot.took_back", "{name} took this task back, {time}"),
        ("bot.took_task", "{name} took this task, {time}"),
        ("bot.work.as_of", "as of {time}"),
        ("bot.work.no_named_task", "{n} ahead on the branch, no task named"),
        ("bot.work.no_tasks", "nothing ahead of main"),
        ("bot.work.repo", "{repo}  ↑{ahead}"),
        ("bot.work.repo_behind", "{repo}  ↑{ahead}  behind {behind}"),
        ("bot.work.task", "{title} · {id}"),
        ("bot.work.task_red", "{title} · {id}  ⚠"),
        ("bot.work.uncommitted", "{n} uncommitted"),
        ("bot.work.uncommitted_task", "{n} uncommitted in {task}"),
        ("centre.empty", "Nothing is open here yet."),
        ("chat.busy_hint", "The agent is working. A message you send now steers it; Stop ends the turn."),
        ("chat.ended", "This session has ended. Start a new one to continue."),
        ("chat.reopened", "This session was reopened: a new one continues it from the hand-over."),
        ("chat.error.close", "Close"),
        ("chat.failed", "Something went wrong. Try again."),
        ("chat.stream_dropped", "The stream dropped; the turn is still running on the server."),
        ("chat.failed_line", "Something went wrong: {error}"),
        ("chat.gap", "{n} messages are not loaded here · load"),
        ("chat.gap_loading", "loading the messages in between…"),
        ("chat.hint.queue", "↵ queue · ⇧↵ newline"),
        ("chat.hint.send", "↵ send · ⇧↵ newline"),
        ("chat.older", "{n} earlier messages · load"),
        ("chat.older_loading", "loading earlier messages…"),
        ("chat.trimmed", "The {n} oldest messages were set aside to keep this conversation's memory bounded. Load them again from the top of the conversation."),
        ("chat.land_why", "These changes go onto the main branch as they are when the running turn has ended, without checks. A record is kept."),
        ("chat.pick_session", "Pick a session or start a new one."),
        ("chat.not_sent", "Not sent: {reason}"),
        ("chat.placeholder", "Write a message…"),
        ("chat.placeholder_steer", "Steer the running turn…"),
        ("chat.queue.head", "{n} queued · sent one at a time, top first"),
        ("chat.queue.posted", "on its way"),
        ("chat.queue.note", "Alt+↑↓ reorder · ⌫ deletes the chosen one · ↵ edits it in place. Once sent, the agent has it."),
        ("chat.send_again", "Send again"),
        ("chat.reminder", "Reminder"),
        ("chat.reminder.coalesced", "{n} fires while busy · one round"),
        ("chat.reminder.not_instruction", "not an instruction"),
        ("chat.reminder.subject", "{kind} subscription {subscription} · {condition}"),
        ("chat.queue.left", "{n} queued · the turn ended: send them as a new turn, or discard them?"),
        ("chat.status.stopping", "Stopping…"),
        ("chat.status.thinking", "thinking"),
        ("chat.sending", "sending…"),
        ("chat.steered", "steered"),
        ("chat.stopped", "Stopped"),
        ("chat.strip_row", "{title} · {state}"),
        ("chat.strip_state.waiting", "Waiting for you"),
        ("chat.strip_state.working", "Working"),
        ("chat.strip_summary", "This session · {tasks} · {waiting} waiting"),
        ("chat.task_card", "Opened task {id} · {title}"),
        ("chat.thought_for", "Thought for {time}"),
        ("chat.today", "Today"),
        ("chat.tool.changes", "+{add} −{del}"),
        ("chat.tool.earlier", "{n} earlier steps"),
        ("chat.tool.failed_suffix", "{n} failed: {names}"),
        ("chat.tool.failed_word", "failed"),
        ("chat.tool.hits", "{n} hits"),
        ("chat.tool.arg", "Argument"),
        ("chat.tool.opened_row", "{id} · {title}"),
        ("chat.tool.result", "Result"),
        ("chat.tool.steps_folded", "{n} steps"),
        ("chat.tool.verb.bash", "running a command"),
        ("chat.tool.verb.edit", "editing a file"),
        ("chat.working", "Working"),
        ("chip.done", "Done"),
        ("chip.stopped", "Stopped"),
        ("chip.waiting", "Waiting for you"),
        ("chip.working", "Working"),
        ("copy.copied", "Copied"),
        ("copy.markdown", "Copy as Markdown"),
        ("cost.agent", "agent"),
        ("cost.cached", "{p}%"),
        ("cost.checks", "checks"),
        ("cost.dash", "—"),
        ("cost.landing", "landing"),
        ("cost.ms", "{m} m {s} s"),
        ("cost.open_for", "open for {time}"),
        ("cost.s", "{s} s"),
        ("cost.time", "Time"),
        ("cost.total", "total"),
        ("cost.tokens", "{in} in · {out} out · {cached} cached"),
        ("cost.tokens_none", "—"),
        ("cost.usage", "{in} in · {out} out"),
        ("cost.waiting", "waiting for you"),
        ("cost.with_turns", "{tokens} · {rounds} · {turns} turns"),
        ("file.close", "Close"),
        ("file.kind.3mf", "3D model (3MF)"),
        ("file.kind.csv", "CSV table"),
        ("file.kind.markdown", "Markdown document"),
        ("file.kind.docx", "Word document"),
        ("file.kind.glb", "3D model (glTF binary)"),
        ("file.kind.gltf", "3D model (glTF)"),
        ("file.kind.obj", "3D model (OBJ)"),
        ("file.kind.pdf", "PDF document"),
        ("file.kind.pptx", "PowerPoint presentation"),
        ("file.kind.stl", "3D model (STL)"),
        ("file.kind.svg", "SVG image"),
        ("file.kind.xlsx", "Excel workbook"),
        ("file.not_shown", "This file could not be displayed."),
        ("file.page", "{n} / {of}"),
        ("file.reset_view", "Reset view"),
        ("file.solid", "Solid"),
        ("file.wireframe", "Wireframe"),
        ("usage.title", "Token use"),
        ("usage.round", "Round {n} · {step}"),
        ("usage.review_round", "Review round {n}"),
        ("usage.other", "Outside the rounds"),
        ("usage.line", "{calls} calls · {in} in ({cached} cached, {uncached} uncached) · {out} out · max {max}"),
        ("usage.line_no_max", "{calls} calls · {in} in ({cached} cached, {uncached} uncached) · {out} out"),
        ("usage.no_calls", "no calls yet"),
        ("usage.cached_percent", "{p}%"),
        ("usage.over_cap", "over the cap"),
        ("usage.so_far", "so far"),
        ("usage.total", "Total · {line}"),
        ("file.copy_path", "Copy path"),
        ("file.no_viewer", "This kind of file has no viewer here yet. Open it in its own application."),
        ("file.open", "Open"),
        ("file.open_external", "Open externally"),
        ("file.picture_open", "Open the picture"),
        ("file.reload", "Show again"),
        ("file.reveal", "Reveal in Finder"),
        ("file.save_as", "Save as…"),
        ("file.preview_too_large", "No preview: {size} is above the {cap} limit."),
        ("first.title", "sandbar works on one project at a time."),
        ("health.degraded", "Part of sandbar is not answering right now, so tasks may not run."),
        ("health.fix", "Run sandbar up, or check that sandbar is running."),
        ("health.unreachable", "sandbar is not answering right now, so nothing will update."),
        ("know.cat.note", "Notes"),
        ("know.cat.other", "Other"),
        ("know.filter.all", "All"),
        ("know.keys", "↑ ↓ move · Enter opens"),
        ("know.none", "This project has no knowledge yet."),
        ("know.search", "Filter by title, tag or body"),
        ("know.status.final", "Final"),
        ("live.editing", "editing {path}"),
        ("live.editing_file", "editing a file"),
        ("live.fetching", "fetching {url}"),
        ("live.reading", "reading {path}"),
        ("live.reporting", "handing in its report"),
        ("live.review_round", "Review round {n}"),
        ("live.round", "Round {n}"),
        ("live.running", "running {what}"),
        ("live.running_command", "running a command"),
        ("live.searching", "searching for {query}"),
        ("live.step", "step {n}"),
        ("live.thinking", "thinking"),
        ("live.this_step", "on this step for {time}"),
        ("live.tokens", "{n} tokens"),
        ("live.tool", "running {name}"),
        ("live.writing_file", "writing {path}"),
        ("live.writing_text", "writing"),
        ("livehtml.failed", "This page could not be shown here."),
        ("livehtml.open", "Open in browser"),
        ("livehtml.title", "HTML page"),
        ("notice.dismiss", "Dismiss"),
        ("notice.projects_too_old", "This control plane is too old to list projects, so sandbar should be upgraded."),
        ("permission.detail.full-access", "no sandbox"),
        ("permission.full-access", "Full access"),
        ("permission.read-only", "Read only"),
        ("permission.workspace-write", "Workspace write"),
        ("quit.confirm", "Quit"),
        ("quit.in_flight_both", "Still running: {tasks}: {task_names} · {sessions}: {session_names}"),
        ("quit.in_flight_sessions", "Still running: {sessions}: {names}"),
        ("quit.in_flight_tasks", "Still running: {tasks}: {names}"),
        ("quit.more", "and {n} more"),
        ("quit.task", "{title} · {id}"),
        ("quit.title", "Quit sandbar?"),
        ("quit.why", "Quitting stops the worker and control plane, the gateway and the temporal server. Anything running is interrupted, and it resumes at the next launch."),
        ("rail.detail", "{id} · {what} · this turn {time}"),
        ("rail.detail_plain", "{id} · {what}"),
        ("rail.done", "Done"),
        ("rail.earlier", "Earlier"),
        ("rail.files_keys", "↑ ↓ move · → expands · ← folds · Enter opens"),
        ("rail.folded", "×{n}"),
        ("rail.grip", "Drag to resize · Double-click resets"),
        ("rail.in_progress", "In progress"),
        ("rail.loading", "Loading…"),
        ("rail.no_tasks", "No tasks yet."),
        ("rail.oldest", "oldest {t}"),
        ("rail.project_root", "Project root"),
        ("rail.queue_holding", "{running} running, at most {max}"),
        ("rail.queue_place", "{place} in line"),
        ("rail.queue_since", "queued since {time}"),
        ("rail.queued", "Queued"),
        ("rail.show_more", "Show more"),
        ("rail.today", "Today"),
        ("rail.unreadable", "This file could not be read."),
        ("rail.wait.answer", "answer"),
        ("rail.wait.merge", "merge"),
        ("rail.wait.stopped", "stopped"),
        ("rail.waiting", "Waiting for you"),
        ("rail.yesterday", "Yesterday"),
        ("remove.force", "also close its open tasks without history"),
        ("remove.project", "Project: {project}"),
        ("remove.title", "Remove project?"),
        ("review.answer_fixed", "Fixed in rework"),
        ("review.answer_not_a_problem", "Not a problem"),
        ("review.answer_other", "{answer}"),
        ("review.answer_wontfix", "Kept as is"),
        ("review.blocking_mark", "Blocking"),
        ("review.blocked_line", "The review still has blocking findings after {rounds} rounds of rework, so this is yours to decide: continue for another round of rework, or reject with a reason. Nothing lands while a finding blocks."),
        ("review.disposition", "Rework answered"),
        ("review.earlier", "Earlier rounds"),
        ("review.n_blocking", "{n} {noun}"),
        ("review.n_notes", "{n} {noun}"),
        ("review.n_rereported", "re-reported {n}"),
        ("review.n_resolved", "resolved {n}"),
        ("review.n_rounds", "round {n}"),
        ("review.none", "Reviewer: no findings"),
        ("review.open_after", "To answer, reject with the answer as the reason; continue runs the round again from the work it left, without an answer."),
        ("review.open_title", "Open questions"),
        ("review.record.closing", "The reviewer's closing words"),
        ("review.record.no_findings", "No findings."),
        ("review.record.non_blocking", "Non-blocking"),
        ("review.record.n_non_blocking", "{n} non-blocking"),
        ("review.record.note", "Note"),
        ("review.record.ran", "Read and ran"),
        ("review.record.ran_for", "ran {time}"),
        ("review.record.round", "Round {n}"),
        ("review.record.running_for", "{time} so far"),
        ("review.record.running_since", "running since {time}"),
        ("review.record.stopped_why", "stopped: {reason}"),
        ("review.reproduction", "How to see it"),
        ("review.spec_quote", "The spec says"),
        ("review.status.open", "open"),
        ("review.status.rereported", "re-reported in round {n}"),
        ("review.status.resolved", "resolved in round {n}"),
        ("review.title", "Reviewer"),
        ("session.delete_title", "Delete this session?"),
        ("session.deleted", "Session deleted. Its messages and files are gone for good."),
        ("session.reopened", "Session reopened. The new one that continues it is open."),
        ("session.end_title", "End this session?"),
        ("session.ended_refusal", "The server refused that: this session has ended, so it cannot be renamed."),
        ("session.ended_rename", "This session has ended, so it cannot be renamed."),
        ("session.full_access_confirm", "Full access"),
        ("session.full_access_title", "Give this session full access?"),
        ("session.full_access_why", "Commands run without the sandbox: they can touch any file on this Mac. The change applies from the next turn."),
        ("session.name_needed", "Give the session a name, or press Esc to cancel."),
        ("session.name_taken", "That name is already in use."),
        ("session.untitled", "Untitled session"),
        ("settings.appearance.dark", "Dark"),
        ("settings.auto_approve_mark", "Auto-approve merges · on"),
        ("settings.bots", "Bots"),
        ("settings.bots.auto_approve", "Approve merge tickets on their own"),
        ("settings.bots.auto_approve_why", "While on, a merge ticket whose every declared verification is green is approved and lands without waiting for you; a red or unfinished one still waits. Off, every merge ticket waits for you. A mark stays at the top of the window while it is on."),
        ("settings.bots.auto_reopen", "Reopen a bot's session on its own"),
        ("settings.bots.reopen_at", "after a model call of at least"),
        ("settings.bots.tokens", "tokens"),
        ("settings.bots.unavailable", "This control plane does not keep settings yet: update it to reopen a bot's session on its own."),
        ("settings.gateway", "Gateway"),
        ("settings.gateway.col_cached", "Cached"),
        ("settings.gateway.col_calls", "Calls"),
        ("settings.gateway.col_completion", "Completion"),
        ("settings.gateway.col_crossed", "calls · share"),
        ("settings.gateway.col_key", "Key"),
        ("settings.gateway.col_last_call", "Last call"),
        ("settings.gateway.col_moved_calls", "Moved calls"),
        ("settings.gateway.col_moves", "Moves"),
        ("settings.gateway.col_prompt", "Prompt"),
        ("settings.gateway.col_route", "Route"),
        ("settings.gateway.col_route_model", "Source × model"),
        ("settings.gateway.col_state", "State"),
        ("settings.gateway.col_total", "Total"),
        ("settings.gateway.col_until", "Marked until"),
        ("settings.gateway.col_written", "Written"),
        ("settings.gateway.crossed", "{calls} · {share}"),
        ("settings.gateway.cut_bot", "Bot"),
        ("settings.gateway.cut_class", "Class"),
        ("settings.gateway.cut_model", "Model"),
        ("settings.gateway.cut_project", "Project"),
        ("settings.gateway.cut_session", "Session"),
        ("settings.gateway.cut_source", "Source"),
        ("settings.gateway.cut_task", "Task"),
        ("settings.gateway.dash", "–"),
        ("settings.gateway.empty", "Nothing to show in this window."),
        ("settings.gateway.group_crossed", "Crossed the bound"),
        ("settings.gateway.group_first_byte", "First byte"),
        ("settings.gateway.group_silence", "Longest silence"),
        ("settings.gateway.group_whole", "Whole time"),
        ("settings.gateway.h", "{n} h"),
        ("settings.gateway.health_degraded", "degraded"),
        ("settings.gateway.health_ok", "ok"),
        ("settings.gateway.health_unknown", "not answered yet"),
        ("settings.gateway.health_unreachable", "unreachable"),
        ("settings.gateway.in_min", "{n} min"),
        ("settings.gateway.in_s", "{n} s"),
        ("settings.gateway.last_call", "{class} · {time}"),
        ("settings.gateway.latency", "Latency, the last 24 hours"),
        ("settings.gateway.latency_bound", "Latency, the last 24 hours · cut at the stall bound of {s} s"),
        ("settings.gateway.m", "{n} m"),
        ("settings.gateway.machine", "The machine, now"),
        ("settings.gateway.ms", "{n} ms"),
        ("settings.gateway.p50", "p50"),
        ("settings.gateway.p90", "p90"),
        ("settings.gateway.p99", "p99"),
        ("settings.gateway.percent", "{p}%"),
        ("settings.gateway.reading", "Reading…"),
        ("settings.gateway.route_of", "{source}/{model}"),
        ("settings.gateway.s", "{n} s"),
        ("settings.gateway.sources", "Sources now"),
        ("settings.gateway.until_in", "{time} · in {left}"),
        ("settings.gateway.usage", "Usage, the last 24 hours"),
        ("settings.models_route", "{route} · {state}"),
        ("settings.models_route_until", "{route} · {state}, until {time}"),
        ("settings.models_sources_all_marked", "· all sources marked"),
        ("settings.models_sources_marked", "· {n} of {m} sources marked"),
        ("settings.models_unreachable", "The list of models could not be read. Check that the gateway is running, then open Settings again."),
        ("settings.models_where", "Providers and models are configured in the gateway's configuration, which sandbar setup writes. This list is read-only."),
        ("settings.title", "Settings"),
        ("sidebar.grip", "Drag to resize · Double-click resets"),
        ("sidebar.new_session", "New session"),
        ("sidebar.no_sessions", "No sessions yet."),
        ("start.failed", "sandbar up failed (exit {code})"),
        ("start.not_started", "sandbar up could not start."),
        ("start.retry", "Retry"),
        ("start.title", "Starting sandbar…"),
        ("start.unanswered", "sandbar up finished, but sandbar is not answering right now."),
        ("status.idle", "Idle"),
        ("status.need_you", "{n} need you"),
        ("status.need_you_running", "{n} need you · {m} running"),
        ("status.need_you_running_session", "{n} need you · {m} running · chat working"),
        ("status.need_you_session", "{n} need you · chat working"),
        ("status.session", "Chat is working"),
        ("status.unknown_version", "version unknown"),
        ("status.version_build", "{build} · {version}"),
        ("status.working", "Working on {n} {noun}"),
        ("status.working_session", "Working on {n} {noun} · chat working"),
        ("step.agent", "Agent worked on it"),
        ("step.approval", "Waited for you"),
        ("step.approved", "Approved"),
        ("step.continued", "Continued (round {n})"),
        ("step.done", "done"),
        ("step.not_run", "not run"),
        ("task.check.ran_host_sandbox", "host · sandboxed"),
        ("task.check.ran_host", "host"),
        ("task.check.ran_container", "container"),
        ("step.other", "Other"),
        ("step.rejected", "Rejected"),
        ("step.review", "Reviewed the work"),
        ("step.running", "running"),
        ("step.skipped", "skipped"),
        ("step.stopped", "stopped"),
        ("step.timeline.approval", "Approval"),
        ("step.timeline.checks", "Checks"),
        ("step.timeline.history", "History"),
        ("step.timeline.review", "Review"),
        ("step.timeline.worked", "Worked"),
        ("step.tried_times", "tried {n} times"),
        ("step.verify", "Checks ran"),
        ("step.wait_stopped", "Stopped"),
        ("step.waiting_for_you", "Waiting for you"),
        ("step.waiting_round", "waiting for round {n}"),
        ("tab.badge.needs_you", "Waiting for your decision"),
        ("tab.menu.repositories", "Repositories"),
        ("task.approve", "Approve"),
        ("task.approve_hint", "Approve lands these changes on main."),
        ("task.cancel", "Cancel task"),
        ("task.changes_counts", "+{add} −{del} · {files}"),
        ("task.changes_so_far", "Changes so far"),
        ("task.changes_round_not_yet", "This round has not written a file yet."),
        ("task.changes_candidate_note", "These changes are the candidate the checks are running on."),
        ("task.changes_candidate_empty", "The changes are the candidate the checks are running on, and it holds no files yet."),
        ("task.changes_moved_on", "The worktree has moved on since this candidate was computed."),
        ("task.checks", "Checks"),
        ("task.checks_failed", "Checks failed · {checks}"),
        ("task.checks_none", "no checks declared"),
        ("task.checks_not_run", "Checks not run · {checks}"),
        ("task.checks_ok", "checks passed"),
        ("task.checks_passed", "Checks passed · {checks}"),
        ("task.checks_running", "Checks running · {checks}"),
        ("task.continue", "Continue"),
        ("task.continue_hint", "Continue starts the next round from the work the stopped round left. Nothing lands."),
        ("task.continue_hint_provider", "The model provider's usage limit stopped the round; it resets at {reset}. Continue starts the next round from the work the stopped round left. Nothing lands."),
        ("task.continue_hint_provider_plain", "The model provider's usage limit stopped the round. Continue starts the next round from the work the stopped round left. Nothing lands."),
        ("task.merge.level", "nothing to merge: the branch is level with {target}"),
        ("task.merge.behind", "nothing to merge: the branch is {behind} behind {target}"),
        ("task.new_title", "New task"),
        ("task.no_changes", "Nothing has changed yet."),
        ("task.note_attribution", "{actor} · {time}"),
        ("task.note_unknown_actor", "someone"),
        ("task.note_unknown_time", "time unknown"),
        ("task.notes", "Notes"),
        ("task.notes_hint", "Added after this task's brief. A note takes effect from the next round."),
        ("task.reason_canceled", "Canceled from the command line"),
        ("task.reject", "Reject"),
        ("task.reject_title", "Why reject this?"),
        ("task.reopen", "Reopen as new task"),
        ("task.review", "Review"),
        ("task.no_activity", "No activity yet."),
        ("task.state.agent", "stopped: {summary}"),
        ("task.state.approved_by", "Approved by {name}"),
        ("task.state.approved_by_you", "Approved by you"),
        ("task.state.checks_going", "the checks, {running} of {total} still running"),
        ("task.state.done", "done"),
        ("task.state.needed_approve", "approve to land it, or reject"),
        ("task.state.needed_continue", "continue for another round, or reject"),
        ("task.state.needed_nothing", "nothing is needed from you"),
        ("task.state.review_none", "the review blocks nothing"),
        ("task.state.review_since", "the review since {time}"),
        ("task.state.running", "running"),
        ("task.front", "Move to front"),
        ("task.state.queued_fronted", "moved to the front by {name}, {time}"),
        ("task.state.queued_holding", "{running} running, at most {max}"),
        ("task.state.queued_place", "{place} in line"),
        ("task.state.queued_since", "since {time}"),
        ("task.state.queued_word", "waiting"),
        ("task.state.resuming", "Interrupted · resuming (attempt {attempt} of {limit})"),
        ("task.state.resuming_attempt", "resuming (attempt {attempt} of {limit})"),
        ("task.state.review_blocking", "the reviewer is blocking"),
        ("task.state.stopped", "stopped: {reason}"),
        ("task.state.stopped", "stopped: {reason}"),
        ("task.state.stopped_word", "stopped"),
        ("task.state.waiting_for_you", "Waiting for you"),
        ("task.state.waiting_plain", "Waiting for you · {checks}"),
        ("task.state.with_tries", "{what}, tried {n} times"),
        ("task.activity", "Activity"),
        ("task.tab.add", "+{n}"),
        ("task.tab.checks", "Checks"),
        ("task.tab.checks_running", "running {passed}/{total}"),
        ("task.tab.checks_value", "{passed}/{total}"),
        ("task.tab.del", "−{n}"),
        ("task.tab.steps_running", "{step} running"),
        ("task.tab.steps_stopped", "{step} stopped"),
        ("task.tab.steps_stopped_why", "{step} stopped: {reason}"),
        ("task.tab.steps_running_since", "{step} running since {time}"),
        ("task.tab.review_found_none", "Review found none"),
        ("time.d_ago", "{n} d ago"),
        ("time.h_ago", "{n} h ago"),
        ("time.just_now", "just now"),
        ("time.min_ago", "{n} min ago"),
        ("tool.name.bash", "Bash"),
        ("tool.noun.command", "command"),
        ("tool.noun.commands", "commands"),
        ("tool.noun.file", "file"),
        ("tool.noun.files", "files"),
        ("tool.noun.step", "step"),
        ("tool.noun.task", "task"),
        ("tool.verb.edit", "Edited"),
        ("tool.verb.context", "Context edited"),
        ("tool.verb.open", "Opened"),
        ("tool.verb.read", "Read"),
        ("tool.verb.run", "Ran"),
        ("tool.verb.search", "Searched"),
    ];

    /// The plural forms among the sample, as their templates: `count` fills `{n}` and
    /// `{noun}` in them.
    const PINNED_PLURALS: &[(&str, &str)] = &[
        ("file.rows_shown", "first {n} {noun} of {of}"),
        ("attach.too_many", "{n} {noun}"),
        ("bot.wake.summary", "{n} {noun}"),
        ("chat.status.calls", "{n} {noun} so far"),
        ("chat.tool.group_calls", "{n} {noun}"),
        ("live.model_calls", "{n} {noun}"),
        ("live.tool_calls", "{n} {noun}"),
        ("n.files", "{n} {noun}"),
        ("n.files_changed", "{n} {noun} changed"),
        ("n.matches", "{n} {noun}"),
        ("n.questions", "{n} {noun}"),
        ("n.repositories", "{n} {noun}"),
        ("n.rounds", "{n} {noun}"),
        ("n.sessions", "{n} {noun}"),
        ("n.steps", "{n} {noun}"),
        ("n.tasks", "{n} {noun}"),
        ("review.n_requests", "{n} {noun}"),
        ("file.text_cut", "… ({n} more {noun})"),
    ];

    /// The module names `t` walks: a surface present in one list and missing from the other
    /// would resolve its sentences but not its plural forms.
    #[test]
    fn the_two_lists_name_the_same_modules() {
        let sentences: Vec<&str> = TABLES.iter().map(|(module, _)| *module).collect();
        let plurals: Vec<&str> = PLURALS.iter().map(|(module, _)| *module).collect();
        assert_eq!(sentences, plurals);
        assert_eq!(sentences, vec!["common", "chat", "task", "rail", "sidebar", "bot", "knowledge", "settings"], "one module per surface, and no module for a surface with no words");
    }

    /// One table per surface, and a key in exactly one of them: this is what lets a ticket add
    /// words by touching one file. Also: no sentence left in `mod.rs`, which every ticket would
    /// otherwise collide in again; and a plural form is not a sentence `t` answers (as before
    /// the split, when the plural forms sat apart from the sentences).
    #[test]
    fn no_key_lives_twice_and_every_key_has_a_home() {
        let mut home: BTreeMap<&'static str, &'static str> = BTreeMap::new();
        for (module, table) in TABLES.iter().copied() {
            for &(id, text) in table {
                if let Some(first) = home.insert(id, module) {
                    panic!("{id} lives in {first} and again in {module}: a key has one home");
                }
                assert!(!text.trim().is_empty(), "{id} is empty");
                assert!(!text.contains('\n'), "{id} spans lines");
                assert_eq!(t(id), text, "{id} lives in {module} but t does not reach it");
                assert_eq!(tf(id, &[]), text, "{id} lives in {module} but tf does not reach it");
            }
        }
        let mut plurals: BTreeMap<&'static str, &'static str> = BTreeMap::new();
        for (module, table) in PLURALS.iter().copied() {
            for &(id, text) in table {
                if let Some(first) = plurals.insert(id, module) {
                    panic!("{id} lives in {first} and again in {module}: a key has one home");
                }
                assert!(!text.trim().is_empty(), "{id} is empty");
                assert_eq!(tf(id, &[]), text, "{id} lives in {module} but tf does not reach it");
                assert_eq!(t(id), MISSING, "{id} is a plural form, not a sentence t answers");
            }
        }
        for id in plurals.keys() {
            assert!(!home.contains_key(id), "{id} is both a sentence and a plural form");
        }
        // The machinery above the tests holds no words: a sentence lives in a surface module.
        let machinery = include_str!("mod.rs").split("#[cfg(test)]").next().unwrap_or_default();
        for (n, line) in machinery.lines().enumerate() {
            let row = line.trim_start().starts_with("(\"") && line.contains("\", \"");
            assert!(!row, "line {}: a sentence in mod.rs, not in a surface module: {line}", n + 1);
        }
        assert_eq!(t("nope.nope"), MISSING);
    }

    /// The move was a move: a sample of the table reads as it read before the split. The
    /// sample holds every string a test in the front-end's workspaces asserts on, by its id
    /// or by its words, plus a few from every surface.
    #[test]
    fn a_sample_of_the_table_is_unchanged() {
        for &(id, text) in PINNED {
            assert_eq!(t(id), text, "{id} changed: the split is a move, not an edit");
            assert_eq!(tf(id, &[]), text, "{id} changed as a template");
        }
        for &(id, template) in PINNED_PLURALS {
            let filled = template.replace("{n}", "2").replace("{noun}", "many");
            assert_eq!(count(id, 2, "one", "many"), filled, "{id} changed: the split is a move, not an edit");
        }
    }

    /// The test sources of both workspaces, as text: the front-end's integration tests
    /// (`ui/tests`, which run on the Mac alone) and every `#[cfg(test)]` section under
    /// `ui/core/src` (which run in this gate). A source file is cut at its `#[cfg(test)]`
    /// section, so the words the production code holds are not read as a test's.
    fn test_sources() -> Vec<String> {
        let mut sources: Vec<String> = Vec::new();
        let core = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for dir in [core.join("../tests"), core.join("tests"), core.join("src")] {
            let entries = std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("the test sources: {}: {e}", dir.display()));
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    let mut moved: Vec<std::path::PathBuf> = Vec::new();
                    if dir.ends_with("src") {
                        let root = path.join("tests.rs");
                        moved.push(root.clone());
                        if let Ok(text) = std::fs::read_to_string(&root) {
                            let mut rest = text.as_str();
                            while let Some(at) = rest.find("include!(\"") {
                                rest = &rest[at + 10..];
                                if let Some(name) = rest.split('"').next() {
                                    moved.push(path.join(name));
                                }
                            }
                        }
                    } else if dir.ends_with("../tests") {
                        let inside = std::fs::read_dir(&path).unwrap_or_else(|e| panic!("the test sources: {}: {e}", path.display()));
                        moved.extend(inside.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "rs")));
                    }
                    for file in moved {
                        if file.is_file() {
                            sources.push(std::fs::read_to_string(&file).unwrap());
                        }
                    }
                    continue;
                }
                if path.extension().is_none_or(|x| x != "rs") {
                    continue;
                }
                let src = std::fs::read_to_string(&path).unwrap();
                // The integration tests are all test; a source file's own tests start at its
                // `#[cfg(test)]` section, which is what leaves the view's ids out.
                let tests = if dir.ends_with("tests") { src.as_str() } else { src.find("#[cfg(test)]").map(|at| &src[at..]).unwrap_or_default() };
                sources.push(tests.to_owned());
            }
        }
        sources
    }

    /// The ids the tests in both workspaces name, as `strings::t("…")` and its two
    /// companions spell them. The sources are read from the tree, so a test that starts
    /// asking for a new key is caught here, in either workspace.
    fn ids_a_test_names() -> Vec<String> {
        let mut ids = Vec::new();
        for src in test_sources() {
            for call in ["strings::t(\"", "strings::tf(\"", "strings::count(\""] {
                let mut rest = src.as_str();
                while let Some(at) = rest.find(call) {
                    rest = &rest[at + call.len()..];
                    let id = rest.split('"').next().unwrap_or_default();
                    // An id is a surface word: lowercase, digits, and `.` `_` `-`. Anything
                    // else is prose (`strings::t("…")` in a comment) or an id built at the
                    // call site, whose literal is named and pinned where it is built.
                    let literal = !id.is_empty() && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'));
                    if literal {
                        ids.push(id.to_owned());
                    }
                }
            }
        }
        ids.sort();
        ids.dedup();
        ids
    }

    /// Every id a test names is in the sample above, so a re-word fails on this gate and not
    /// only in the event tests the Mac runs: the two lists are held in step here. A test
    /// asserting a new key must pin it in the same commit (to `PINNED`, or to `PINNED_PLURALS`
    /// when `count` fills it).
    #[test]
    fn every_id_a_test_names_is_in_the_sample() {
        let named = ids_a_test_names();
        // The scan reads the tree: a wrong path would find nothing and pass. The event tests
        // alone name dozens of ids, so a handful means the sources were not read.
        assert!(named.len() >= 20, "the test sources name the strings, and the scan found {} of them: {named:?}", named.len());
        let mut unpinned = Vec::new();
        for id in named {
            // An id no surface holds is no sentence to keep: `ui/core`'s own tests compare
            // `t("…")` with `t("…")` in places, and a key missing from every module reads as
            // MISSING on both sides. Such a gap is the copy guard's to catch, not this
            // sample's.
            if lookup(&id).is_none() && lookup_plural(&id).is_none() {
                continue;
            }
            let pinned = PINNED.iter().chain(PINNED_PLURALS.iter()).any(|(k, _)| *k == id);
            if !pinned {
                unpinned.push(id);
            }
        }
        assert!(unpinned.is_empty(), "strings a test asks for and the sample does not pin (add them to PINNED, or to PINNED_PLURALS when `count` fills them): {unpinned:?}");
    }

    /// The strings a test reads by the words a frame paints, not by their id: a literal in
    /// `has_text("…")`, `text_bounds("…")` or a `== "…"` names no key, so the id scan above
    /// cannot see it, yet a re-word of the sentence behind it would pass this gate and fail
    /// the event tests on the Mac. Each row is the id and the words the test reads: for a
    /// template, the part of it the test quotes (`Thought for` of `Thought for {time}`); for a
    /// `count` form, the sentence its call site's noun spells (`1 task` of `{n} {noun}`).
    ///
    /// A row's words may sit inside a longer assertion: the compose tests in `ui/core` read
    /// several sentences at once, so a row is named here by the fragment those tests quote.
    /// `"Reviewer: 1 blocking · 4 notes · round 2"` holds `review.title`'s "Reviewer" and
    /// `review.n_rounds`'s "round 2"; `"Edited 2 files · +18 −4"` holds `tool.verb.edit`'s
    /// "Edited"; a group's summary spells its nouns, so `"Ran 2 commands"` holds
    /// `tool.noun.commands`'s "commands". Those are exactly the rows the scan of whole
    /// sentences below misses: their words are one word long, or their static runs are shorter
    /// than the ten characters that scan asks for. So they are named here by hand.
    ///
    /// These are pinned in `PINNED` and `PINNED_PLURALS` with the rest, so a re-word fails
    /// here; this list is what tells the sample they are words a test reads. A test that
    /// starts asserting a new string by its words adds it here and to the sample in the same
    /// commit.
    const WORDS_TESTS_READ: &[(&str, &str)] = &[
        ("attach.too_many", "4 images"),
        ("bot.gave_back", "nightwatch gave this task back, "),
        ("bot.header", " · bot/nightwatch"),
        ("bot.mark_name", "nightwatch"),
        ("bot.merge_into", "2 commits into main"),
        ("bot.merge_into_one", "1 commit into main"),
        ("bot.merge_into_repos", "18 commits into main (app 16, logic 2)"),
        ("bot.merge_repo", "app 16"),
        ("bot.rail_prefix", "nightwatch ·"),
        ("bot.took_back", "host took this task back, "),
        ("bot.took_task", "nightwatch took this task, "),
        ("chat.queue.head", "1 queued · sent one at a time, top first"),
        ("chat.strip_summary", "This session"),
        ("chat.thought_for", "Thought for"),
        ("chat.tool.earlier", "2 earlier steps"),
        ("chat.tool.failed_word", "failed"),
        ("chat.tool.hits", "5 hits"),
        ("chat.tool.opened_row", "t-running · Sort the rail"),
        ("chat.tool.steps_folded", "2 steps"),
        ("file.rows_shown", "first 500 rows of 20000"),
        ("n.tasks", "1 task"),
        ("review.n_rounds", "round 2"),
        ("review.title", "Reviewer: 1 blocking"),
        ("task.state.approved_by", "Approved by nightwatch"),
        ("time.d_ago", "6 d ago"),
        ("tool.name.bash", "Bash"),
        ("tool.noun.commands", "Ran 2 commands"),
        ("tool.verb.edit", "Edited 2 files"),
        ("tool.verb.open", "Opened"),
        ("tool.verb.read", "Read"),
        ("tool.verb.run", "ran 1 command"),
        ("tool.verb.search", "Searched"),
        ("usage.title", "Token use"),
        ("usage.round", "Round 2 · agent · "),
        ("usage.review_round", "Review round 1 · "),
        ("usage.other", "Outside the rounds · "),
        ("usage.line", " uncached) · "),
        ("usage.no_calls", "no calls yet"),
        ("usage.over_cap", "over the cap"),
        ("usage.total", "Total · "),
    ];

    /// Each string a test reads by its words is in the sample, and a test still reads those
    /// words: they are in a string a test source quotes. A test that stops reading one of
    /// them must drop it here (and the sample may keep it, nothing breaks), and this says
    /// which row has gone stale instead of letting the list rot. The words are looked for
    /// inside a quoted string, not as a whole quote, because the compose tests read them
    /// inside a longer sentence.
    #[test]
    fn every_word_a_test_reads_is_in_the_sample() {
        let quoted = quoted_strings(&test_sources());
        // The scan reads the tree: a wrong path would find nothing and pass.
        assert!(quoted.len() >= 50, "the test sources quote their words ({} of them)", quoted.len());
        let mut wrong = Vec::new();
        for &(id, words) in WORDS_TESTS_READ {
            if !is_pinned(id) {
                wrong.push(format!("{id}: a test reads it by its words, and the sample does not pin it"));
                continue;
            }
            if !quoted.iter().any(|q| q.contains(words)) {
                wrong.push(format!("{id}: no test asserts {words:?} any more, so the sample pins words nothing reads"));
            }
        }
        assert!(wrong.is_empty(), "strings a test reads by their words: {wrong:?}");
    }

    /// The other direction: a sentence a test quotes by its words and the sample does not pin
    /// is a re-word this gate would miss. The scan is conservative on purpose, because the
    /// sample lives in the file every ticket edits: it takes a sentence a test quotes whole,
    /// or one holding a distinctive run of ten characters or more that a test quotes. Words
    /// another key also says whole (`Waiting for you` is `chip.waiting`'s) name no key in
    /// particular and are not counted; a form that is nothing but placeholders (`{id} ·
    /// {title}`, `{n} {noun}`) holds no words of its own and is left to `WORDS_TESTS_READ`.
    #[test]
    fn a_sentence_a_test_quotes_by_words_is_in_the_sample() {
        let quoted = quoted_strings(&test_sources());
        // The scan reads the tree: a wrong path would find no quote and pass.
        assert!(quoted.len() >= 50, "the test sources quote their words ({} of them)", quoted.len());
        let mut unpinned = Vec::new();
        for (id, text) in all_rows() {
            if is_pinned(id) {
                continue;
            }
            // Another key that says these very words is pinned, so this one's re-word cannot
            // be the only reason a test fails: the words stay in the sample through that one.
            let twin = all_rows().any(|(other, same)| other != id && same == text && is_pinned(other));
            if twin {
                continue;
            }
            let quoted_whole = !text.contains('{') && quoted.iter().any(|q| q == text);
            let run = static_runs(text).into_iter().find(|run| {
                run.chars().count() >= 10 && !all_rows().any(|(_, whole)| whole == *run) && quoted.iter().any(|q| q.contains(run))
            });
            if quoted_whole || run.is_some() {
                unpinned.push(id);
            }
        }
        assert!(unpinned.is_empty(), "sentences a test quotes by their words and the sample does not pin (add them to PINNED, or to PINNED_PLURALS when `count` fills them): {unpinned:?}");
    }

    /// Every row of every table, sentence and plural form: what `t` and `count` can answer.
    fn all_rows() -> impl Iterator<Item = (&'static str, &'static str)> {
        TABLES.iter().chain(PLURALS.iter()).flat_map(|(_, table)| table.iter().copied())
    }

    fn is_pinned(id: &str) -> bool {
        PINNED.iter().chain(PINNED_PLURALS.iter()).any(|(k, _)| *k == id)
    }

    /// The words a sentence holds between its placeholders, trimmed of the punctuation that
    /// joins them: `{n} queued · sent one at a time` gives `queued · sent one at a time`.
    fn static_runs(text: &str) -> Vec<&str> {
        let mut runs = Vec::new();
        let mut from = 0;
        while let Some(at) = text[from..].find('{') {
            let open = from + at;
            runs.push(&text[from..open]);
            match text[open..].find('}') {
                Some(close) => from = open + close + 1,
                None => {
                    from = text.len();
                    break;
                }
            }
        }
        runs.push(&text[from..]);
        runs.into_iter().map(|run| run.trim_matches(|c: char| c.is_whitespace() || "·,.:;?!".contains(c))).filter(|run| !run.is_empty()).collect()
    }

    /// The quoted strings in the test sources: what a test asserts with (`has_text("…")`, a
    /// `== "…"`) and the values it feeds a fixture with. A quote delimits one; an escape
    /// inside it is skipped, which is all a comparison with a table sentence needs.
    fn quoted_strings(sources: &[String]) -> Vec<String> {
        let mut out = Vec::new();
        for src in sources {
            let mut rest = src.as_str();
            while let Some(at) = rest.find('"') {
                let after = &rest[at + 1..];
                let mut chars = after.char_indices();
                let mut end = None;
                while let Some((i, c)) = chars.next() {
                    match c {
                        '\\' => {
                            chars.next();
                        }
                        '"' => {
                            end = Some(i);
                            break;
                        }
                        _ => {}
                    }
                }
                let Some(end) = end else { break };
                out.push(after[..end].to_owned());
                rest = &after[end + 1..];
            }
        }
        out
    }

    #[test]
    fn every_placeholder_in_a_count_has_its_noun() {
        for (_, table) in PLURALS.iter().copied() {
            for &(id, text) in table {
                assert!(text.contains("{n}") && text.contains("{noun}"), "{id}: {text}");
                let _ = tf2(id, 1);
            }
        }
    }

    fn tf2(id: &str, n: u64) -> String {
        tf(id, &[("n", &n.to_string()), ("noun", "x")])
    }

    #[test]
    fn durations_and_counts_in_words() {
        assert_eq!(duration(0.4), "0 s");
        assert_eq!(duration(58.0), "58 s");
        assert_eq!(duration(218.0), "3 m 38 s");
        assert_eq!(duration(3720.0), "1 h 2 m");
        assert_eq!(duration_short(10.4), "10 s");
        assert_eq!(duration_short(1560.0), "26 m", "one unit: the rail's age is not a stopwatch");
        assert_eq!(duration_short(25_200.0), "7 h");
        assert_eq!(count("n.repositories", 1, "repository", "repositories"), "1 repository");
        assert_eq!(count("n.repositories", 3, "repository", "repositories"), "3 repositories");
        assert_eq!(count("n.files_changed", 2, "file", "files"), "2 files changed");
        assert_eq!(count("n.matches", 1, "match", "matches"), "1 match");
        assert_eq!(count("n.matches", 0, "match", "matches"), "0 matches");
        assert_eq!(tf("step.tried_times", &[("n", "3")]), "tried 3 times");
    }

    #[test]
    fn dates_in_local_time() {
        assert_eq!(clock("2026-11-28T06:02:00Z").len(), 5);
        assert!(!is_today("not a date"));
        assert_eq!(short("030b82e9", 7), "030b82e");
        assert_eq!(tokens(&serde_json::json!({"input":1_190_000,"output":21_700,"cached":1_130_000})).unwrap(), "1.19M in (1.13M cached) · 21.7k out");
    }
}
