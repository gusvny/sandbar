//! Bots as the front-end reads them: a bot is a session with a name, a branch and a one-line
//! goal (optional: a bot may start without one), and the tasks whose `owner` is its name are
//! its work. Everything here is a plain decision over the API's own fields, so the rows, the
//! chat's header line, the task title and the sheet's validation agree and can be tested
//! without a window.
//!
//! The control plane's `owner` is the authority on who holds a task; `created_by` only says
//! who opened it. The view never guesses an owner from a creator, and never keeps a second
//! list of bots: `GET /v1/bots` is read for the sheet and the menu, while the sidebar still
//! draws the bot from its session row.

use crate::model::{Activity, BotWork, Session, Task, WakeSource};
use crate::sidebar::Kind;
use crate::strings;
use chrono::TimeZone;
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Subscription {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub session: String,
    #[serde(default)]
    pub source: Value,
    #[serde(default)]
    pub condition: Value,
    #[serde(default)]
    pub condition_summary: String,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub next_due_at: Option<String>,
    #[serde(default)]
    pub last_fired_at: Option<String>,
    #[serde(default)]
    pub coalesced: i64,
}

impl Subscription {
    pub fn kind(&self) -> &str {
        self.source.get("kind").and_then(Value::as_str).map(str::trim).filter(|k| !k.is_empty()).unwrap_or("unknown")
    }
}

/// What a bot is doing, in the one word its sidebar row shows where a person's row has the
/// busy dot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// A turn runs in its session, or one of its tasks is working.
    Working,
    /// No turn and no working task: it waits for a person or for its next turn.
    Idle,
    /// Its session has ended.
    Ended,
    Reopened,
}

impl Status {
    pub fn word(self) -> &'static str {
        match self {
            Status::Working => "bot.status.working",
            Status::Idle => "bot.status.idle",
            Status::Ended => "bot.status.ended",
            Status::Reopened => "bot.status.reopened",
        }
    }
}

/// Why a bot name cannot be used, as the sheet refuses it locally before the server does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameProblem {
    Empty,
    Host,
    /// The name becomes `bot/<name>`, which is a branch name.
    Shape,
}

impl NameProblem {
    pub fn words(self) -> &'static str {
        match self {
            NameProblem::Empty => "bot.name.empty",
            NameProblem::Host => "bot.name.host",
            NameProblem::Shape => "bot.name.shape",
        }
    }
}

/// The branch a bot's work lands on: `bot/<name>`.
pub fn branch(name: &str) -> String {
    format!("bot/{name}")
}

/// The bot that holds a task, from the control plane's `owner`; `None` is a person's work.
pub fn owner(task: &Task) -> Option<&str> {
    task.owner.as_deref().map(str::trim).filter(|o| !o.is_empty())
}

/// A bot session's name: its own `bot_name`, else the title it was given.
pub fn name_of(session: &Session) -> Option<&str> {
    if session.kind() != Kind::Bot {
        return None;
    }
    session.bot_name.as_deref().map(str::trim).filter(|n| !n.is_empty()).or_else(|| session.title.as_deref().map(str::trim).filter(|n| !n.is_empty()))
}

pub fn goal_to_clear(session: &Session) -> Option<(&str, &str)> {
    let goal = session.bot_goal.as_deref().map(str::trim).filter(|g| !g.is_empty())?;
    Some((name_of(session)?, goal))
}

/// A bot's own model of its API row: what the sidebar row and the chat header need, in one
/// place. `None` for a session that is not a bot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotSession {
    pub id: String,
    pub name: String,
    pub goal: String,
    /// `bot/<name>`.
    pub branch: String,
    /// Its tasks that wait for a person.
    pub waiting: usize,
    pub running: usize,
    pub queued: usize,
    pub status: Status,
}

pub fn session_of(session: &Session, tasks: &[Task]) -> Option<BotSession> {
    let name = name_of(session)?.to_owned();
    Some(BotSession {
        id: session.id.clone(),
        name: name.clone(),
        goal: session.bot_goal.clone().unwrap_or_default().trim().to_owned(),
        branch: branch(&name),
        waiting: waiting(tasks, &name),
        running: running(tasks, &name),
        queued: queued(tasks, &name).len(),
        status: status(session, tasks),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkBadge {
    pub total: u64,
    pub line: String,
    pub tip: Vec<String>,
}

pub fn work_badge(name: &str, work: Option<&BotWork>) -> Option<WorkBadge> {
    let work = work?;
    let name = name.trim();
    if name.is_empty() || name_problem(name) == Some(NameProblem::Shape) {
        return None;
    }
    let total: u64 = work.repos.iter().map(|r| r.ahead).sum();
    if work.repos.is_empty() && work.uncommitted == 0 && work.tasks.is_empty() {
        return None;
    }
    let branch = branch(name);
    let line = if total == 0 {
        strings::tf("bot.header_branch", &[("branch", &branch)])
    } else {
        strings::tf("bot.header_branch_ahead", &[("branch", &branch), ("n", &total.to_string())])
    };
    let mut tip: Vec<String> = Vec::new();
    for task in &work.tasks {
        let id = task.id.trim();
        let title = task.title.trim();
        if id.is_empty() && title.is_empty() {
            continue;
        }
        let key = if task.red { "bot.work.task_red" } else { "bot.work.task" };
        tip.push(strings::tf(key, &[("title", title), ("id", id)]));
    }
    if tip.is_empty() {
        tip.push(if total == 0 {
            strings::t("bot.work.no_tasks").to_owned()
        } else {
            strings::tf("bot.work.no_named_task", &[("n", &total.to_string())])
        });
    }
    for r in &work.repos {
        tip.push(if r.behind == 0 {
            strings::tf("bot.work.repo", &[("repo", &r.repo), ("ahead", &r.ahead.to_string())])
        } else {
            strings::tf("bot.work.repo_behind", &[("repo", &r.repo), ("ahead", &r.ahead.to_string()), ("behind", &r.behind.to_string())])
        });
    }
    if work.uncommitted > 0 {
        let n = work.uncommitted.to_string();
        tip.push(match work.uncommitted_task.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            Some(task) => strings::tf("bot.work.uncommitted_task", &[("n", &n), ("task", task)]),
            None => strings::tf("bot.work.uncommitted", &[("n", &n)]),
        });
    }
    tip.push(strings::tf("bot.work.as_of", &[("time", &strings::clock(&work.as_of))]));
    Some(WorkBadge { total, line, tip })
}

pub fn signed_by(task: &Task) -> Option<&str> {
    task.approval
        .as_ref()
        .filter(|a| a.decision.as_deref() == Some("approve"))
        .and_then(|a| a.actor.as_deref())
        .map(str::trim)
        .filter(|a| !a.is_empty() && *a != "host")
}

/// A bot's tasks that wait for the person.
pub fn waiting(tasks: &[Task], name: &str) -> usize {
    tasks.iter().filter(|t| owner(t) == Some(name) && t.outcome() == crate::model::Outcome::WaitingForYou).count()
}

pub fn running(tasks: &[Task], name: &str) -> usize {
    tasks.iter().filter(|t| owner(t) == Some(name) && t.outcome() == crate::model::Outcome::Working).count()
}

pub fn queued<'a>(tasks: &'a [Task], name: &str) -> Vec<&'a Task> {
    let mut queued: Vec<&Task> = tasks.iter().filter(|t| owner(t) == Some(name) && t.outcome() == crate::model::Outcome::Queued).collect();
    queued.sort_by_key(|t| (t.slot.as_ref().and_then(|s| s.place).filter(|p| *p > 0).unwrap_or(i64::MAX), t.id.clone()));
    queued
}

pub fn counts(running: usize, queued: usize) -> (String, String) {
    (strings::tf("bot.row.running", &[("n", &running.to_string())]), strings::tf("bot.row.queued", &[("n", &queued.to_string())]))
}

pub fn queue_tip(name: &str, tasks: &[Task]) -> Option<String> {
    let queued = queued(tasks, name);
    if queued.is_empty() {
        return None;
    }
    let mut lines = vec![strings::tf("bot.queue.head", &[("n", &queued.len().to_string())])];
    lines.extend(queued.iter().map(|t| strings::tf("bot.work.task", &[("title", t.title.trim()), ("id", t.id.trim())])));
    Some(lines.join("\n"))
}

/// The tasks of a bot's that landed on its branch. One task contributes one landing (its
/// worktree's `commit`), never a merge ticket: a merge ticket's worktrees are the project's
/// branch and its own subject.
pub fn landed(tasks: &[Task], name: &str) -> usize {
    let mut ids: BTreeSet<&str> = BTreeSet::new();
    for t in tasks {
        if owner(t) != Some(name) || t.is_merge() || t.close_state.as_deref() != Some("completed") {
            continue;
        }
        let landed = t
            .worktrees
            .iter()
            .filter(|w| w.get("branch").and_then(serde_json::Value::as_str) == Some(branch(name).as_str()))
            .any(|w| w.get("commit").and_then(serde_json::Value::as_str).is_some_and(|c| !c.trim().is_empty()));
        if landed {
            ids.insert(t.id.as_str());
        }
    }
    ids.len()
}

/// How far a bot's branch is ahead, as the task list the view already holds can say it: the
/// landings known from it. `None` when none is known, so the header line says no number
/// rather than inventing `+0`.
pub fn ahead(tasks: &[Task], name: &str) -> Option<usize> {
    let n = landed(tasks, name);
    (n > 0).then_some(n)
}

/// What a bot is doing: a running turn, a working task, or nothing; an ended session wins.
pub fn status(session: &Session, tasks: &[Task]) -> Status {
    if session.reopened() {
        return Status::Reopened;
    }
    if session.ended {
        return Status::Ended;
    }
    if session.busy {
        return Status::Working;
    }
    let Some(name) = name_of(session) else { return Status::Idle };
    let working = tasks.iter().any(|t| owner(t) == Some(name) && t.is_open() && t.outcome() == crate::model::Outcome::Working);
    if working {
        Status::Working
    } else {
        Status::Idle
    }
}

fn clock_of(a: &Activity) -> String {
    let clock = strings::clock(&a.started_at);
    if clock.trim().is_empty() {
        strings::t("bot.just_now").to_owned()
    } else {
        clock
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotHeader {
    pub goal: String,
    pub branch: String,
    pub landings: Option<usize>,
    pub delivery_mode: String,
}

pub fn header(goal: &str, name: &str, landings: Option<usize>) -> BotHeader {
    BotHeader { goal: goal.trim().to_owned(), branch: branch(name.trim()), landings: landings.filter(|n| *n > 0), delivery_mode: "off".to_owned() }
}

pub fn session_line(goal: &str, name: &str, landings: Option<usize>) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let goal = goal.trim();
    let branch = branch(name);
    let n = landings.map(|n| n.to_string());
    Some(match (goal.is_empty(), n.as_deref()) {
        (false, Some(n)) => strings::tf("bot.header_goal_landings", &[("goal", goal), ("branch", &branch), ("n", n)]),
        (false, None) => strings::tf("bot.header", &[("goal", goal), ("branch", &branch)]),
        (true, Some(n)) => strings::tf("bot.header_branch_landings", &[("branch", &branch), ("n", n)]),
        (true, None) => strings::tf("bot.header_branch", &[("branch", &branch)]),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WakeGroup {
    pub heading: Option<String>,
    pub rows: Vec<WakeRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WakeRow {
    pub condition: String,
    pub when: String,
    pub active: bool,
}

impl WakeRow {
    pub fn line(&self) -> String {
        if self.when.is_empty() {
            return self.condition.clone();
        }
        let key = if self.active { "bot.wake.line" } else { "bot.wake.line_inactive" };
        strings::tf(key, &[("condition", &self.condition), ("when", &self.when)])
    }
}

impl WakeGroup {
    pub fn count(&self) -> usize {
        self.rows.len()
    }
}

fn next_due(subs: &[Subscription]) -> Option<i64> {
    subs.iter().filter(|s| s.active).filter_map(|s| s.next_due_at.as_deref().and_then(wake_ms)).min()
}

pub fn wake_summary(subscriptions: Option<&[Subscription]>, now_ms: i64) -> Option<String> {
    let subs = subscriptions?;
    if subs.is_empty() {
        return None;
    }
    let n = strings::count("bot.wake.summary", subs.len() as u64, "wake", "wakes");
    match next_due(subs) {
        Some(at) => Some(format!("{n} · next {}", wake_clock(at, now_ms))),
        None => Some(n),
    }
}

pub fn wake_groups(subscriptions: Option<&[Subscription]>, now_ms: i64) -> Vec<WakeGroup> {
    match subscriptions {
        None => Vec::new(),
        Some([]) => vec![WakeGroup { heading: None, rows: vec![WakeRow { condition: strings::t("bot.wake.none").to_owned(), when: String::new(), active: true }] }],
        Some(subs) => {
            let mut groups = Vec::new();
            for group in ["time", "task", "message", "other"] {
                let rows: Vec<WakeRow> = subs.iter().filter(|s| wake_group(s) == group).map(|s| wake_row(s, now_ms)).collect();
                if !rows.is_empty() {
                    groups.push(WakeGroup { heading: Some(wake_heading(group).to_owned()), rows });
                }
            }
            groups
        }
    }
}

pub fn wake_lines(subscriptions: Option<&[Subscription]>, now_ms: i64) -> Vec<String> {
    wake_groups(subscriptions, now_ms).into_iter().flat_map(|g| g.heading.into_iter().chain(g.rows.into_iter().map(|r| r.line()))).collect()
}

fn wake_group(sub: &Subscription) -> &'static str {
    match sub.kind() {
        "time" => "time",
        "task" => "task",
        "message" => "message",
        _ => "other",
    }
}

fn wake_heading(group: &str) -> &'static str {
    match group {
        "time" => strings::t("bot.wake.group.time"),
        "task" => strings::t("bot.wake.group.task"),
        "message" => strings::t("bot.wake.group.message"),
        _ => strings::t("bot.wake.group.other"),
    }
}

pub fn wake_line(sub: &Subscription, now_ms: i64) -> String {
    wake_row(sub, now_ms).line()
}

pub fn wake_row(sub: &Subscription, now_ms: i64) -> WakeRow {
    WakeRow { condition: wake_condition(sub), when: wake_when(sub, now_ms), active: sub.active }
}

fn wake_condition(sub: &Subscription) -> String {
    let summary = sub.condition_summary.trim();
    let fallback = if summary.is_empty() { strings::t("bot.wake.unknown_condition").to_owned() } else { summary.to_owned() };
    if sub.kind() != "time" {
        return fallback;
    }
    if matches!(sub.condition.get("mode").and_then(Value::as_str), Some("interval" | "every")) {
        if let Some(seconds) = sub.condition.get("seconds").and_then(Value::as_u64) {
            return wake_every(seconds);
        }
    }
    match summary_seconds(summary) {
        Some(seconds) => wake_every(seconds),
        None => fallback,
    }
}

fn summary_seconds(summary: &str) -> Option<u64> {
    let rest = summary.strip_prefix("every ")?.trim();
    let digits = rest.strip_suffix(" s").or_else(|| rest.strip_suffix(" seconds"))?;
    digits.trim().parse().ok()
}

fn wake_every(seconds: u64) -> String {
    let (plural, singular, n) = if seconds >= 86_400 && seconds % 86_400 == 0 {
        ("bot.wake.every_days", "bot.wake.every_day", seconds / 86_400)
    } else if seconds >= 3_600 && seconds % 3_600 == 0 {
        ("bot.wake.every_hours", "bot.wake.every_hour", seconds / 3_600)
    } else if seconds >= 60 && seconds % 60 == 0 {
        ("bot.wake.every_minutes", "bot.wake.every_minute", seconds / 60)
    } else {
        ("bot.wake.every_seconds", "bot.wake.every_second", seconds)
    };
    if n == 1 {
        strings::t(singular).to_owned()
    } else {
        strings::tf(plural, &[("n", &n.to_string())])
    }
}

fn wake_when(sub: &Subscription, now_ms: i64) -> String {
    if sub.active {
        if let Some(at) = sub.next_due_at.as_deref().and_then(wake_ms) {
            if at <= now_ms {
                return strings::t("bot.wake.due").to_owned();
            }
            return strings::tf("bot.wake.next", &[("time", &wake_clock(at, now_ms))]);
        }
    }
    if let Some(at) = sub.last_fired_at.as_deref().and_then(wake_ms) {
        return strings::tf("bot.wake.last", &[("time", &wake_clock(at, now_ms))]);
    }
    strings::t("bot.wake.never").to_owned()
}

fn wake_ms(iso: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(iso).ok().map(|t| t.timestamp_millis())
}

fn wake_clock(at_ms: i64, now_ms: i64) -> String {
    let Some(at) = chrono::Local.timestamp_millis_opt(at_ms).single() else { return String::new() };
    let today = chrono::Local.timestamp_millis_opt(now_ms).single().map(|t| t.date_naive());
    if Some(at.date_naive()) == today {
        at.format("%H:%M").to_string()
    } else {
        format!("{} {}", at.format("%-d %b"), at.format("%H:%M"))
    }
}

pub fn round_wake_line(source: &WakeSource) -> String {
    let kind = source.kind.trim();
    let condition = source.condition.trim();
    let n = source.coalesced.to_string();
    let args = [("kind", kind), ("condition", condition), ("n", n.as_str())];
    if source.coalesced > 1 {
        strings::tf("bot.wake.round_fires", &args)
    } else {
        strings::tf("bot.wake.round", &args[..2])
    }
}

/// A task's title line, split so the view can draw the owner's name in the bot's violet and
/// the subject in the text colour: the owner (when a bot holds it) and the words after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RailTitle {
    pub owner: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeLoad {
    pub total: u64,
    pub repos: Vec<(String, u64)>,
}

pub fn merge_load(task: &Task) -> Option<MergeLoad> {
    if !task.is_merge() {
        return None;
    }
    if !task.distance.is_empty() {
        return Some(MergeLoad { total: task.distance.iter().map(|d| d.ahead).sum(), repos: task.distance.iter().filter(|d| d.ahead > 0).map(|d| (d.repo.clone(), d.ahead)).collect() });
    }
    let total = u64::try_from(task.commits.len()).ok().filter(|n| *n > 0)?;
    Some(MergeLoad { total, repos: Vec::new() })
}

fn merge_load_line(task: &Task, load: &MergeLoad, project_branch: Option<&str>) -> String {
    let target = task.merge_target().or_else(|| project_branch.map(str::to_owned)).unwrap_or_else(|| "main".to_owned());
    let n = load.total.to_string();
    if load.repos.len() > 1 {
        let repos = load.repos.iter().map(|(repo, ahead)| strings::tf("bot.merge_repo", &[("repo", repo), ("n", &ahead.to_string())])).collect::<Vec<_>>().join(", ");
        strings::tf("bot.merge_into_repos", &[("n", &n), ("target", &target), ("repos", &repos)])
    } else if load.total == 1 {
        strings::tf("bot.merge_into_one", &[("target", &target)])
    } else {
        strings::tf("bot.merge_into", &[("n", &n), ("target", &target)])
    }
}

pub fn rail_title_parts(task: &Task, project_branch: Option<&str>) -> RailTitle {
    let Some(name) = owner(task) else { return RailTitle { owner: None, text: task.title.clone() } };
    let text = merge_load(task).map_or_else(|| task.title.clone(), |load| merge_load_line(task, &load, project_branch));
    RailTitle { owner: Some(name.to_owned()), text }
}

/// The same line as one string (the tests and the tooltip read it this way).
pub fn rail_title(task: &Task, project_branch: Option<&str>) -> String {
    let parts = rail_title_parts(task, project_branch);
    match parts.owner {
        Some(name) => format!("{name} · {}", parts.text),
        None => parts.text,
    }
}

/// A refusal of the sheet, before anything is sent: the name must be usable as `bot/<name>`,
/// and the role must be one the project declares. The goal is not a refusal any more, because
/// a bot may start without one (261205-1EkY).
pub fn name_problem(name: &str) -> Option<NameProblem> {
    let name = name.trim();
    if name.is_empty() {
        return Some(NameProblem::Empty);
    }
    if name == "host" {
        return Some(NameProblem::Host);
    }
    let shape = name.chars().any(char::is_whitespace)
        || name.chars().any(|c| "~^:?*[\\@{}".contains(c))
        || name.contains("..")
        || name.contains("//")
        || name.starts_with('-')
        || name.starts_with('.')
        || name.ends_with('.')
        || name.ends_with(".lock");
    shape.then_some(NameProblem::Shape)
}

/// The Steps line an owner change leaves: "nightwatch took this task, 19:31", or the same
/// for a person taking it back. The activity row is the hand-over call's own (kind `owner`,
/// `assign` or `reassign`, with `{owner, actor}` in its result); an older control plane
/// writes none, and the Steps simply have no such line.
pub fn owner_change_line(a: &Activity) -> Option<String> {
    if !matches!(a.kind.as_str(), "owner" | "assign" | "reassign") {
        return None;
    }
    let result = a.result.as_ref()?;
    let actor = result.get("actor").and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let name = || actor.filter(|a| *a != "host").map(str::to_owned);
    let handed_back = actor.is_some_and(|a| a != "host")
        && result.get("from").and_then(serde_json::Value::as_str) == actor
        && matches!(result.get("to"), None | Some(serde_json::Value::Null))
        && result.get("why").and_then(serde_json::Value::as_str).is_some_and(|w| !w.trim().is_empty());
    if handed_back {
        return Some(strings::tf("bot.gave_back", &[("name", &name().unwrap_or_default()), ("time", &clock_of(a))]));
    }
    let holder = match result.get("owner") {
        Some(serde_json::Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_owned()),
        Some(serde_json::Value::Null) | None => None,
        _ => None,
    };
    let time = clock_of(a);
    match holder {
        Some(name) => Some(strings::tf("bot.took_task", &[("name", &name), ("time", &time)])),
        None => {
            let name = actor.unwrap_or(strings::t("bot.a_person"));
            Some(strings::tf("bot.took_back", &[("name", name), ("time", &time)]))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Session;
    use serde_json::json;

    fn task(id: &str, owner: Option<&str>, state: &str, close: Option<&str>, workflow: &str) -> Task {
        let t = json!({
            "id": id, "project": "p", "title": format!("task {id}"), "state": state,
            "close_state": close, "workflow": workflow, "owner": owner,
            "worktrees": [{"repo": "app", "branch": owner.map(|o| format!("bot/{o}")).unwrap_or_else(|| "main".to_owned()), "base_commit": "b0", "commit": serde_json::Value::Null}]
        });
        serde_json::from_value(t).unwrap()
    }

    fn landed_task(id: &str, owner: &str) -> Task {
        let mut t = task(id, Some(owner), "closed", Some("completed"), "quickdev");
        t.worktrees[0]["commit"] = json!("c1");
        t
    }

    fn session(id: &str, kind: &str, name: Option<&str>, goal: Option<&str>) -> Session {
        Session { id: id.into(), kind: Some(kind.into()), title: name.map(str::to_owned), bot_name: name.map(str::to_owned), bot_goal: goal.map(str::to_owned), ..Default::default() }
    }

    #[test]
    fn a_bot_session_maps_its_kind_name_goal_branch_and_waiting_count_from_the_api() {
        let me = session("s1", "bot", Some("nightwatch"), Some("daily: the whole fault suite green"));
        let tasks = vec![task("t1", Some("nightwatch"), "awaiting_ruling", None, "quickdev"), task("t2", Some("nightwatch"), "running", None, "quickdev"), task("t3", Some("other"), "awaiting_ruling", None, "quickdev")];
        let b = session_of(&me, &tasks).expect("a bot session is one");
        assert_eq!(b.id, "s1");
        assert_eq!(b.name, "nightwatch");
        assert_eq!(b.goal, "daily: the whole fault suite green");
        assert_eq!(b.branch, "bot/nightwatch");
        assert_eq!(b.waiting, 1, "only its own waiting tasks are counted");
        assert_eq!(b.status, Status::Working, "a running task of its own is the bot working");
        assert!(session_of(&session("s2", "chat", None, None), &tasks).is_none(), "a person's session is not a bot");
        let named = Session { title: Some("watcher".into()), ..session("s3", "bot", None, None) };
        assert_eq!(session_of(&named, &[]).unwrap().name, "watcher", "a bot with no bot_name falls back to its title");
    }

    #[test]
    fn a_goal_is_clearable_only_from_a_bot_session_that_holds_one() {
        assert_eq!(goal_to_clear(&session("s1", "bot", Some("nightwatch"), Some("daily: the whole fault suite green"))), Some(("nightwatch", "daily: the whole fault suite green")));
        assert_eq!(goal_to_clear(&session("s2", "bot", Some("nightwatch"), Some("  "))), None, "a blank goal is no goal: nothing to clear");
        assert_eq!(goal_to_clear(&session("s3", "bot", Some("nightwatch"), None)), None, "a bot without a goal has nothing to clear");
        assert_eq!(goal_to_clear(&session("s4", "chat", None, Some("never a person's session"))), None, "never a person's session, whatever it carries");
        assert_eq!(goal_to_clear(&Session::default()), None, "nor a session without a kind");
    }

    #[test]
    fn the_status_is_working_idle_or_ended_from_the_turn_and_the_tasks() {
        let mut me = session("s1", "bot", Some("nightwatch"), Some("g"));
        let mut tasks = vec![];
        assert_eq!(status(&me, &tasks), Status::Idle);
        me.busy = true;
        assert_eq!(status(&me, &tasks), Status::Working, "a running turn");
        me.busy = false;
        tasks.push(task("t1", Some("nightwatch"), "running", None, "quickdev"));
        assert_eq!(status(&me, &tasks), Status::Working, "a working task");
        tasks[0].state = "awaiting_ruling".into();
        assert_eq!(status(&me, &tasks), Status::Idle, "a task waiting for a person is not the bot working");
        me.ended = true;
        assert_eq!(status(&me, &tasks), Status::Ended);
    }

    #[test]
    fn a_bot_counts_what_runs_and_what_waits_and_lists_its_queue_by_place() {
        let waiting_slot = |id: &str, place: i64| {
            let mut t = task(id, Some("nightwatch"), "queued", None, "quickdev");
            t.slot = Some(crate::model::Slot { waiting: true, reason: "queued".into(), running: Some(1), max: Some(1), place: Some(place), since: Some("2026-12-08T20:14:00Z".into()), fronted: None });
            t
        };
        let tasks = vec![
            task("run-1", Some("nightwatch"), "running", None, "quickdev"),
            waiting_slot("q-2", 2),
            waiting_slot("q-1", 1),
            task("someone-elses", Some("watcher"), "queued", None, "quickdev"),
            task("a-persons", None, "running", None, "quickdev"),
            task("at-the-person", Some("nightwatch"), "awaiting_ruling", None, "quickdev"),
        ];
        assert_eq!(running(&tasks, "nightwatch"), 1, "the queued ones are not running");
        let queue = queued(&tasks, "nightwatch");
        assert_eq!(queue.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), vec!["q-1", "q-2"], "the queue is read by its place, never by the list's order");
        assert_eq!(counts(1, 2), (strings::tf("bot.row.running", &[("n", "1")]), strings::tf("bot.row.queued", &[("n", "2")])));
        let tip = queue_tip("nightwatch", &tasks).expect("a bot with a queue has a card");
        let lines: Vec<&str> = tip.lines().collect();
        assert_eq!(lines[0], strings::tf("bot.queue.head", &[("n", "2")]));
        assert_eq!(lines[1], strings::tf("bot.work.task", &[("title", "task q-1"), ("id", "q-1")]));
        assert_eq!(lines[2], strings::tf("bot.work.task", &[("title", "task q-2"), ("id", "q-2")]), "by title with the id after, in start order");
        assert_eq!(queue_tip("nightwatch", &[task("t", Some("nightwatch"), "running", None, "quickdev")]), None, "nothing queued, no queue card");
        assert_eq!(queue_tip("nobody", &tasks), None, "another bot's queue is not this bot's");
    }

    #[test]
    fn the_branch_lead_is_the_landings_the_task_list_can_name() {
        let tasks = vec![landed_task("t1", "nightwatch"), landed_task("t2", "nightwatch"), task("t3", Some("nightwatch"), "running", None, "quickdev"), landed_task("t4", "watcher")];
        assert_eq!(landed(&tasks, "nightwatch"), 2);
        assert_eq!(ahead(&tasks, "nightwatch"), Some(2));
        assert_eq!(ahead(&tasks, "nobody"), None, "nothing known: no number rather than +0");
        let mut not_landed = landed_task("t5", "nightwatch");
        not_landed.worktrees[0]["commit"] = json!(null);
        assert_eq!(landed(&[not_landed], "nightwatch"), 0, "a task with no commit did not land");
        let merge = json!({"id":"m","project":"p","title":"merge bot/nightwatch","workflow":"merge","owner":"nightwatch","worktrees":[{"repo":"app","branch":"main","merge_source":"bot/nightwatch","commit":"c9"}]});
        let merge: Task = serde_json::from_value(merge).unwrap();
        assert_eq!(landed(&[merge], "nightwatch"), 0, "a merge ticket is not a landing of its own");
    }

    fn work(repos: &[(&str, u64, u64)], uncommitted: u64, task: Option<&str>) -> BotWork {
        BotWork {
            repos: repos.iter().map(|(repo, ahead, behind)| crate::model::BotRepoWork { repo: (*repo).to_owned(), ahead: *ahead, behind: *behind }).collect(),
            uncommitted,
            uncommitted_task: task.map(str::to_owned),
            tasks: Vec::new(),
            as_of: "2026-12-08T09:05:00Z".into(),
        }
    }

    fn with_tasks(mut work: BotWork, tasks: &[(&str, &str, bool)]) -> BotWork {
        work.tasks = tasks.iter().map(|(id, title, red)| crate::model::BotTaskWork { id: (*id).to_owned(), title: (*title).to_owned(), red: *red }).collect();
        work
    }

    #[test]
    fn the_work_badge_sums_the_commits_and_names_the_counts() {
        let two = work(&[("app", 2, 0), ("docs", 0, 0)], 0, None);
        let badge = work_badge("nightwatch", Some(&two)).expect("two commits ahead is a badge");
        assert_eq!(badge.total, 2);
        assert_eq!(badge.line, "bot/nightwatch +2", "the row's quiet line names the branch and its lead");
        assert_eq!(badge.tip[0], strings::tf("bot.work.no_named_task", &[("n", "2")]), "commits ahead with no task to name say so, before the counts");
        assert_eq!(badge.tip[1], strings::tf("bot.work.repo", &[("repo", "app"), ("ahead", "2")]));
        assert_eq!(badge.tip[2], strings::tf("bot.work.repo", &[("repo", "docs"), ("ahead", "0")]));
        assert_eq!(badge.tip.last().unwrap(), &strings::tf("bot.work.as_of", &[("time", &strings::clock("2026-12-08T09:05:00Z"))]));

        let behind = work(&[("app", 2, 1)], 0, None);
        let badge = work_badge("nightwatch", Some(&behind)).unwrap();
        assert_eq!(badge.tip[1], strings::tf("bot.work.repo_behind", &[("repo", "app"), ("ahead", "2"), ("behind", "1")]), "a branch behind its repository says so in the counts");

        let dirty = work(&[("app", 0, 0)], 3, Some("261208-xvy4"));
        let badge = work_badge("nightwatch", Some(&dirty)).expect("uncommitted work is a badge even with nothing ahead");
        assert_eq!(badge.total, 0);
        assert_eq!(badge.line, "bot/nightwatch", "nothing ahead draws the branch with no +0");
        assert_eq!(badge.tip[0], strings::t("bot.work.no_tasks"), "nothing ahead is nothing ahead, uncommitted or not");
        assert_eq!(badge.tip[2], strings::tf("bot.work.uncommitted_task", &[("n", "3"), ("task", "261208-xvy4")]), "the dirty worktree is named in the counts");

        let dirty_without_task = work(&[], 1, None);
        assert_eq!(work_badge("nightwatch", Some(&dirty_without_task)).unwrap().tip[1], strings::tf("bot.work.uncommitted", &[("n", "1")]));
    }

    #[test]
    fn a_branch_ahead_with_no_task_named_does_not_say_nothing_is_ahead() {
        let unnamed = work(&[("app", 2, 0)], 0, None);
        let badge = work_badge("nightwatch", Some(&unnamed)).unwrap();
        assert_eq!(badge.line, "bot/nightwatch +2");
        assert_eq!(badge.tip[0], strings::tf("bot.work.no_named_task", &[("n", "2")]), "two ahead and no task named: the card says that");
        assert_ne!(badge.tip[0], strings::t("bot.work.no_tasks"), "…never that nothing is ahead while the row says +2");
        assert_eq!(badge.tip[1], strings::tf("bot.work.repo", &[("repo", "app"), ("ahead", "2")]), "the counts still follow");

        let blank = with_tasks(work(&[("app", 1, 0)], 0, None), &[("", "", false)]);
        let badge = work_badge("nightwatch", Some(&blank)).unwrap();
        assert_eq!(badge.line, "bot/nightwatch +1");
        assert_eq!(badge.tip[0], strings::tf("bot.work.no_named_task", &[("n", "1")]));

        assert_eq!(work_badge("nightwatch", Some(&work(&[("app", 0, 0)], 0, None))).unwrap().tip[0], strings::t("bot.work.no_tasks"));
    }

    #[test]
    fn the_work_card_lists_the_tasks_by_title_then_the_counts_and_marks_a_red_one() {
        let held = with_tasks(
            work(&[("app", 8, 0)], 0, None),
            &[("261205-1io6", "Fold a finished turn's step trace into one row", false), ("261208-xvy4", "Disk: worktree build output pruned", true)],
        );
        let badge = work_badge("nightwatch", Some(&held)).unwrap();
        assert_eq!(badge.tip[0], strings::tf("bot.work.task", &[("title", "Fold a finished turn's step trace into one row"), ("id", "261205-1io6")]));
        assert_eq!(badge.tip[1], strings::tf("bot.work.task_red", &[("title", "Disk: worktree build output pruned"), ("id", "261208-xvy4")]));
        assert_eq!(badge.tip[2], strings::tf("bot.work.repo", &[("repo", "app"), ("ahead", "8")]), "the counts come after the tasks");
        assert_eq!(badge.tip.last().unwrap(), &strings::tf("bot.work.as_of", &[("time", &strings::clock("2026-12-08T09:05:00Z"))]));
    }

    #[test]
    fn a_bot_with_nothing_ahead_says_so_in_one_line_and_no_branch_to_read_shows_no_card() {
        let quiet = work(&[("app", 0, 0)], 0, None);
        let badge = work_badge("nightwatch", Some(&quiet)).expect("a repository read with nothing ahead still has a card to say so");
        assert_eq!(badge.total, 0);
        assert_eq!(badge.line, "bot/nightwatch", "the row names the branch and draws no lead");
        assert_eq!(badge.tip[0], strings::t("bot.work.no_tasks"), "the card says there is nothing ahead, in one line");
        assert_eq!(badge.tip[1], strings::tf("bot.work.repo", &[("repo", "app"), ("ahead", "0")]), "the repository counts follow");
        assert_eq!(badge.tip.last().unwrap(), &strings::tf("bot.work.as_of", &[("time", &strings::clock("2026-12-08T09:05:00Z"))]));

        assert!(work_badge("nightwatch", None).is_none(), "a server that sends no work says nothing");
        assert!(work_badge("nightwatch", Some(&work(&[], 0, None))).is_none(), "no repository could be read: no card either");
        assert!(work_badge("two words", Some(&work(&[("app", 2, 0)], 0, None))).is_none());
        assert!(work_badge("", Some(&work(&[("app", 2, 0)], 0, None))).is_none());
    }

    #[test]
    fn the_session_line_says_the_goal_the_branch_and_the_lead_when_it_is_known() {
        assert_eq!(session_line("daily: the whole fault suite green", "nightwatch", None).as_deref(), Some("daily: the whole fault suite green · bot/nightwatch"));
        assert_eq!(session_line("daily: the whole fault suite green", "nightwatch", Some(7)).as_deref(), Some("daily: the whole fault suite green · bot/nightwatch · 7 landings"));
        // A bot with no goal draws the branch alone: no leading separator, no placeholder word.
        assert_eq!(session_line("", "nightwatch", None).as_deref(), Some("bot/nightwatch"));
        assert_eq!(session_line("  ", "nightwatch", None).as_deref(), Some("bot/nightwatch"), "a blank line is no goal");
        assert_eq!(session_line("", "nightwatch", Some(2)).as_deref(), Some("bot/nightwatch · 2 landings"));
        assert!(!session_line("", "nightwatch", Some(2)).unwrap().contains('+'), "the number says what it counts, never a lead");
        assert_eq!(session_line("g", "  ", None), None, "no name, no line: a person's session has none");
        assert_eq!(session_line("", "  ", Some(2)), None, "…with or without a goal");
    }

    fn local_at(hour: u32, minute: u32, days: i64) -> (i64, String) {
        let day = (chrono::Local::now() + chrono::TimeDelta::days(days)).date_naive();
        let at = day.and_hms_opt(hour, minute, 0).expect("a clock time");
        let at = chrono::Local.from_local_datetime(&at).single().expect("a local time");
        (at.timestamp_millis(), at.to_rfc3339())
    }

    fn subscription(id: &str, kind: &str, summary: &str) -> Subscription {
        serde_json::from_value(json!({"id": id, "source": {"kind": kind}, "condition_summary": summary, "active": true})).unwrap()
    }

    #[test]
    fn a_bot_with_four_wakes_draws_a_heading_per_kind_and_one_row_each_and_a_bot_with_none_says_it_only_runs_for_a_person() {
        let (now, _) = local_at(12, 0, 0);
        let (_, last) = local_at(19, 40, -1);
        let (_, next) = local_at(3, 0, 1);
        let fired_date = chrono::DateTime::parse_from_rfc3339(&last).unwrap().with_timezone(&chrono::Local).format("%-d %b").to_string();
        let mut subs = vec![
            subscription("sub-waiting", "task", "a task stops and waits (my tasks)"),
            subscription("sub-red", "task", "a verification goes red (my tasks)"),
            subscription("sub-landed", "task", "a landing completes (my tasks)"),
        ];
        subs[0].last_fired_at = Some(last.clone());
        let mut tick = subscription("sub-tick", "time", "every 600 s");
        tick.next_due_at = Some(next.clone());
        subs.push(tick);

        let groups = wake_groups(Some(&subs), now);
        assert_eq!(groups.iter().map(|g| g.heading.as_deref()).collect::<Vec<_>>(), vec![Some(strings::t("bot.wake.group.time")), Some(strings::t("bot.wake.group.task"))], "one heading per kind, the clock before the task events");
        assert_eq!(groups[0].rows.len(), 1, "the interval is its own row under the clock");
        assert_eq!(groups[1].rows.len(), 3, "three task subscriptions, three rows: {groups:?}");
        let lines = wake_lines(Some(&subs), now);
        assert_eq!(lines.len(), 6, "two headings and one row per subscription: {lines:?}");
        assert_eq!(lines[0], strings::t("bot.wake.group.time"));
        assert!(lines[1].starts_with("every 10 minutes · next "), "the interval reads in minutes, not seconds: {}", lines[1]);
        assert!(lines[1].ends_with("03:00"), "the next due time is the reader's local 03:00: {}", lines[1]);
        assert_eq!(lines[2], strings::t("bot.wake.group.task"));
        assert!(lines[3].starts_with("a task stops and waits (my tasks) · last "), "{}", lines[3]);
        assert!(lines[3].ends_with("19:40"), "the last firing in the reader's own clock: {}", lines[3]);
        assert!(lines[3].contains(&fired_date), "an older firing keeps its date: {}", lines[3]);
        assert_eq!(lines[4], "a verification goes red (my tasks) · not fired yet", "a wake that has not fired says so");
        assert_eq!(lines[5], "a landing completes (my tasks) · not fired yet");
        assert!(!lines.iter().any(|l| l.starts_with("task ·") || l.starts_with("time ·")), "the kind is the heading, never repeated in the row: {lines:?}");

        assert_eq!(wake_lines(Some(&[]), now), vec![strings::t("bot.wake.none").to_owned()], "a bot with no wake says why it is quiet, in one line");
        assert!(wake_lines(Some(&[]), now)[0] == "this bot only runs when a person talks to it");
        assert!(wake_lines(None, now).is_empty(), "a server that could not be asked says nothing rather than guessing");
    }

    #[test]
    fn the_summary_counts_the_wakes_and_names_the_next_one_to_fire() {
        let (now, _) = local_at(12, 0, 0);
        let (_, next_day) = local_at(3, 0, 1);
        let (_, next_soon) = local_at(18, 30, 0);
        assert_eq!(wake_summary(None, now), None, "a list never read says nothing rather than guessing");
        assert_eq!(wake_summary(Some(&[]), now), None, "a bot with no wake says nothing in the fold row: there is no wake to count");
        let landed = subscription("sub-landed", "task", "a landing completes (my tasks)");
        assert_eq!(wake_summary(Some(&[landed.clone()]), now).as_deref(), Some("1 wake"), "a wake that is never due is counted, with no next time");
        let mut tick = subscription("sub-tick", "time", "every 600 s");
        tick.next_due_at = Some(next_day.clone());
        assert_eq!(wake_summary(Some(&[tick.clone()]), now).as_deref(), Some(&format!("1 wake · next {} 03:00", next_day_date(&next_day))[..]), "one wake with a next time is one wake, never one wakes");
        assert_eq!(wake_summary(Some(&[landed.clone(), tick.clone()]), now).as_deref(), Some(&format!("2 wakes · next {} 03:00", next_day_date(&next_day))[..]), "the count and the next firing, in the reader's clock");
        let mut soon = subscription("sub-soon", "time", "every 30 minutes");
        soon.next_due_at = Some(next_soon.clone());
        assert_eq!(wake_summary(Some(&[landed, tick, soon]), now).as_deref(), Some("3 wakes · next 18:30"), "the soonest due wake is the next one, whatever the list's order");
        let mut stopped = subscription("sub-old", "time", "daily at 03:00 local");
        stopped.active = false;
        stopped.next_due_at = Some(local_at(9, 0, 0).1);
        assert_eq!(wake_summary(Some(&[stopped]), now).as_deref(), Some("1 wake"), "a stopped wake promises no next time, and is still counted");
    }

    fn next_day_date(rfc3339: &str) -> String {
        chrono::DateTime::parse_from_rfc3339(rfc3339).unwrap().with_timezone(&chrono::Local).format("%-d %b").to_string()
    }

    #[test]
    fn a_wake_that_is_due_says_due_and_an_inactive_one_says_so() {
        let (now, _) = local_at(12, 0, 0);
        let (_, past) = local_at(3, 0, -1);
        let mut due = subscription("sub-tick", "time", "every 600 s");
        due.next_due_at = Some(past.clone());
        due.last_fired_at = Some(past);
        assert_eq!(wake_line(&due, now), "every 10 minutes · due now", "a wake that is due is due, never a stale time behind it");

        let mut stopped = subscription("sub-old", "time", "daily at 03:00 local");
        stopped.active = false;
        stopped.next_due_at = Some(local_at(3, 0, 1).1);
        assert_eq!(wake_line(&stopped, now), "daily at 03:00 local · not fired yet · not active", "a stopped wake never promises a next time");

        let mut fired = subscription("sub-old", "task", "a landing completes (any task)");
        fired.active = false;
        fired.last_fired_at = Some(local_at(19, 40, -1).1);
        assert!(wake_line(&fired, now).ends_with(" · not active") && wake_line(&fired, now).contains(" · last "), "{}", wake_line(&fired, now));

        let blank = subscription("sub-blank", "time", "  ");
        assert_eq!(wake_line(&blank, now), "no condition given · not fired yet");

        let mut once = subscription("sub-once", "time", "once, after 600 s");
        once.condition = json!({"mode": "once", "seconds": 600});
        assert_eq!(wake_line(&once, now), "once, after 600 s · not fired yet", "a one-shot delay keeps its own words, never every 10 minutes");
    }

    #[test]
    fn the_round_line_names_the_kind_the_condition_and_the_fires_without_a_subscription_id() {
        let once = WakeSource { kind: "task".into(), subscription: "261208-sub1".into(), condition: "landed".into(), coalesced: 1 };
        assert_eq!(round_wake_line(&once), "woken by task · landed", "a task event is named as one, without its raw subscription id");
        let three = WakeSource { coalesced: 3, ..once.clone() };
        assert_eq!(round_wake_line(&three), "woken by task · landed · 3 fires", "the count sits where the message carries it");
        let tick = WakeSource { kind: "time".into(), subscription: "261208-sub2".into(), condition: "interval".into(), coalesced: 1 };
        assert_eq!(round_wake_line(&tick), "woken by time · interval", "a tick reads differently from a task event, and names no id");
        assert!(!round_wake_line(&once).contains("261208-sub1"), "the subscription id is not shown");
    }

    #[test]
    fn a_message_wake_has_its_own_group_and_its_row_does_not_repeat_the_kind() {
        let (now, _) = local_at(12, 0, 0);
        let (_, last) = local_at(9, 15, -1);
        let mut message = subscription("sub-message", "message", "a message arrives");
        message.last_fired_at = Some(last);
        let groups = wake_groups(Some(&[message]), now);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].heading.as_deref(), Some(strings::t("bot.wake.group.message")));
        assert!(groups[0].rows[0].condition == "a message arrives" && groups[0].rows[0].when.starts_with("last "), "{:?}", groups[0].rows[0]);
        assert!(groups[0].rows[0].line().starts_with("a message arrives · last ") && groups[0].rows[0].line().ends_with("09:15"), "the heading says the kind once: {:?}", groups[0].rows[0]);
    }

    fn merge_ticket(id: &str, owner: Option<&str>, load: &[(&str, u64)]) -> Task {
        let source = format!("bot/{}", owner.unwrap_or("nightwatch"));
        Task {
            distance: load.iter().map(|(repo, ahead)| crate::model::MergeDistance { repo: (*repo).to_owned(), target: "main".into(), source: source.clone(), ahead: *ahead, behind: 0 }).collect(),
            commits: load.iter().flat_map(|(repo, ahead)| (0..*ahead).map(move |i| format!("{repo}: 70c321b ticket 261213-abc{i}: the work"))).collect(),
            ..serde_json::from_value(json!({"id": id, "project": "p", "title": format!("merge {source}"), "state": "awaiting_ruling", "workflow": "merge", "owner": owner, "worktrees": load.iter().map(|(repo, _)| json!({"repo": repo, "branch": "main", "merge_source": source, "commit": null})).collect::<Vec<_>>()})).unwrap()
        }
    }

    #[test]
    fn the_rail_title_carries_the_owner_and_an_ordinary_task_its_own_title() {
        let person = task("p", None, "running", None, "quickdev");
        assert_eq!(rail_title(&person, Some("main")), "task p", "a person's task is just its title");
        assert_eq!(rail_title_parts(&person, Some("main")), RailTitle { owner: None, text: "task p".into() });
        let mine = task("t4", Some("nightwatch"), "running", None, "quickdev");
        assert_eq!(rail_title(&mine, Some("main")), "nightwatch · task t4");
        assert_eq!(rail_title_parts(&mine, Some("main")), RailTitle { owner: Some("nightwatch".into()), text: "task t4".into() });
        let mut loaded = mine.clone();
        loaded.distance = merge_ticket("m", Some("nightwatch"), &[("app", 2)]).distance;
        assert_eq!(merge_load(&loaded), None, "an ordinary task carries no load, whatever its row holds");
    }

    #[test]
    fn a_merge_tickets_title_counts_the_commits_its_branch_holds_over_the_target_never_the_bot_s_landings() {
        let landings: Vec<Task> = (1..=25).map(|i| landed_task(&format!("t{i}"), "nightwatch")).collect();
        assert_eq!(landed(&landings, "nightwatch"), 25, "the bot has twenty-five landed tasks");
        let merge = merge_ticket("m", Some("nightwatch"), &[("app", 2)]);
        assert_eq!(rail_title(&merge, Some("main")), "nightwatch · 2 commits into main", "the ticket carries two commits: that is the number, and none of the twenty-five is in it");
        assert_eq!(rail_title_parts(&merge, Some("main")), RailTitle { owner: Some("nightwatch".into()), text: "2 commits into main".into() }, "the owner stays apart, for its colour");
        assert_eq!(rail_title(&merge_ticket("one", Some("nightwatch"), &[("app", 1)]), Some("main")), "nightwatch · 1 commit into main");
        assert_eq!(rail_title(&merge_ticket("none", Some("nightwatch"), &[("app", 0)]), Some("main")), "nightwatch · 0 commits into main", "a branch level with its target brings nothing, and says so");
        assert_eq!(rail_title(&merge_ticket("m", Some("nightwatch"), &[("app", 2)]), Some("develop")), "nightwatch · 2 commits into main", "the worktree names the target, before the project's branch");
        let mut unbranched = merge_ticket("m", Some("nightwatch"), &[("app", 2)]);
        unbranched.worktrees = vec![json!({"repo": "app", "merge_source": "bot/nightwatch"})];
        assert_eq!(rail_title(&unbranched, Some("develop")), "nightwatch · 2 commits into develop", "a worktree that names no branch leaves the target to the project");
        assert_eq!(rail_title(&unbranched, None), "nightwatch · 2 commits into main");
        assert_eq!(rail_title(&merge_ticket("m", None, &[("app", 2)]), Some("main")), "merge bot/nightwatch", "a ticket nobody owns is prefixed by nobody");
    }

    #[test]
    fn a_merge_ticket_that_carries_commits_in_two_repositories_states_both() {
        let merge = merge_ticket("m", Some("nightwatch"), &[("app", 16), ("logic", 2), ("knowledge", 0)]);
        assert_eq!(rail_title(&merge, Some("main")), "nightwatch · 18 commits into main (app 16, logic 2)", "the whole it brings, then each repository that carries commits; a level one is left out");
        assert_eq!(merge_load(&merge), Some(MergeLoad { total: 18, repos: vec![("app".into(), 16), ("logic".into(), 2)] }));
        assert_eq!(rail_title(&merge_ticket("m", Some("nightwatch"), &[("app", 1), ("knowledge", 0)]), Some("main")), "nightwatch · 1 commit into main", "one repository carrying commits is one number");
        assert_eq!(rail_title(&merge_ticket("m", Some("nightwatch"), &[("app", 0), ("logic", 0)]), Some("main")), "nightwatch · 0 commits into main");
    }

    #[test]
    fn a_merge_ticket_whose_row_carries_no_load_says_its_own_title_and_never_a_count() {
        let mut bare: Task = serde_json::from_value(json!({"id":"m","project":"p","title":"merge bot/nightwatch","workflow":"merge","owner":"nightwatch","worktrees":[{"repo":"app","branch":"main","merge_source":"bot/nightwatch","commit":null}]})).unwrap();
        assert_eq!(merge_load(&bare), None, "nothing on the row says what the branch holds");
        assert_eq!(rail_title(&bare, Some("main")), "nightwatch · merge bot/nightwatch", "a closed ticket, or an older control plane: the ticket's own title, never a number guessed from the bot's history");
        bare.commits = vec!["70c321b ticket 261213-Owq2: one".into(), "15f7405 ticket 261213-ti3X: two".into()];
        assert_eq!(rail_title(&bare, Some("main")), "nightwatch · 2 commits into main", "commits with no per-repository distance are still a count");
        assert_eq!(merge_load(&bare), Some(MergeLoad { total: 2, repos: Vec::new() }));
    }

    #[test]
    fn the_owner_line_is_never_guessed_from_the_creator() {
        let mut t = task("t", None, "running", None, "quickdev");
        t.created_by = "nightwatch".into();
        assert_eq!(owner(&t), None, "a bot's creator with no owner is not its holder");
        assert_eq!(rail_title(&t, None), "task t");
        t.owner = Some("  watcher ".into());
        assert_eq!(owner(&t), Some("watcher"), "the owner is trimmed");
    }

    #[test]
    fn the_sheet_takes_an_empty_goal_and_refuses_a_name_that_is_not_a_branch() {
        assert_eq!(name_problem(""), Some(NameProblem::Empty));
        assert_eq!(name_problem("   "), Some(NameProblem::Empty));
        assert_eq!(name_problem("host"), Some(NameProblem::Host));
        assert_eq!(name_problem("two words"), Some(NameProblem::Shape));
        assert_eq!(name_problem("a:b"), Some(NameProblem::Shape));
        assert_eq!(name_problem("-lead"), Some(NameProblem::Shape));
        assert_eq!(name_problem(".lead"), Some(NameProblem::Shape));
        assert_eq!(name_problem("trail."), Some(NameProblem::Shape));
        assert_eq!(name_problem("x.lock"), Some(NameProblem::Shape));
        assert_eq!(name_problem("a..b"), Some(NameProblem::Shape));
        assert_eq!(name_problem("nightwatch"), None);
        assert_eq!(name_problem("Heron-2"), None, "a hyphen inside is a fine branch name");
    }

    #[test]
    fn a_bots_own_hand_back_is_its_own_step_line_and_its_signature_names_it() {
        let gave = Activity { kind: "owner".into(), started_at: "2026-12-05T19:31:00Z".into(), result: Some(json!({"actor":"nightwatch","from":"nightwatch","to":null,"why":"a design decision"})), ..Default::default() };
        assert_eq!(owner_change_line(&gave).unwrap(), format!("nightwatch gave this task back, {}", strings::clock("2026-12-05T19:31:00Z")), "the bot gave it; it did not take it back");
        let took = Activity { kind: "owner".into(), started_at: "2026-12-05T19:31:00Z".into(), result: Some(json!({"actor":"host","from":"nightwatch","to":null})), ..Default::default() };
        assert!(owner_change_line(&took).unwrap().starts_with("host took this task back, "), "{}", owner_change_line(&took).unwrap());
        let mut t = task("t1", Some("nightwatch"), "closed", Some("completed"), "quickdev");
        t.approval = Some(crate::model::Approval { decision: Some("approve".into()), actor: Some("nightwatch".into()), ..Default::default() });
        assert_eq!(signed_by(&t), Some("nightwatch"));
        t.approval = Some(crate::model::Approval { decision: Some("approve".into()), actor: Some("host".into()), ..Default::default() });
        assert_eq!(signed_by(&t), None, "a person's signature is yours");
        t.approval = Some(crate::model::Approval { decision: Some("cancel".into()), actor: Some("nightwatch".into()), ..Default::default() });
        assert_eq!(signed_by(&t), None, "a cancel is not a signature");
    }

    #[test]
    fn an_owner_change_is_a_step_line_in_the_clock_of_the_person_reading_it() {
        let took = Activity { kind: "owner".into(), started_at: "2026-12-04T19:31:00Z".into(), result: Some(json!({"owner":"nightwatch","actor":"host"})), ..Default::default() };
        let line = owner_change_line(&took).unwrap();
        assert_eq!(line, format!("nightwatch took this task, {}", strings::clock("2026-12-04T19:31:00Z")), "the clock is the reader's local time");
        let back = Activity { kind: "owner".into(), started_at: "2026-12-04T19:31:00Z".into(), result: Some(json!({"owner":null,"actor":"host"})), ..Default::default() };
        assert!(owner_change_line(&back).unwrap().starts_with("host took this task back, "));
        let other = Activity { kind: "agent".into(), result: Some(json!({"owner":"nightwatch"})), ..Default::default() };
        assert_eq!(owner_change_line(&other), None, "only the owner change says so");
    }
}
