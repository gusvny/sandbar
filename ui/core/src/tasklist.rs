use crate::model::{Outcome, Task};
use crate::strings;
use crate::taskactions::TaskAction;
use chrono::{DateTime, Local, TimeZone};
use std::collections::BTreeSet;

/// The tasks the agent opened from a session: the ids the session view lists when it has
/// them, else every task of the project whose `created_by` is `session:<id>` (the events
/// path: the task list is refreshed after every batch of events).
pub fn session_tasks(tasks: &[Task], session: &str, tasks_created: Option<&[String]>) -> Vec<Task> {
    match tasks_created {
        Some(ids) => ids.iter().filter_map(|id| tasks.iter().find(|t| &t.id == id).cloned()).collect(),
        None => {
            let by = format!("session:{session}");
            tasks.iter().filter(|t| t.created_by == by).cloned().collect()
        }
    }
}

/// This session's tasks that are not closed: the strip at the top of the chat lists these,
/// and only these. Closed tasks stay in the rail and the history, never in the live strip.
pub fn open_session_tasks(tasks: &[Task], session: &str, tasks_created: Option<&[String]>) -> Vec<Task> {
    session_tasks(tasks, session, tasks_created).into_iter().filter(|task| task.is_open()).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Waiting,
    Queued,
    InProgress,
    Done,
}

impl Group {
    /// The string-table id of the group's heading.
    pub fn heading(self) -> &'static str {
        match self {
            Group::Waiting => "rail.waiting",
            Group::Queued => "rail.queued",
            Group::InProgress => "rail.in_progress",
            Group::Done => "rail.done",
        }
    }

    /// A stable key for the stored set of collapsed groups.
    pub fn key(self) -> &'static str {
        match self {
            Group::Waiting => "waiting",
            Group::Queued => "queued",
            Group::InProgress => "in_progress",
            Group::Done => "done",
        }
    }

    /// Whether the group is folded when the list is first shown: only the done group.
    pub fn collapsed_by_default(self) -> bool {
        matches!(self, Group::Done)
    }

    /// Whether the group holds closed tasks (one-line rows).
    pub fn is_closed(self) -> bool {
        matches!(self, Group::Done)
    }
}

/// The local day a done row belongs to. Done is the only group that is cut by the
/// calendar: a relative age alone cannot tell "done just now" from "done yesterday at the
/// same hour", and the retries of one round pile up in one day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Day {
    Today,
    Yesterday,
    Earlier,
}

impl Day {
    /// The string-table id of the day's heading.
    pub fn heading(self) -> &'static str {
        match self {
            Day::Today => "rail.today",
            Day::Yesterday => "rail.yesterday",
            Day::Earlier => "rail.earlier",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Day::Today => "today",
            Day::Yesterday => "yesterday",
            Day::Earlier => "earlier",
        }
    }
}

/// How many folded rows `Earlier` draws before its `Show more` row.
pub const EARLIER_LIMIT: usize = 30;

/// The local day a task was last changed on, in the viewer's own calendar. An unparseable
/// time is `Earlier`, where it also sorts last.
pub fn day_of(task: &Task, now_ms: i64) -> Day {
    let Some(modified) = DateTime::parse_from_rfc3339(&task.modified_at).ok().map(|t| t.with_timezone(&Local).date_naive()) else { return Day::Earlier };
    let Some(today) = Local.timestamp_millis_opt(now_ms).single().map(|t| t.date_naive()) else { return Day::Earlier };
    if modified == today {
        Day::Today
    } else if modified == today.pred_opt().unwrap_or(today) {
        Day::Yesterday
    } else {
        Day::Earlier
    }
}

/// The done tasks cut by local day, in the fixed order, each only when it has a row. The
/// order inside a day is the list's (newest first).
pub fn done_by_day(tasks: &[Task], now_ms: i64) -> Vec<(Day, Vec<Task>)> {
    [Day::Today, Day::Yesterday, Day::Earlier]
        .into_iter()
        .filter_map(|day| {
            let list: Vec<Task> = tasks.iter().filter(|t| day_of(t, now_ms) == day).cloned().collect();
            (!list.is_empty()).then_some((day, list))
        })
        .collect()
}

/// One row of the done list: a task and, when the titles after it are the same, the count
/// and every id. `task` is the newest of the run, so opening the row opens the newest.
#[derive(Debug, Clone)]
pub struct DoneRow {
    pub task: Task,
    pub count: usize,
    /// Newest first: the first is the row's own task.
    pub ids: Vec<String>,
}

/// Fold consecutive done rows whose titles are equal into one row. The order is kept and the
/// newest id stays first: Done is where the retries of a round pile up, and they are one
/// line, not five.
pub fn fold_done(tasks: &[Task]) -> Vec<DoneRow> {
    let mut out: Vec<DoneRow> = Vec::new();
    for task in tasks {
        match out.last_mut() {
            Some(last) if last.task.title == task.title => {
                last.count += 1;
                last.ids.push(task.id.clone());
            }
            _ => out.push(DoneRow { task: task.clone(), count: 1, ids: vec![task.id.clone()] }),
        }
    }
    out
}

/// A waiting row's one coloured word, and the reason line's colour. The three shapes the
/// rail knows how to say: a round that stopped, a clean review that waits to be merged, and
/// an agent that stopped to ask a question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitKind {
    Stopped,
    Merge,
    Answer,
}

impl WaitKind {
    pub fn word(self) -> &'static str {
        match self {
            WaitKind::Stopped => "rail.wait.stopped",
            WaitKind::Merge => "rail.wait.merge",
            WaitKind::Answer => "rail.wait.answer",
        }
    }

    /// The reason line's colour as the theme names it: a stop is amber, a merge ticket is
    /// violet, a question (and a red check) is red.
    pub fn tone(self) -> WaitTone {
        match self {
            WaitKind::Stopped => WaitTone::Warn,
            WaitKind::Merge => WaitTone::Violet,
            WaitKind::Answer => WaitTone::Bad,
        }
    }
}

/// The colour family a waiting row says its reason in; the theme turns it into a colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitTone {
    Warn,
    Violet,
    Bad,
}

/// What a waiting row is waiting for, from the task's own fields and its reason: never from
/// a guess. A stopped round (`round`, `rework`) or a failure is amber; a clean review waits
/// for the merge (`approval`) and is violet; an agent's questions are red.
pub fn wait_kind(task: &Task, reason: Option<&str>) -> WaitKind {
    if let Some(reason) = reason {
        if !crate::review::agent_wait(reason).questions.is_empty() {
            return WaitKind::Answer;
        }
    }
    match task.approval.as_ref().and_then(|a| a.waiting_for.as_deref()) {
        Some("approval") => WaitKind::Merge,
        Some("round" | "rework") => WaitKind::Stopped,
        // A word this front-end does not know takes the approve, as the task view's own
        // action does, so the word and the link agree.
        Some(_) => WaitKind::Merge,
        // An older run says nothing: its wait takes the approve that lands, as the task
        // view's own action does.
        None if task.approval.as_ref().is_some_and(|a| a.waiting) => WaitKind::Merge,
        None if reason.is_some_and(|r| !r.trim().is_empty()) => WaitKind::Stopped,
        None => WaitKind::Merge,
    }
}

/// The reason line's colour for a waiting row: its kind's colour, except that a red check
/// is the bad colour whatever kind of wait it left behind.
pub fn wait_tone(task: &Task, reason: Option<&str>) -> WaitTone {
    let red = task.approval.as_ref().is_some_and(|a| {
        a.verifications.iter().any(|v| {
            let status = v.get("status").and_then(serde_json::Value::as_str).unwrap_or("");
            !status.is_empty() && !matches!(status, "green" | "passed" | "done")
        })
    });
    if red {
        WaitTone::Bad
    } else {
        wait_kind(task, reason).tone()
    }
}

/// The one action a waiting row offers as its quiet link: the same one the task view's
/// primary button dispatches. The danger actions stay in the task view.
pub fn wait_action(task: &Task) -> Option<TaskAction> {
    crate::taskactions::primary(task)
}

/// The state a row says when it has no live step: the words of the task's outcome.
pub fn state_word(task: &Task) -> &'static str {
    match task.outcome() {
        Outcome::Done => "chip.done",
        Outcome::WaitingForYou => "chip.waiting",
        Outcome::Working => "chip.working",
        Outcome::Queued => "chip.queued",
        Outcome::Stopped => "chip.stopped",
    }
}

/// The bot that owns a task: the control plane's `owner`, and nothing inferred from the
/// creator. A person's task has no owner, whatever opened it.
pub fn bot_owner(task: &Task) -> Option<&str> {
    crate::bot::owner(task)
}

/// The line under a selected row: the id, what the round is on (or the state when it is
/// not running), and how long this turn has been going.
pub fn detail_line(task: &Task, now_ms: i64) -> String {
    let what = match task.live.as_ref() {
        Some(l) => crate::live::step_words_short(&l.step),
        None => strings::t(state_word(task)).to_owned(),
    };
    match task.live.as_ref() {
        Some(l) => strings::tf("rail.detail", &[("id", &task.id), ("what", &what), ("time", &strings::duration(crate::live::step_for_s(l, task.live_at_ms, now_ms)))]),
        None => strings::tf("rail.detail_plain", &[("id", &task.id), ("what", &what)]),
    }
}

/// The groups the person has folded. Done starts folded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collapsed(pub BTreeSet<Group>);

impl Default for Collapsed {
    fn default() -> Self {
        Collapsed([Group::Done].into_iter().collect())
    }
}

impl Collapsed {
    pub fn is_collapsed(&self, g: Group) -> bool {
        self.0.contains(&g)
    }

    pub fn toggle(&mut self, g: Group) {
        if !self.0.insert(g) {
            self.0.remove(&g);
        }
    }
}

impl From<Collapsed> for BTreeSet<String> {
    fn from(c: Collapsed) -> Self {
        c.0.iter().map(|g| g.key().to_owned()).collect()
    }
}

impl From<BTreeSet<String>> for Collapsed {
    fn from(keys: BTreeSet<String>) -> Self {
        Collapsed(keys.iter().filter_map(|k| [Group::Waiting, Group::Queued, Group::InProgress, Group::Done].into_iter().find(|g| g.key() == k.as_str())).collect())
    }
}

impl std::ops::Deref for Collapsed {
    type Target = BTreeSet<Group>;
    fn deref(&self) -> &BTreeSet<Group> {
        &self.0
    }
}

pub fn group_of(task: &Task) -> Group {
    match task.outcome() {
        Outcome::WaitingForYou => Group::Waiting,
        Outcome::Queued => Group::Queued,
        Outcome::Working => Group::InProgress,
        _ => Group::Done,
    }
}

pub fn queue_place(task: &Task) -> Option<String> {
    let place = task.slot.as_ref()?.place.filter(|p| *p > 0)?;
    Some(strings::tf("rail.queue_place", &[("place", &strings::ordinal(place))]))
}

pub fn queue_holding(task: &Task) -> Option<String> {
    let slot = task.slot.as_ref()?;
    let running = slot.running?;
    let max = slot.max?;
    Some(strings::tf("rail.queue_holding", &[("running", &running.to_string()), ("max", &max.to_string())]))
}

pub fn queue_since(task: &Task) -> Option<String> {
    let since = task.slot.as_ref()?.since.as_deref().filter(|s| !s.trim().is_empty())?;
    Some(strings::tf("rail.queue_since", &[("time", &strings::clock(since))]))
}

/// When a task was last modified, as epoch ms; unparseable is 0 (sorts last).
fn modified_ms(task: &Task) -> i64 {
    DateTime::parse_from_rfc3339(&task.modified_at).map(|t| t.timestamp_millis()).unwrap_or(0)
}

/// How long a task has been going, in seconds: from `created_at` (the moment it opened), or
/// from `modified_at` when the server sends no start; none when neither parses, so the row
/// shows no time rather than a wrong one.
pub fn age_secs(task: &Task, now_ms: i64) -> Option<f64> {
    let started = DateTime::parse_from_rfc3339(&task.created_at).map(|t| t.timestamp_millis()).ok().or_else(|| DateTime::parse_from_rfc3339(&task.modified_at).map(|t| t.timestamp_millis()).ok())?;
    Some(((now_ms - started).max(0) as f64) / 1000.0)
}

/// How long a task has been going, as a running row says it: one unit (`10 s`, `26 m`,
/// `7 h`), because the row is a glance and Done's day grouping carries the calendar.
pub fn elapsed(task: &Task, now_ms: i64) -> Option<String> {
    age_secs(task, now_ms).map(strings::duration_short)
}

/// The age of the oldest task in a group, as its heading says it (`oldest 50 m`): the one
/// figure a person needs to see a stall without every row reporting numbers.
pub fn oldest_elapsed(tasks: &[Task], now_ms: i64) -> Option<String> {
    tasks.iter().filter_map(|t| age_secs(t, now_ms)).fold(None, |oldest: Option<f64>, secs| Some(oldest.map_or(secs, |o| o.max(secs)))).map(strings::duration_short)
}

/// How many files a task has changed, from its change summaries; 0 when none are known.
pub fn changed_files(task: &Task) -> usize {
    task.approval.as_ref().map(|a| a.changes.iter().map(|c| c.files.len()).sum()).unwrap_or(0)
}

pub fn groups(tasks: &[Task]) -> Vec<(Group, Vec<Task>)> {
    let mut by: Vec<(Group, Vec<Task>)> = [Group::Waiting, Group::Queued, Group::InProgress, Group::Done].into_iter().map(|g| (g, Vec::new())).collect();
    for t in tasks {
        let g = group_of(t);
        if let Some((_, list)) = by.iter_mut().find(|(gg, _)| *gg == g) {
            list.push(t.clone());
        }
    }
    by.into_iter()
        .filter_map(|(g, mut list)| {
            if list.is_empty() {
                return None;
            }
            match g {
                Group::Queued => list.sort_by_key(|t| (t.slot.as_ref().and_then(|s| s.place).filter(|p| *p > 0).unwrap_or(i64::MAX), t.id.clone())),
                _ => list.sort_by(|a, b| modified_ms(b).cmp(&modified_ms(a)).then_with(|| a.id.cmp(&b.id))),
            }
            Some((g, list))
        })
        .collect()
}

/// The ids on screen in order: a folded group shows its heading only.
pub fn visible_ids(groups: &[(Group, Vec<Task>)], collapsed: &Collapsed) -> Vec<String> {
    groups.iter().filter(|(g, _)| !collapsed.is_collapsed(*g)).flat_map(|(_, ts)| ts.iter().map(|t| t.id.clone())).collect()
}

/// The selection after one step up (-1) or down (+1): it wraps around the visible rows. With
/// no selection, down takes the first row and up the last.
pub fn moved_selection(visible: &[String], current: Option<&str>, step: i32) -> Option<String> {
    if visible.is_empty() {
        return None;
    }
    let n = visible.len() as i32;
    let i = match current.and_then(|c| visible.iter().position(|id| id == c)) {
        Some(i) => (i as i32 + step).rem_euclid(n),
        None if step < 0 => n - 1,
        None => 0,
    };
    Some(visible[i as usize].clone())
}

/// The time since a moment, as the row says it: "just now", "3 min ago", "2 h ago",
/// "5 d ago", and a date beyond that. It goes by the clock, not the calendar: a task closed
/// at 23:50 and read at 00:05 says "15 min ago". A moment in the future says "just now".
pub fn relative_time(iso: &str, now_ms: i64) -> String {
    let Ok(t) = DateTime::parse_from_rfc3339(iso) else { return iso.chars().take(10).collect() };
    let age_s = (now_ms - t.timestamp_millis()).div_euclid(1000);
    let n = |v: i64| v.to_string();
    if age_s < 60 {
        strings::t("time.just_now").to_owned()
    } else if age_s < 3600 {
        strings::tf("time.min_ago", &[("n", &n(age_s / 60))])
    } else if age_s < 86_400 {
        strings::tf("time.h_ago", &[("n", &n(age_s / 3600))])
    } else if age_s < 7 * 86_400 {
        strings::tf("time.d_ago", &[("n", &n(age_s / 86_400))])
    } else {
        strings::day(iso)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Local, TimeZone};

    #[test]
    fn session_tasks_come_from_the_session_field_or_the_created_by() {
        let t = |id: &str, by: &str| Task { id: id.into(), created_by: by.into(), ..Default::default() };
        let tasks = vec![t("a", "session:s1"), t("b", "host"), t("c", "session:s2"), t("d", "session:s1")];
        assert_eq!(session_tasks(&tasks, "s1", None).iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), vec!["a", "d"]);
        assert_eq!(session_tasks(&tasks, "s9", None).len(), 0);
        let ids = vec!["d".to_owned(), "zzz".to_owned(), "b".to_owned()];
        assert_eq!(session_tasks(&tasks, "s1", Some(&ids)).iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), vec!["d", "b"], "the field wins, unknown ids are skipped");
    }

    #[test]
    fn the_strip_takes_this_sessions_unclosed_tasks_only() {
        let tasks = vec![
            task("w", "awaiting_ruling", None, "2026-01-01T00:00:00Z"),
            task("run", "running", None, "2026-01-01T00:00:00Z"),
            task("done", "closed", Some("completed"), "2026-01-01T00:00:00Z"),
            task("stop", "closed", Some("failed"), "2026-01-01T00:00:00Z"),
            task("other", "running", None, "2026-01-01T00:00:00Z"),
        ];
        let ids = vec!["w".to_owned(), "run".to_owned(), "done".to_owned(), "stop".to_owned()];
        let open = open_session_tasks(&tasks, "s1", Some(&ids));
        assert_eq!(open.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), vec!["w", "run"], "a closed task, completed or stopped, stays out of the live strip");
        assert_eq!(open_session_tasks(&tasks, "s1", Some(&[])).len(), 0, "no tasks, no strip");
    }

    fn task(id: &str, state: &str, close: Option<&str>, modified: &str) -> Task {
        serde_json::from_value(serde_json::json!({
            "id": id, "project": "p", "title": id, "state": state, "close_state": close,
            "modified_at": modified, "created_at": modified,
        }))
        .unwrap()
    }

    fn queued(id: &str, place: i64, modified: &str) -> Task {
        serde_json::from_value(serde_json::json!({
            "id": id, "project": "p", "title": id, "state": "queued", "owner": "nightwatch",
            "modified_at": modified, "created_at": modified,
            "slot": {"waiting": true, "running": 3, "max": 3, "place": place, "since": "2026-11-30T09:00:00Z", "reason": "queued"},
        }))
        .unwrap()
    }

    /// A local moment on a fixed wall clock.
    fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> i64 {
        Local.with_ymd_and_hms(y, m, d, h, min, 0).unwrap().timestamp_millis()
    }

    fn iso(y: i32, m: u32, d: u32, h: u32, min: u32) -> String {
        Local.with_ymd_and_hms(y, m, d, h, min, 0).unwrap().to_rfc3339()
    }

    #[test]
    fn groups_follow_the_state_in_four_fixed_groups() {
        let ts = vec![
            task("run", "running", None, &iso(2026, 11, 29, 23, 50)),
            task("wait", "awaiting_ruling", None, &iso(2026, 11, 29, 23, 50)),
            queued("q", 1, &iso(2026, 11, 29, 23, 50)),
            task("late", "closed", Some("completed"), &iso(2026, 11, 29, 23, 50)),
            task("early", "closed", Some("canceled"), &iso(2026, 11, 29, 10, 0)),
            task("noon", "closed", Some("completed"), &iso(2026, 11, 30, 0, 1)),
        ];
        let g = groups(&ts);
        assert_eq!(g.iter().map(|(g, _)| *g).collect::<Vec<_>>(), vec![Group::Waiting, Group::Queued, Group::InProgress, Group::Done], "four fixed groups in a fixed order, each only when it has tasks");
        assert_eq!(g[0].1[0].id, "wait");
        assert_eq!(g[1].1[0].id, "q");
        assert_eq!(g[2].1[0].id, "run");
        assert_eq!(g[3].1.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), vec!["noon", "late", "early"], "done is one group, newest first, whether it closed today or earlier");
        assert_eq!(group_of(&task("x", "closed", Some("completed"), "not a date")), Group::Done);
        assert_eq!(groups(&[]).len(), 0, "no tasks, no groups");
    }

    #[test]
    fn the_queue_is_ordered_by_place_and_says_its_place_and_what_holds_it() {
        let ts = vec![
            queued("third", 3, &iso(2026, 11, 30, 11, 0)),
            queued("first", 1, &iso(2026, 11, 30, 9, 0)),
            queued("second", 2, &iso(2026, 11, 30, 10, 0)),
            task("run", "running", None, &iso(2026, 11, 30, 8, 0)),
        ];
        let g = groups(&ts);
        assert_eq!(g[0].0, Group::Queued);
        assert_eq!(g[0].1.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), vec!["first", "second", "third"], "the oldest is first by its place, not by its age: {:?}", g[0].1.iter().map(|t| t.id.as_str()).collect::<Vec<_>>());
        assert_eq!(g[1].0, Group::InProgress);

        let first = &g[0].1[0];
        assert_eq!(first.outcome(), Outcome::Queued, "a queued task is its own outcome, never working");
        assert!(!first.is_running(), "…and it is not running");
        assert_eq!(state_word(first), "chip.queued");
        assert_eq!(strings::t(state_word(first)), "Queued");
        assert_eq!(queue_place(first).as_deref(), Some("1st in line"));
        assert_eq!(queue_place(&g[0].1[1]).as_deref(), Some("2nd in line"));
        assert_eq!(queue_place(&g[0].1[2]).as_deref(), Some("3rd in line"));
        assert_eq!(queue_holding(first).as_deref(), Some("3 running, at most 3"));
        assert!(queue_since(first).as_deref().is_some_and(|s| s.ends_with(strings::clock("2026-11-30T09:00:00Z").as_str())), "the row says since when: {:?}", queue_since(first));

        let bare = task("bare", "queued", None, &iso(2026, 11, 30, 9, 0));
        assert_eq!((queue_place(&bare), queue_holding(&bare), queue_since(&bare)), (None, None, None));
    }

    #[test]
    fn a_queued_task_never_counts_as_the_projects_activity() {
        let ts = vec![task("run", "running", None, ""), queued("q", 1, "")];
        assert_eq!(group_of(&ts[1]), Group::Queued);
        assert!(detail_line(&ts[1], 0).ends_with("Queued"), "the quiet line under the row says the queue, not running: {}", detail_line(&ts[1], 0));
        assert!(detail_line(&ts[0], 0).ends_with("Working"));
    }

    #[test]
    fn newest_first_within_a_group_and_a_stable_tie() {
        let ts = vec![
            task("old", "running", None, &iso(2026, 11, 30, 9, 0)),
            task("new", "running", None, &iso(2026, 11, 30, 11, 0)),
            task("tie-b", "running", None, &iso(2026, 11, 30, 11, 0)),
            task("tie-a", "running", None, &iso(2026, 11, 30, 11, 0)),
            task("nodate", "running", None, ""),
        ];
        let g = groups(&ts);
        let ids: Vec<&str> = g[0].1.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, vec!["new", "tie-a", "tie-b", "old", "nodate"]);
    }

    #[test]
    fn relative_time_by_age_not_calendar() {
        let now = at(2026, 11, 30, 0, 5);
        assert_eq!(relative_time(&iso(2026, 11, 30, 0, 5), now), "just now");
        assert_eq!(relative_time(&iso(2026, 11, 29, 23, 50), now), "15 min ago", "across midnight the age still counts");
        assert_eq!(relative_time(&iso(2026, 11, 29, 10, 0), now), "14 h ago");
        assert_eq!(relative_time(&iso(2026, 11, 24, 0, 0), now), "6 d ago");
        assert_eq!(relative_time(&iso(2026, 11, 1, 0, 0), now), "1 Nov");
        assert_eq!(relative_time(&iso(2026, 12, 1, 0, 0), now), "just now", "a clock ahead of ours");
        assert_eq!(relative_time("garbage", now), "garbage");
    }

    #[test]
    fn the_selection_walks_the_visible_rows_and_wraps() {
        let v = vec!["a".to_owned(), "b".to_owned(), "c".to_owned()];
        assert_eq!(moved_selection(&v, None, 1).as_deref(), Some("a"));
        assert_eq!(moved_selection(&v, None, -1).as_deref(), Some("c"));
        assert_eq!(moved_selection(&v, Some("a"), -1).as_deref(), Some("c"));
        assert_eq!(moved_selection(&v, Some("c"), 1).as_deref(), Some("a"));
        assert_eq!(moved_selection(&v, Some("gone"), 1).as_deref(), Some("a"), "a selection that was folded away restarts");
        assert_eq!(moved_selection(&[], Some("a"), 1), None);
    }

    #[test]
    fn folded_groups_hide_their_rows_and_only_done_starts_folded() {
        let ts = vec![task("run", "running", None, &iso(2026, 11, 30, 11, 0)), task("done", "closed", Some("completed"), &iso(2026, 11, 30, 11, 0)), task("old", "closed", Some("completed"), &iso(2026, 11, 1, 11, 0))];
        let g = groups(&ts);
        let mut c = Collapsed::default();
        assert!(c.is_collapsed(Group::Done) && !c.is_collapsed(Group::Waiting) && !c.is_collapsed(Group::InProgress), "only the done group starts folded");
        assert_eq!(visible_ids(&g, &c), vec!["run"]);
        c.toggle(Group::Done);
        assert_eq!(visible_ids(&g, &c), vec!["run", "done", "old"]);
        assert!(!c.is_collapsed(Group::Done));
        let stored: BTreeSet<String> = c.clone().into();
        assert!(stored.is_empty());
        let back = Collapsed::from(["done".to_owned()].into_iter().collect::<std::collections::BTreeSet<String>>());
        assert_eq!(back, Collapsed::default());
    }

    #[test]
    fn a_running_row_says_how_long_it_has_been_going() {
        let now = at(2026, 11, 30, 12, 0);
        let mut t = task("run", "running", None, &iso(2026, 11, 30, 9, 0));
        assert_eq!(elapsed(&t, now).as_deref(), Some("3 h"), "one unit, as the mock says: 3 h, never 3 h 0 m");
        t.created_at = String::new();
        assert_eq!(elapsed(&t, now).as_deref(), Some("3 h"), "without a start the last change stands in");
        t.created_at = "garbage".into();
        t.modified_at = "garbage".into();
        assert_eq!(elapsed(&t, now), None, "an unknown start shows no time");
    }

    #[test]
    fn a_rail_age_is_one_unit_on_the_approved_scale() {
        let now = at(2026, 11, 30, 12, 0);
        let ten = Local.with_ymd_and_hms(2026, 11, 30, 11, 59, 50).unwrap().to_rfc3339();
        assert_eq!(elapsed(&task("a", "running", None, &ten), now).as_deref(), Some("10 s"));
        assert_eq!(elapsed(&task("b", "running", None, &iso(2026, 11, 30, 11, 34)), now).as_deref(), Some("26 m"));
        assert_eq!(elapsed(&task("c", "running", None, &iso(2026, 11, 30, 5, 0)), now).as_deref(), Some("7 h"));
    }

    #[test]
    fn changed_files_come_from_the_change_summaries() {
        let t: Task = serde_json::from_value(serde_json::json!({
            "id": "t", "title": "t", "state": "awaiting_ruling",
            "approval": {"waiting": true, "changes": [{"repo": "a", "files": [{"path": "x"}, {"path": "y"}]}, {"repo": "b", "files": [{"path": "z"}]}]}
        }))
        .unwrap();
        assert_eq!(changed_files(&t), 3);
        assert_eq!(changed_files(&task("x", "running", None, "")), 0);
    }

    #[test]
    fn done_is_cut_by_local_day_across_midnight_and_a_month_boundary() {
        // Just after midnight on the first of the month: yesterday is the last day of the
        // month before, and the day before that is "Earlier".
        let now = at(2026, 12, 1, 0, 5);
        let ts = vec![
            task("today", "closed", Some("completed"), &iso(2026, 12, 1, 0, 2)),
            task("yesterday", "closed", Some("completed"), &iso(2026, 11, 30, 23, 55)),
            task("earlier", "closed", Some("completed"), &iso(2026, 11, 1, 12, 0)),
        ];
        let cut = done_by_day(&ts, now);
        let days: Vec<(Day, Vec<&str>)> = cut.iter().map(|(d, list)| (*d, list.iter().map(|t| t.id.as_str()).collect())).collect();
        assert_eq!(days, vec![(Day::Today, vec!["today"]), (Day::Yesterday, vec!["yesterday"]), (Day::Earlier, vec!["earlier"])], "the calendar, not a count of hours");

        // Late on the last evening of the month: the same moments fall on different days.
        let late = at(2026, 11, 30, 23, 59);
        assert_eq!(day_of(&task("x", "closed", Some("completed"), &iso(2026, 11, 30, 0, 1)), late), Day::Today);
        assert_eq!(day_of(&task("y", "closed", Some("completed"), &iso(2026, 11, 29, 23, 59)), late), Day::Yesterday);
        // A day with nothing is not drawn.
        assert_eq!(done_by_day(&ts[0..1], now).iter().map(|(d, _)| *d).collect::<Vec<_>>(), vec![Day::Today]);
        assert_eq!(day_of(&task("z", "closed", Some("completed"), "garbage"), now), Day::Earlier);
    }

    #[test]
    fn consecutive_done_rows_with_one_title_fold_and_keep_the_newest_id_first() {
        let t = |id: &str, title: &str, modified: &str| {
            let mut task = task(id, "closed", Some("completed"), modified);
            task.title = title.into();
            task
        };
        let ts = vec![
            t("retry-b", "Rounds interrupted", &iso(2026, 11, 30, 12, 0)),
            t("retry-a", "Rounds interrupted", &iso(2026, 11, 30, 11, 0)),
            t("other", "Other", &iso(2026, 11, 30, 10, 0)),
            t("retry-c", "Rounds interrupted", &iso(2026, 11, 30, 9, 0)),
        ];
        let rows = fold_done(&ts);
        assert_eq!(rows.iter().map(|r| (r.task.id.as_str(), r.count)).collect::<Vec<_>>(), vec![("retry-b", 2), ("other", 1), ("retry-c", 1)], "order kept, only consecutive equals fold");
        assert_eq!(rows[0].ids, vec!["retry-b".to_owned(), "retry-a".to_owned()], "the newest id is first; the row opens it");
        assert_eq!(rows[0].task.id, "retry-b");
    }

    #[test]
    fn the_oldest_figure_is_the_largest_age() {
        let now = at(2026, 11, 30, 12, 0);
        let ts = vec![
            task("a", "running", None, &iso(2026, 11, 30, 11, 58)),
            task("b", "running", None, &iso(2026, 11, 30, 11, 20)),
            task("c", "running", None, &iso(2026, 11, 30, 11, 50)),
        ];
        assert_eq!(oldest_elapsed(&ts, now).as_deref(), Some("40 m"), "the biggest age, said once for the group, in one unit");
        assert_eq!(oldest_elapsed(&[], now), None);
        let mut unknown = task("x", "running", None, "");
        unknown.created_at = "garbage".into();
        assert_eq!(oldest_elapsed(&[unknown], now), None, "a row with no time does not invent one");
    }

    fn waiting(waiting_for: &str, reason: Option<&str>) -> Task {
        let mut t: Task = serde_json::from_value(serde_json::json!({
            "id": "t", "title": "t", "state": "awaiting_ruling",
            "approval": {"required": true, "waiting": true, "waiting_for": waiting_for},
        }))
        .unwrap();
        t.reason = reason.map(str::to_owned);
        t
    }

    #[test]
    fn every_waiting_shape_says_its_word_and_the_right_colour() {
        let stopped = waiting("round", Some("stalled for 300 s: no model call or tool result"));
        assert_eq!(wait_kind(&stopped, stopped.reason.as_deref()), WaitKind::Stopped);
        assert_eq!(strings::t(WaitKind::Stopped.word()), "stopped");
        assert_eq!(WaitKind::Stopped.tone(), WaitTone::Warn);
        assert_eq!(wait_action(&stopped), Some(TaskAction::Continue));

        let merge = waiting("approval", None);
        assert_eq!(wait_kind(&merge, None), WaitKind::Merge);
        assert_eq!(strings::t(WaitKind::Merge.word()), "merge");
        assert_eq!(WaitKind::Merge.tone(), WaitTone::Violet);
        assert_eq!(wait_action(&merge), Some(TaskAction::Approve));

        let answer = waiting("round", Some("run_agent ended with status \"blocked\": Stopped.\nOpen questions:\n- Which way?"));
        assert_eq!(wait_kind(&answer, answer.reason.as_deref()), WaitKind::Answer);
        assert_eq!(strings::t(WaitKind::Answer.word()), "answer");
        assert_eq!(WaitKind::Answer.tone(), WaitTone::Bad);

        // A rework limit continues, so it reads as a stop, not a merge.
        assert_eq!(wait_kind(&waiting("rework", None), None), WaitKind::Stopped);
        // An older run says nothing: its wait takes the approve, and the row says merge.
        let older: Task = serde_json::from_value(serde_json::json!({"id":"t","state":"awaiting_ruling","approval":{"waiting":true}})).unwrap();
        assert_eq!(wait_kind(&older, None), WaitKind::Merge);

        // A red check is the bad colour whatever kind of wait it left behind.
        let mut red = waiting("round", None);
        red.approval.as_mut().unwrap().verifications = vec![serde_json::json!({"id": "control-tests", "status": "red"})];
        assert_eq!(wait_kind(&red, None), WaitKind::Stopped);
        assert_eq!(wait_tone(&red, None), WaitTone::Bad);
        assert_eq!(wait_tone(&stopped, None), WaitTone::Warn);
    }

    /// 261205-aJ0x: the rail's link and colour are read from the row the list carries, never
    /// from a second request. A `GET /v1/tasks` row now carries `approval` (whether it waits,
    /// what for, and its checks), so an action taken from that row alone is the task view's
    /// own action — and it stays put when the list is the only thing that arrived.
    #[test]
    fn a_listed_row_says_its_action_and_colour_from_its_own_approval() {
        let row = |fields: serde_json::Value| -> Task { serde_json::from_value(fields).unwrap() };
        // A clean review, as the list payload has it: the approve that lands is the link.
        let clean = row(serde_json::json!({
            "id": "t", "project": "p", "title": "t", "state": "awaiting_ruling",
            "approval": {"required": true, "waiting": true, "waiting_for": "approval", "changes": []},
        }));
        assert_eq!(wait_action(&clean), Some(TaskAction::Approve));
        assert_eq!(wait_kind(&clean, None), WaitKind::Merge, "and the row says it is a merge waiting");
        assert_eq!(wait_tone(&clean, None), WaitTone::Violet);

        // A round that stopped, as the list payload has it: continue, never an approve.
        let stopped = row(serde_json::json!({
            "id": "t", "project": "p", "title": "t", "state": "awaiting_ruling",
            "approval": {"required": true, "waiting": true, "waiting_for": "round", "changes": []},
        }));
        assert_eq!(wait_action(&stopped), Some(TaskAction::Continue));
        assert_eq!(wait_kind(&stopped, None), WaitKind::Stopped);

        // A red check on the list row: the bad colour, whatever wait it left behind.
        let red = row(serde_json::json!({
            "id": "t", "project": "p", "title": "t", "state": "awaiting_ruling",
            "approval": {"required": true, "waiting": true, "waiting_for": "approval",
                          "changes": [], "verifications": [{"id": "control-tests", "repo": "sandbar", "status": "red"}]},
        }));
        assert_eq!(wait_action(&red), Some(TaskAction::Approve));
        assert_eq!(wait_tone(&red, None), WaitTone::Bad, "the row's own checks colour it, with no detail loaded");

        // A running task whose approval says it does not wait: no approve, whatever else the
        // row says. The list's `approval.waiting` is the fact, not the state's word alone.
        let running = row(serde_json::json!({
            "id": "t", "project": "p", "title": "t", "state": "running",
            "approval": {"required": true, "waiting": false, "changes": [], "verifications": []},
        }));
        assert_eq!(wait_action(&running), None);
        assert_eq!(crate::taskactions::actions(&running), vec![TaskAction::Cancel]);
    }

    #[test]
    fn a_queued_task_is_offered_the_front_of_the_line_only_while_something_is_ahead_of_it() {
        let actions = crate::taskactions::actions;
        assert_eq!(actions(&queued("t", 2, "2026-12-22T20:14:00Z")), vec![TaskAction::Front, TaskAction::Cancel], "a task behind another moves to the front or is canceled");
        assert_eq!(actions(&queued("t", 1, "2026-12-22T20:14:00Z")), vec![TaskAction::Cancel], "the head of the line has nothing to pass");
        let mut merge_wait = queued("t", 0, "2026-12-22T20:14:00Z");
        merge_wait.slot.as_mut().unwrap().place = None;
        assert_eq!(actions(&merge_wait), vec![TaskAction::Cancel], "a wait with no place (a merge ticket's) is no line");
        let mut closed = queued("t", 2, "2026-12-22T20:14:00Z");
        closed.close_state = Some("completed".into());
        assert_eq!(actions(&closed), vec![TaskAction::Reopen], "a closed task is in no queue");
        let mut moved = queued("t", 1, "2026-12-22T20:14:00Z");
        moved.slot.as_mut().unwrap().fronted = Some(crate::model::Fronted { by: "host".into(), at: Some("2026-12-22T20:20:00Z".into()), from: Some(3) });
        assert_eq!(moved.slot.as_ref().unwrap().fronted.as_ref().unwrap().by, "host", "the task view says who moved it");
    }

    #[test]
    fn only_the_owner_names_a_bot_and_never_the_creator() {
        let by = |owner: Option<&str>, created_by: &str| {
            let mut t = task("t", "running", None, "");
            t.owner = owner.map(str::to_owned);
            t.created_by = created_by.into();
            bot_owner(&t).map(str::to_owned)
        };
        assert_eq!(by(Some("nightwatch"), "host"), Some("nightwatch".to_owned()), "the owner is the bot");
        assert_eq!(by(None, "nightwatch"), None, "a bare creator is not ownership");
        assert_eq!(by(None, "host"), None, "a person's task is not prefixed");
        assert_eq!(by(None, "session:s-1"), None, "a session's task is not a bot's");
        assert_eq!(by(Some("  "), "host"), None);
    }

    #[test]
    fn the_detail_line_names_the_id_the_step_and_this_turn() {
        let mut t: Task = serde_json::from_value(serde_json::json!({
            "id": "261204-TBbE", "title": "t", "state": "running",
            "live": {"kind": "agent", "round": 1, "elapsed_s": 10.0, "step": {"number": 3, "phase": "tool", "for_s": 4.0, "tool": {"name": "bash", "command": "cargo test"}}}
        }))
        .unwrap();
        t.live_at_ms = 1_000;
        assert_eq!(detail_line(&t, 1_000), "261204-TBbE · running cargo test · this turn 4 s");
        t.live = None;
        assert_eq!(detail_line(&t, 1_000), "261204-TBbE · Working", "no round: the state word, no invented time");
    }
}
