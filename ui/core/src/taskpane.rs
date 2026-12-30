//! The four panes of a task tab, as plain decisions: which one opens by the task's state,
//! and the number each tab carries. Nothing here reads a window: the view asks these
//! functions what to draw, and the reducer asks them which pane a task should open on.
//!
//! The values come from data the view already holds: the task's approval (its changed
//! files and its declared checks), the ledger's rows (`activities`) and the running round
//! (`live`). No API or control-plane change is needed for any of them, and a value is
//! never drawn when it counts zero (`0 files` is not a number a tab says).

use crate::model::{Activity, ChangeSummary, LiveChange, LiveRound, Outcome, Task, Value};
use crate::review::agent_wait;
use crate::strings;
use crate::taskactions;
use crate::review::Review;
use crate::timeline::{Decision, Step, StepState, Timeline};

// ---- the panes ---------------------------------------------------------------

/// The four parts of a task, each behind its own tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TaskPane {
    /// The task's description, the Markdown a person reads before judging it.
    Spec,
    /// The changed files and the picked file's diff.
    Changes,
    /// One row per declared verification, the failing ones first.
    Checks,
    /// The steps timeline and the rows of every step.
    Steps,
}

impl TaskPane {
    pub const ALL: [TaskPane; 4] = [TaskPane::Spec, TaskPane::Changes, TaskPane::Checks, TaskPane::Steps];

    /// Where the pane sits in the tab bar: `⌘1` is Spec, `⌘4` Steps.
    pub fn index(self) -> usize {
        match self {
            TaskPane::Spec => 0,
            TaskPane::Changes => 1,
            TaskPane::Checks => 2,
            TaskPane::Steps => 3,
        }
    }

    /// The pane a digit names (`⌘1`–`⌘4`), or none.
    pub fn from_index(n: usize) -> Option<TaskPane> {
        TaskPane::ALL.get(n).copied()
    }

    /// The string-table id of the tab's label.
    pub fn label_id(self) -> &'static str {
        match self {
            TaskPane::Spec => "task.tab.spec",
            TaskPane::Changes => "task.tab.changes",
            TaskPane::Checks => "task.tab.checks",
            TaskPane::Steps => "task.tab.steps",
        }
    }

    /// The tab's name, as the frame records it.
    pub fn label(self) -> &'static str {
        strings::t(self.label_id())
    }

    /// The tab button's stable id (a real-event test clicks it).
    pub fn tab_id(self) -> &'static str {
        match self {
            TaskPane::Spec => "task-tab-spec",
            TaskPane::Changes => "task-tab-changes",
            TaskPane::Checks => "task-tab-checks",
            TaskPane::Steps => "task-tab-steps",
        }
    }

    /// The pane root's stable id (a real-event test asks whether it is drawn).
    pub fn pane_id(self) -> &'static str {
        match self {
            TaskPane::Spec => "task-pane-spec",
            TaskPane::Changes => "task-pane-changes",
            TaskPane::Checks => "task-pane-checks",
            TaskPane::Steps => "task-pane-steps",
        }
    }
}

// ---- the state that chooses a pane ------------------------------------------

/// The states that choose a default pane. They are the rows of the default table: a task
/// that waits cleanly is not a task whose agent stopped with questions, and a closed task
/// that stopped on a red check is not one that was canceled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskPhase {
    Working,
    Queued,
    Waiting,
    WaitingQuestions,
    StoppedCheck,
    Done,
    Closed,
}

/// Which row of the default table a task is on. `reason` is what the task says stopped it
/// (the detail's reason, or the close row's) and decides whether the agent stopped with
/// questions; `task.approval.verifications` decides whether a stopped task stopped on a red
/// check.
pub fn phase(task: &Task, reason: Option<&str>) -> TaskPhase {
    match task.outcome() {
        Outcome::Working => TaskPhase::Working,
        Outcome::Queued => TaskPhase::Queued,
        Outcome::WaitingForYou => {
            if reason.is_some_and(|r| !agent_wait(r).questions.is_empty()) {
                TaskPhase::WaitingQuestions
            } else {
                TaskPhase::Waiting
            }
        }
        Outcome::Done => TaskPhase::Done,
        Outcome::Stopped => {
            if checks_red(task.approval.as_ref().map(|a| a.verifications.as_slice()).unwrap_or(&[])) {
                TaskPhase::StoppedCheck
            } else {
                TaskPhase::Closed
            }
        }
    }
}

/// The pane each state opens on: the steps while a round runs, the changes of a clean wait
/// or a finished task, the spec when the agent stopped with questions or the task was
/// closed without landing, the checks when a run stopped on a red one.
pub fn default_for(phase: TaskPhase) -> TaskPane {
    match phase {
        TaskPhase::Working => TaskPane::Steps,
        TaskPhase::Queued => TaskPane::Spec,
        TaskPhase::Waiting | TaskPhase::Done => TaskPane::Changes,
        TaskPhase::WaitingQuestions | TaskPhase::Closed => TaskPane::Spec,
        TaskPhase::StoppedCheck => TaskPane::Checks,
    }
}

/// The pane a task opens on, from the task and its own reason.
pub fn default_tab(task: &Task, reason: Option<&str>) -> TaskPane {
    default_for(phase(task, reason))
}

/// Whether any declared check's latest result is red.
fn checks_red(verifications: &[Value]) -> bool {
    taskactions::latest_results(verifications).iter().any(|v| check_failed(status(v)))
}

// ---- the values --------------------------------------------------------------

/// The colour a number is drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueTone {
    /// A word or a quiet figure.
    Muted,
    /// A count that went well.
    Ok,
    /// A count that went wrong.
    Bad,
    /// Something still going.
    Warn,
}

/// The changes tab's value: every repository's files and their lines, summed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChangesValue {
    pub files: usize,
    pub additions: u64,
    pub deletions: u64,
}

impl ChangesValue {
    /// The value over every repository in the task's changes, or none when no file changed.
    pub fn of(changes: &[ChangeSummary]) -> Option<ChangesValue> {
        let files = changes.iter().map(|c| c.files.len()).sum();
        if files == 0 {
            return None;
        }
        let additions = changes.iter().flat_map(|c| c.files.iter()).map(|f| f.additions).sum();
        let deletions = changes.iter().flat_map(|c| c.files.iter()).map(|f| f.deletions).sum();
        Some(ChangesValue { files, additions, deletions })
    }

    /// The value in pieces: the words, one dot, then the added and removed lines when they
    /// are not zero. The view paints the dot and the words muted, the additions in the ok
    /// colour and the removals in the bad one.
    pub fn parts(&self) -> Vec<(String, ValueTone)> {
        let mut parts = vec![(strings::count("n.files", self.files as u64, "file", "files"), ValueTone::Muted)];
        let mut counts: Vec<(String, ValueTone)> = Vec::new();
        if self.additions > 0 {
            counts.push((strings::tf("task.tab.add", &[("n", &self.additions.to_string())]), ValueTone::Ok));
        }
        if self.deletions > 0 {
            counts.push((strings::tf("task.tab.del", &[("n", &self.deletions.to_string())]), ValueTone::Bad));
        }
        if !counts.is_empty() {
            parts.push(("·".to_owned(), ValueTone::Muted));
            parts.extend(counts);
        }
        parts
    }

    /// The value as one line: `6 files · +128 −41`.
    pub fn words(&self) -> String {
        self.parts().into_iter().map(|(t, _)| t).collect::<Vec<_>>().join(" ")
    }
}

/// The checks tab's value: how many of the declared checks passed, and whether any is still
/// running. Each check counts once, by its latest result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChecksValue {
    pub total: u64,
    pub passed: u64,
    pub running: u64,
    pub failed: u64,
    pub not_run: u64,
    /// The first check that failed, for the tab's tooltip.
    pub first_failed: Option<String>,
    pub rounds: u64,
}

impl ChecksValue {
    /// The count over every declared check's latest result; `None` when none is declared.
    pub fn of(verifications: &[Value]) -> Option<ChecksValue> {
        let rounds = taskactions::check_rounds(verifications);
        let latest = rounds.last()?;
        if latest.rows.is_empty() {
            return None;
        }
        let mut value = ChecksValue { total: latest.rows.len() as u64, passed: 0, running: 0, failed: 0, not_run: 0, first_failed: None, rounds: rounds.len() as u64 };
        for v in &latest.rows {
            let s = status(v);
            if check_green(s) {
                value.passed += 1;
            } else if check_running(s) {
                value.running += 1;
            } else if check_not_run(s) {
                value.not_run += 1;
            } else {
                value.failed += 1;
                if value.first_failed.is_none() {
                    value.first_failed = v.get("id").and_then(Value::as_str).map(str::to_owned);
                }
            }
        }
        Some(value)
    }

    /// `2/3`, or `running 1/3` while a check is still going.
    pub fn words(&self) -> String {
        if self.running > 0 {
            strings::tf("task.tab.checks_running", &[("passed", &self.passed.to_string()), ("total", &self.total.to_string())])
        } else {
            strings::tf("task.tab.checks_value", &[("passed", &self.passed.to_string()), ("total", &self.total.to_string())])
        }
    }

    pub fn parts(&self) -> Vec<(String, ValueTone)> {
        let mut parts = vec![(self.words(), self.tone())];
        if self.rounds > 1 {
            parts.push(("·".to_owned(), ValueTone::Muted));
            parts.push((strings::count("n.rounds", self.rounds, "round", "rounds"), ValueTone::Muted));
        }
        parts
    }

    pub fn tone(&self) -> ValueTone {
        if self.running > 0 {
            ValueTone::Warn
        } else if self.failed > 0 {
            ValueTone::Bad
        } else if self.not_run > 0 {
            ValueTone::Warn
        } else {
            ValueTone::Ok
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepsValue {
    Running { step: Step, since: Option<String> },
    Stopped { step: Step, reason: Option<String> },
    Review { blocking: usize, notes: usize },
    Waiting,
    Idle,
    Done,
    Closed { reason: Option<String> },
}

impl StepsValue {
    pub fn of(task: &Task, activities: &[Activity], live: Option<&LiveRound>, review: Option<&Review>) -> Option<StepsValue> {
        let tl = Timeline::of(activities, task);
        let stopped = |step: Step| {
            let standing = tl.standing(step, activities);
            let reason = match (step, standing.name, standing.reason) {
                (Step::Checks, Some(name), _) => Some(name),
                (_, _, reason) => reason.map(|r| clipped(&r, TAB_REASON_CHARS)),
            };
            StepsValue::Stopped { step, reason }
        };
        if task.is_open() && matches!(tl.state(Step::Review), StepState::Failed | StepState::Stopped(_)) {
            return Some(stopped(Step::Review));
        }
        if let Some(step) = tl.running() {
            return Some(running_value(&tl, activities, step));
        }
        if matches!(task.outcome(), Outcome::Working) && live.is_some() {
            let step = if live.is_some_and(|l| l.kind == "review") { Step::Review } else { Step::Worked };
            return Some(running_value(&tl, activities, step));
        }
        if let Some(step) = Step::ALL.into_iter().rev().find(|s| matches!(tl.state(*s), StepState::Failed | StepState::Stopped(_))) {
            return Some(stopped(step));
        }
        if task.is_open() && tl.state(Step::Review) == StepState::Done {
            let (blocking, notes) = review.map(|r| (r.open_blocking().len(), r.tally().notes)).unwrap_or((0, 0));
            return Some(StepsValue::Review { blocking, notes });
        }
        if tl.state(Step::Approval) == StepState::Approval(Decision::Open) {
            return Some(StepsValue::Waiting);
        }
        Some(match task.outcome() {
            Outcome::Done => StepsValue::Done,
            Outcome::Stopped => StepsValue::Closed { reason: task.reason.clone().map(|r| crate::model::reason_words(&r)).filter(|r| !r.trim().is_empty()).map(|r| clipped(&r, TAB_REASON_CHARS)) },
            _ => StepsValue::Idle,
        })
    }

    pub fn words(&self) -> String {
        let step = |step: Step| strings::t(step.label());
        match self {
            StepsValue::Running { step: s, since: Some(since) } => strings::tf("task.tab.steps_running_since", &[("step", step(*s)), ("time", since)]),
            StepsValue::Running { step: s, since: None } => strings::tf("task.tab.steps_running", &[("step", step(*s))]),
            StepsValue::Stopped { step: s, reason: Some(reason) } => strings::tf("task.tab.steps_stopped_why", &[("step", step(*s)), ("reason", reason)]),
            StepsValue::Stopped { step: s, reason: None } => strings::tf("task.tab.steps_stopped", &[("step", step(*s))]),
            StepsValue::Review { blocking: 0, notes: 0 } => strings::t("task.tab.review_found_none").to_owned(),
            StepsValue::Review { blocking, notes: 0 } => strings::tf("task.tab.review_found", &[("what", &strings::tf("task.tab.review_blocking", &[("n", &blocking.to_string())]))]),
            StepsValue::Review { blocking: 0, notes } => strings::tf("task.tab.review_found", &[("what", &strings::count("task.tab.review_notes", *notes as u64, "note", "notes"))]),
            StepsValue::Review { blocking, notes } => {
                let what = format!("{} · {}", strings::tf("task.tab.review_blocking", &[("n", &blocking.to_string())]), strings::count("task.tab.review_notes", *notes as u64, "note", "notes"));
                strings::tf("task.tab.review_found", &[("what", &what)])
            }
            StepsValue::Waiting => strings::t("step.waiting_for_you").to_owned(),
            StepsValue::Idle => strings::t("task.state.idle").to_owned(),
            StepsValue::Done => strings::t("step.done").to_owned(),
            StepsValue::Closed { reason: Some(reason) } => strings::tf("task.state.stopped", &[("reason", reason)]),
            StepsValue::Closed { reason: None } => strings::t("task.state.stopped_word").to_owned(),
        }
    }

    pub fn tone(&self) -> ValueTone {
        match self {
            StepsValue::Running { .. } | StepsValue::Waiting => ValueTone::Warn,
            StepsValue::Review { blocking: 0, .. } | StepsValue::Done => ValueTone::Ok,
            StepsValue::Review { .. } | StepsValue::Stopped { .. } | StepsValue::Closed { .. } => ValueTone::Bad,
            StepsValue::Idle => ValueTone::Muted,
        }
    }
}

const TAB_REASON_CHARS: usize = 72;

fn clipped(text: &str, max: usize) -> String {
    let first = text.lines().next().unwrap_or("").trim();
    if first.chars().count() <= max {
        return first.to_owned();
    }
    let cut: String = first.chars().take(max.saturating_sub(1)).collect();
    format!("{cut}…")
}

fn running_value(tl: &Timeline, activities: &[Activity], step: Step) -> StepsValue {
    let since = tl.standing(step, activities).since;
    StepsValue::Running { step, since: (step == Step::Review).then_some(since).flatten() }
}

/// The questions tab's value: `2 questions`, or none when the agent left none.
pub fn questions(n: usize) -> Option<String> {
    (n > 0).then(|| strings::count("n.questions", n as u64, "question", "questions"))
}

pub fn merge_metrics(task: &Task) -> Option<Vec<(&'static str, String, String)>> {
    if !task.is_merge() {
        return None;
    }
    let merge = task.merge.as_ref()?;
    let mut out = vec![("commits", strings::t("task.merge.commits").to_owned(), merge.commits.to_string())];
    if merge.ready {
        out.push(("files", strings::t("task.merge.files").to_owned(), merge.files.to_string()));
    }
    out.push(("repositories", strings::t("task.merge.repositories").to_owned(), merge.repos.len().to_string()));
    Some(out)
}

pub fn changes_note(task: &Task) -> Option<String> {
    if !task.is_merge() {
        return None;
    }
    let merge = task.merge.as_ref()?;
    if merge.level {
        return Some(strings::tf("task.merge.level", &[("target", merge.target.as_str())]));
    }
    let behind: u64 = merge.repos.iter().map(|r| r.behind).sum();
    if merge.commits == 0 && behind > 0 {
        return Some(strings::tf("task.merge.behind", &[("behind", &behind.to_string()), ("target", merge.target.as_str())]));
    }
    if !merge.ready {
        return Some(strings::t("task.merge.verifying").to_owned());
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangesShown {
    Worktree,
    Candidate,
    RoundNotYet,
    CandidateEmpty,
}

pub fn worktree_changes(task: &Task) -> Vec<LiveChange> {
    match task.worktree.as_ref() {
        Some(worktrees) => worktrees
            .iter()
            .map(|w| LiveChange { repo: w.repo.clone(), files: w.files.clone(), additions: w.additions, deletions: w.deletions })
            .collect(),
        None => task.live.as_ref().map(|l| l.files.clone()).unwrap_or_default(),
    }
}

pub fn candidate_changes(task: &Task) -> &[ChangeSummary] {
    task.approval.as_ref().map(|a| a.changes.as_slice()).unwrap_or(&[])
}

pub fn changes_shown(task: &Task) -> ChangesShown {
    let has_candidate = candidate_changes(task).iter().any(|c| !c.files.is_empty());
    if task.is_merge() && task.live.is_none() {
        return if has_candidate { ChangesShown::Candidate } else { ChangesShown::CandidateEmpty };
    }
    if worktree_changes(task).iter().any(|c| !c.files.is_empty()) {
        return ChangesShown::Worktree;
    }
    if has_candidate {
        return ChangesShown::Candidate;
    }
    if task.live.is_some() || matches!(task.state.as_str(), "queued" | "pending") {
        ChangesShown::RoundNotYet
    } else {
        ChangesShown::CandidateEmpty
    }
}

pub fn candidate_moved_on(task: &Task) -> bool {
    let candidate = candidate_changes(task);
    if !candidate.iter().any(|c| !c.files.is_empty()) {
        return false;
    }
    if worktree_changes(task).iter().any(|c| !c.files.is_empty()) {
        return true;
    }
    if task.is_merge() {
        return false;
    }
    let (Some(worktrees), Some(checked)) = (task.worktree.as_ref(), task.checked_commits.as_ref()) else { return false };
    candidate.iter().filter(|c| !c.files.is_empty()).any(|c| {
        checked.get(&c.repo).is_some_and(|commit| worktrees.iter().any(|w| w.repo == c.repo && !w.head.is_empty() && &w.head != commit))
    })
}

// ---- helpers the view also uses ---------------------------------------------

/// A check's status word from the API.
pub fn status(v: &Value) -> &str {
    v.get("status").and_then(Value::as_str).unwrap_or("").trim()
}

/// A check that ended well.
pub fn check_green(status: &str) -> bool {
    matches!(status, "green" | "passed" | "done")
}

/// A check with no result yet.
pub fn check_running(status: &str) -> bool {
    status.is_empty()
}

pub fn check_not_run(status: &str) -> bool {
    status == "not-run"
}

/// A check that ended red.
pub fn check_failed(status: &str) -> bool {
    !check_green(status) && !check_running(status) && !check_not_run(status)
}

pub fn where_ran(v: &Value) -> Option<String> {
    let sandboxed = v.get("sandbox").is_some_and(|s| !s.is_null());
    match v.get("runtime").and_then(Value::as_str).unwrap_or("").trim() {
        "host" if sandboxed => Some(strings::t("task.check.ran_host_sandbox").to_owned()),
        "host" => Some(strings::t("task.check.ran_host").to_owned()),
        "container" => Some(strings::t("task.check.ran_container").to_owned()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Activity, ChangeSummary, FileChange, Task};
    use serde_json::json;

    fn task(state: &str, close: Option<&str>, verifications: Value) -> Task {
        serde_json::from_value(json!({
            "id": "t", "project": "p", "title": "t", "state": state, "close_state": close,
            "approval": {"required": true, "waiting": true, "verifications": verifications},
        }))
        .unwrap()
    }

    fn change(repo: &str, files: &[(u64, u64)]) -> ChangeSummary {
        ChangeSummary {
            repo: repo.into(),
            files: files.iter().enumerate().map(|(i, (a, d))| FileChange { path: format!("f{i}.rs"), additions: *a, deletions: *d }).collect(),
            ..Default::default()
        }
    }

    fn row(id: i64, kind: &str, status: Option<&str>, elapsed: Option<f64>) -> Activity {
        serde_json::from_value(json!({
            "id": id, "task_id": "t", "kind": kind, "started_at": "2026-12-03T10:00:00Z",
            "status": status, "elapsed_s": elapsed
        }))
        .unwrap()
    }

    #[test]
    fn the_default_pane_is_chosen_by_the_state() {
        let waiting = task("awaiting_ruling", None, json!([]));
        assert_eq!(default_tab(&waiting, None), TaskPane::Changes, "a clean wait opens on the changes");
        let questions = "run_agent ended with status \"blocked\": Stopped.\nOpen questions:\n- Which way?";
        assert_eq!(default_tab(&waiting, Some(questions)), TaskPane::Spec, "the agent stopped with questions: the spec, where the task is explained");
        assert_eq!(default_tab(&task("running", None, json!([])), None), TaskPane::Steps);
        assert_eq!(default_tab(&task("queued", None, json!([])), None), TaskPane::Spec, "a queued task has no round to step through: it opens on what it will work on");
        assert_eq!(phase(&task("queued", None, json!([])), None), TaskPhase::Queued, "…and it is its own phase, never working");
        assert_eq!(default_tab(&task("closed", Some("completed"), json!([{"id": "x", "status": "green"}])), None), TaskPane::Changes);
        assert_eq!(default_tab(&task("closed", Some("canceled"), json!([])), None), TaskPane::Spec);
        let red = task("closed", Some("failed"), json!([{"id": "no-secrets", "status": "red"}, {"id": "tests", "status": "green"}]));
        assert_eq!(default_tab(&red, None), TaskPane::Checks, "a stop on a red check opens on the checks");
        assert_eq!(TaskPane::from_index(0), Some(TaskPane::Spec));
        assert_eq!(TaskPane::from_index(3), Some(TaskPane::Steps));
        assert_eq!(TaskPane::from_index(4), None, "four tabs: the review's record lives in the Steps pane");
        assert_eq!(TaskPane::ALL.len(), 4, "four tabs, each with its own pane: {:?}", TaskPane::ALL);
    }

    #[test]
    fn the_changes_value_sums_every_repository_and_draws_no_zero_files() {
        assert_eq!(ChangesValue::of(&[]), None, "no files is no value");
        assert_eq!(ChangesValue::of(&[change("app", &[])]), None);
        let changes = vec![change("app", &[(60, 20), (51, 15), (9, 3)]), change("lib", &[(8, 3), (0, 0)])];
        let value = ChangesValue::of(&changes).unwrap();
        assert_eq!((value.files, value.additions, value.deletions), (5, 128, 41));
        assert_eq!(value.words(), "5 files · +128 −41");
        let one = ChangesValue::of(&[change("app", &[(3, 0)])]).unwrap();
        assert_eq!(one.words(), "1 file · +3", "a zero count is not drawn");
        let renamed = ChangesValue::of(&[change("app", &[(0, 0)])]).unwrap();
        assert_eq!(renamed.words(), "1 file", "a file with no counted lines still has a name");
    }

    #[test]
    fn the_checks_value_counts_the_latest_result_of_each_check() {
        let v = |id: &str, status: &str, repo: &str| json!({"id": id, "status": status, "repo": repo});
        assert_eq!(ChecksValue::of(&[]), None);
        let all = ChecksValue::of(&[v("a", "green", "x"), v("b", "green", "x"), v("c", "green", "y")]).unwrap();
        assert_eq!((all.words(), all.tone()), ("3/3".to_owned(), ValueTone::Ok));
        let red = ChecksValue::of(&[v("a", "green", "x"), v("b", "red", "y"), v("c", "green", "x")]).unwrap();
        assert_eq!((red.words(), red.tone()), ("2/3".to_owned(), ValueTone::Bad));
        assert_eq!(red.first_failed.as_deref(), Some("b"));
        let running = ChecksValue::of(&[v("a", "green", "x"), v("b", "", "y"), v("c", "", "x")]).unwrap();
        assert_eq!((running.words(), running.tone()), ("running 1/3".to_owned(), ValueTone::Warn));
        let not_run = ChecksValue::of(&[v("a", "green", "x"), v("b", "not-run", "y")]).unwrap();
        assert_eq!((not_run.words(), not_run.tone(), not_run.failed, not_run.not_run, not_run.first_failed.clone()), ("1/2".to_owned(), ValueTone::Warn, 0, 1, None));
        assert!(check_not_run("not-run") && !check_failed("not-run"), "an item this control plane does not know did not fail");
        // A rework round's result wins over the one before it for the same check.
        let again = ChecksValue::of(&[v("a", "red", "x"), v("b", "green", "x"), v("a", "green", "x")]).unwrap();
        assert_eq!((again.words(), again.tone(), again.first_failed.clone()), ("2/2".to_owned(), ValueTone::Ok, None));
        assert_eq!(again.rounds, 1, "a task of one round says nothing of rounds");
        assert_eq!(again.parts().iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), vec!["2/2"], "…and draws no round count");
    }

    #[test]
    fn a_task_of_three_rounds_counts_the_latest_rounds_seven_checks() {
        let ids = ["control-tests", "ui-events", "gateway-tests", "no-secrets", "no-comments", "frontmatter", "docs-tests"];
        let mut rows: Vec<Value> = Vec::new();
        for (round, status) in [(1, "red"), (2, "red"), (3, "green")] {
            for id in ids {
                rows.push(json!({"id": id, "repo": "sandbar", "round": round, "status": status}));
            }
        }
        let rounds = taskactions::check_rounds(&rows);
        assert_eq!(rounds.iter().map(|r| r.rows.len()).collect::<Vec<_>>(), vec![7, 7, 7], "seven rows a round: {rounds:?}");
        assert_eq!(taskactions::latest_results(&rows).len(), 7, "seven rows at the top level, and nothing of the earlier rounds");
        assert_eq!(rounds.len() - 1, 2, "two earlier rounds are folded");
        assert_eq!(taskactions::earlier_rounds_words(rounds.len() - 1), "Earlier rounds · 2");
        let value = ChecksValue::of(&rows).unwrap();
        assert_eq!((value.total, value.passed, value.failed, value.rounds), (7, 7, 0, 3), "the declared count is the latest round's seven checks");
        assert_eq!(value.parts().iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), vec!["7/7", "·", "3 rounds"], "the tab says how many rounds ran");
    }

    #[test]
    fn the_steps_value_states_where_the_run_stands_in_the_pages_vocabulary() {
        let running = task("running", None, json!([]));
        let live: LiveRound = serde_json::from_value(json!({"kind": "agent", "round": 3, "step": {"number": 14}})).unwrap();
        let rows = vec![row(1, "agent", Some("done"), Some(3.0)), row(2, "verify:tests", Some("green"), Some(2.0)), row(3, "review", Some("done"), Some(4.0)), row(4, "agent", None, None)];
        assert_eq!(StepsValue::of(&running, &rows, Some(&live), None), Some(StepsValue::Running { step: Step::Worked, since: None }));
        assert_eq!(StepsValue::of(&running, &rows, Some(&live), None).unwrap().words(), "Worked running");
        assert_eq!(StepsValue::of(&running, &rows, Some(&live), None).unwrap().tone(), ValueTone::Warn);
        assert_eq!(StepsValue::of(&running, &[], Some(&live), None), Some(StepsValue::Running { step: Step::Worked, since: None }), "a round the view carries before the rows arrived still says it runs");

        let verifying = task("verifying", None, json!([]));
        let mut review = row(2, "review", None, None);
        review.round = Some(1);
        review.started_at = "2026-12-13T16:19:45Z".into();
        let beside = vec![row(1, "agent", Some("done"), Some(1500.0)), review, row(3, "verify:control-tests", None, None)];
        let value = StepsValue::of(&verifying, &beside, None, None).expect("the tab says where the run stands");
        assert_eq!(value, StepsValue::Running { step: Step::Review, since: Some(strings::clock("2026-12-13T16:19:45Z")) }, "the review runs beside the suite, and the tab says so");
        assert_eq!(value.words(), format!("Review running since {}", strings::clock("2026-12-13T16:19:45Z")));
        assert_eq!(value.tone(), ValueTone::Warn);

        let red = task("closed", Some("failed"), json!([{"id": "no-secrets", "status": "red"}]));
        let red_rows = vec![row(1, "agent", Some("done"), Some(1500.0)), row(2, "verify:no-secrets", Some("red"), Some(0.2))];
        assert_eq!(StepsValue::of(&red, &red_rows, None, None), Some(StepsValue::Stopped { step: Step::Checks, reason: Some("no-secrets".into()) }));
        assert_eq!(StepsValue::of(&red, &red_rows, None, None).unwrap().words(), "Checks stopped: no-secrets", "the check that broke is named");

        let landed = task("closed", Some("completed"), json!([]));
        let landed_rows = vec![row(1, "agent", Some("done"), None), row(2, "verify:tests", Some("green"), None), row(3, "review", Some("done"), None), row(4, "approval", Some("approved"), None), row(5, "land", Some("green"), None), row(6, "close", Some("completed"), None)];
        assert_eq!(StepsValue::of(&landed, &landed_rows, None, None), Some(StepsValue::Done));
        assert_eq!(StepsValue::of(&landed, &landed_rows, None, None).unwrap().words(), "done");
        assert_eq!(StepsValue::of(&landed, &landed_rows, None, None).unwrap().tone(), ValueTone::Ok);
        assert_eq!(StepsValue::of(&landed, &[], None, None), Some(StepsValue::Done), "a landed task is done whatever its rows say");

        let mut canceled = task("closed", Some("canceled"), json!([]));
        canceled.reason = Some("cancelled through POST /v1/tasks/{id}/cancel".into());
        assert_eq!(StepsValue::of(&canceled, &[], None, None), Some(StepsValue::Closed { reason: Some(strings::t("task.reason_canceled").to_owned()) }));
        assert_eq!(StepsValue::of(&canceled, &[], None, None).unwrap().words(), format!("stopped: {}", strings::t("task.reason_canceled")));

        let queued = task("queued", None, json!([]));
        assert_eq!(StepsValue::of(&queued, &[], None, None), Some(StepsValue::Idle));
        assert_eq!(StepsValue::of(&queued, &[], None, None).unwrap().words(), "waiting", "a queued task waits for a slot, in the same word");
        assert_eq!(StepsValue::of(&queued, &[], None, None).unwrap().tone(), ValueTone::Muted, "nothing to do and nothing wrong: quiet");

        let mut canceled_wait = task("closed", Some("canceled"), json!([]));
        canceled_wait.reason = Some("cancelled through POST /v1/tasks/{id}/cancel".into());
        let left = vec![row(1, "agent", Some("done"), Some(3.0)), row(2, "approval", None, None)];
        assert_eq!(StepsValue::of(&canceled_wait, &left, None, None), Some(StepsValue::Closed { reason: Some(strings::t("task.reason_canceled").to_owned()) }), "a wait a cancel left behind is the task's stop, not the step's");
        assert_eq!(StepsValue::Waiting.words(), "Waiting for you", "a wait that is open is a wait for the person");

        let clean: Review = serde_json::from_value(json!({"rounds": 1, "findings": []})).unwrap();
        let rows = vec![row(1, "agent", Some("done"), Some(1500.0)), row(2, "verify:gateway-tests", Some("red"), Some(42.0)), row(3, "review", Some("done"), Some(284.0)), row(4, "approval", None, None)];
        assert_eq!(StepsValue::of(&task("awaiting_ruling", None, json!([])), &rows, None, Some(&clean)), Some(StepsValue::Stopped { step: Step::Checks, reason: Some("gateway-tests".into()) }), "a red check is said before a review that found none");
        let mut lost = row(2, "review", Some("failed"), Some(95.0));
        lost.reason = Some("heartbeat lost: no word from the reviewer for 300 s".into());
        let rows = vec![row(1, "agent", Some("done"), Some(1500.0)), lost, row(3, "verify:control-tests", None, None)];
        assert_eq!(StepsValue::of(&verifying, &rows, None, None), Some(StepsValue::Stopped { step: Step::Review, reason: Some("heartbeat lost: no word from the reviewer for 300 s".into()) }), "the review's stop is said before a check still running beside it");
    }

    #[test]
    fn the_steps_value_says_what_the_review_holds_once_it_ended() {
        use crate::review::Review;
        let waiting = task("awaiting_ruling", None, json!([]));
        let base = vec![row(1, "agent", Some("done"), Some(1500.0)), row(2, "verify:tests", Some("green"), Some(169.0))];
        let mut failed = row(3, "review", Some("failed"), Some(95.0));
        failed.reason = Some("http error 429: usage limit reached".into());
        let rows = [base.clone(), vec![failed], vec![row(4, "approval", None, None)]].concat();
        let value = StepsValue::of(&waiting, &rows, None, None).unwrap();
        assert_eq!(value, StepsValue::Stopped { step: Step::Review, reason: Some("http error 429: usage limit reached".into()) }, "a review that stopped says why, before the wait it left");
        assert_eq!(value.words(), "Review stopped: http error 429: usage limit reached");
        assert_eq!(value.tone(), ValueTone::Bad);

        let rows = [base.clone(), vec![row(3, "review", Some("done"), Some(284.0))], vec![row(4, "approval", None, None)]].concat();
        let clean: Review = serde_json::from_value(json!({"rounds": 1, "blocking_now": 0, "findings": []})).unwrap();
        let value = StepsValue::of(&waiting, &rows, None, Some(&clean)).unwrap();
        assert_eq!(value, StepsValue::Review { blocking: 0, notes: 0 });
        assert_eq!(value.words(), "Review found none");
        assert_eq!(StepsValue::of(&waiting, &rows, None, None).unwrap().words(), "Review found none", "a review with no word of its own is read as clean");

        let blocking: Review = serde_json::from_value(json!({"rounds": 2, "blocking_now": 1, "findings": [
            {"blocking": true, "title": "a", "round": 2, "rounds": [2], "status": "open"},
            {"blocking": false, "title": "c", "round": 2, "rounds": [2], "status": "open"}
        ]})).unwrap();
        let value = StepsValue::of(&waiting, &rows, None, Some(&blocking)).unwrap();
        assert_eq!(value, StepsValue::Review { blocking: 1, notes: 1 });
        assert_eq!(value.words(), "Review: 1 blocking · 1 note");
        assert_eq!(StepsValue::Review { blocking: 0, notes: 2 }.words(), "Review: 2 notes");
        assert_eq!(StepsValue::Review { blocking: 2, notes: 0 }.words(), "Review: 2 blocking");
        assert_eq!(value.tone(), ValueTone::Bad, "a blocker in the review is red on the tab; a review that found none is green");
        assert_eq!(StepsValue::Review { blocking: 0, notes: 2 }.tone(), ValueTone::Ok);
    }

    #[test]
    fn the_questions_value_is_only_drawn_when_there_are_questions() {
        assert_eq!(questions(0), None);
        assert_eq!(questions(1).as_deref(), Some("1 question"));
        assert_eq!(questions(2).as_deref(), Some("2 questions"));
    }

    fn merge_ticket(commits: u64, files: u64, ready: bool, level: bool, repos: usize) -> Task {
        serde_json::from_value(json!({
            "id": "t", "project": "p", "title": "merge bot/nightwatch", "state": "awaiting_ruling",
            "workflow": "merge",
            "worktrees": [{"repo": "app", "branch": "main", "merge_source": "bot/nightwatch"}],
            "merge": {"source": "bot/nightwatch", "target": "main", "level": level, "ready": ready, "commits": commits, "files": files, "repos": (0..repos).map(|i| json!({"repo": format!("r{i}"), "ahead": 1, "behind": 0, "level": false})).collect::<Vec<_>>()},
        }))
        .unwrap()
    }

    #[test]
    fn a_merge_ticket_s_metrics_are_its_commits_files_and_repositories_and_never_a_dash() {
        let ready = merge_ticket(18, 48, true, false, 3);
        let cells = merge_metrics(&ready).expect("a merge ticket has metrics of its own");
        assert_eq!(cells.len(), 3, "{cells:?}");
        assert_eq!(cells.iter().map(|c| (c.0, c.2.as_str())).collect::<Vec<_>>(), vec![("commits", "18"), ("files", "48"), ("repositories", "3")]);
        assert!(cells.iter().all(|c| !c.1.trim().is_empty()), "every figure has its label: {cells:?}");
        assert!(!cells.iter().any(|c| c.2.contains('—')), "a merge ticket has no model, tokens or rounds to leave a dash for");
        let unverified = merge_ticket(18, 0, false, false, 3);
        assert_eq!(merge_metrics(&unverified).map(|c| c.len()), Some(2));
        let plain = task("running", None, json!([]));
        assert_eq!(merge_metrics(&plain), None, "an ordinary task keeps its own figures");
    }

    #[test]
    fn a_check_row_says_where_it_ran_host_sandboxed_or_in_the_container() {
        let host = json!({"id": "control-tests", "repo": "sandbar", "status": "green", "runtime": "host", "sandbox": {"profile": "/runs/t/run/state/verify-control-tests-control/sandbox.sb", "permission": "workspace-write", "launcher": "/usr/bin/sandbox-exec"}});
        assert_eq!(where_ran(&host).as_deref(), Some("host · sandboxed"), "a host run names its sandbox profile");
        let container = json!({"id": "gateway-tests", "repo": "sandbar-gateway", "status": "green", "runtime": "container", "sandbox": null});
        assert_eq!(where_ran(&container).as_deref(), Some("container"), "an item that declares the container ran there");
        let bare_host = json!({"id": "tests", "status": "not-run", "runtime": "host", "sandbox": null});
        assert_eq!(where_ran(&bare_host).as_deref(), Some("host"), "a host item that could not run names the host and no sandbox");
        for row in [json!({"id": "no-secrets", "status": "green"}), json!({"id": "x", "status": "green", "runtime": "vm"}), json!({"id": "y", "status": "red", "runtime": null})] {
            assert_eq!(where_ran(&row), None, "a row that names no runtime it knows says nothing: {row}");
        }
        let rows = [host.clone(), container.clone(), json!({"id": "control-tests", "repo": "sandbar", "status": "red", "runtime": "container"})];
        let latest = taskactions::latest_results(&rows);
        assert_eq!(latest.iter().filter_map(|v| where_ran(v)).collect::<Vec<_>>(), vec!["container".to_owned(), "container".to_owned()], "each check is read by its latest row");
    }

    #[test]
    fn the_changes_pane_lists_the_worktree_in_every_phase_and_names_why_it_is_empty() {
        let file = json!({"path": "src/a.rs", "status": "modified", "additions": 3, "deletions": 1});
        let c1 = "1111111111111111111111111111111111111111";
        let c2 = "2222222222222222222222222222222222222222";
        let dirty = json!([{"repo": "app", "head": c2, "additions": 3, "deletions": 1, "files": [file.clone()]}]);
        let clean = json!([{"repo": "app", "head": c1, "additions": 0, "deletions": 0, "files": []}]);
        let moved_head = json!([{"repo": "app", "head": c2, "additions": 0, "deletions": 0, "files": []}]);
        let candidate = json!([{"repo": "app", "branch": "task/t", "base_commit": "b0", "commit": c1, "additions": 2, "deletions": 0, "files": [{"path": "src/b.rs", "additions": 2, "deletions": 0}]}]);
        let candidate_now = json!([{"repo": "app", "branch": "task/t", "base_commit": "b0", "commit": c2, "additions": 3, "deletions": 0, "files": [{"path": "src/b.rs", "additions": 2, "deletions": 0}, {"path": "src/c.rs", "additions": 1, "deletions": 0}]}]);
        let round = json!({"kind": "agent", "round": 1, "files": []});
        let changes_task = |state: &str, worktree: Value, candidate: Value, checked: Value, live: Value| -> Task {
            serde_json::from_value(json!({
                "id": "t", "project": "p", "title": "t", "state": state,
                "worktree": worktree, "live": live, "checked_commits": checked,
                "approval": {"required": true, "waiting": false, "changes": candidate, "verifications": []},
            }))
            .unwrap()
        };

        let verifying = changes_task("verifying", dirty.clone(), json!([]), Value::Null, Value::Null);
        assert_eq!(changes_shown(&verifying), ChangesShown::Worktree, "a task in verification lists its worktree's changes");
        assert_eq!(worktree_changes(&verifying)[0].files[0].path, "src/a.rs");
        assert!(!candidate_moved_on(&verifying), "no candidate, nothing to have moved on from");

        let waiting = changes_task("awaiting_ruling", clean.clone(), candidate.clone(), json!({"app": c1}), Value::Null);
        assert_eq!(changes_shown(&waiting), ChangesShown::Candidate, "a clean worktree shows the candidate the checks ran on");
        assert!(!candidate_moved_on(&waiting), "the worktree stands on the commit the checks ran on");

        let moved = changes_task("running", dirty.clone(), candidate_now.clone(), json!({"app": c1}), Value::Null);
        assert_eq!(changes_shown(&moved), ChangesShown::Worktree);
        assert!(candidate_moved_on(&moved), "the worktree holds changes the candidate does not");
        let another = changes_task("awaiting_ruling", moved_head.clone(), candidate_now.clone(), json!({"app": c1}), Value::Null);
        assert_eq!(changes_shown(&another), ChangesShown::Candidate);
        assert!(candidate_moved_on(&another), "the worktree stands on another commit than the one the checks ran on");
        let unrecorded = changes_task("awaiting_ruling", moved_head.clone(), candidate_now.clone(), Value::Null, Value::Null);
        assert!(!candidate_moved_on(&unrecorded), "no finished check recorded a commit: nothing to have moved on from");
        let running_now = changes_task("verifying", moved_head.clone(), candidate_now.clone(), json!({}), Value::Null);
        assert!(!candidate_moved_on(&running_now), "a check that is still running has recorded no commit yet");
        let ticket: Task = serde_json::from_value(json!({
            "id": "t", "project": "p", "title": "merge bot/nightwatch", "state": "verifying", "workflow": "merge",
            "worktrees": [{"repo": "app", "branch": "main", "merge_source": "bot/nightwatch"}],
            "worktree": moved_head.clone(),
            "checked_commits": {"app": c1},
            "approval": {"required": true, "waiting": false, "changes": candidate_now.clone(), "verifications": []},
        }))
        .unwrap();
        assert!(!candidate_moved_on(&ticket), "a merge ticket keeps its own rule: its checks ran on the branch it merges, not on the worktree's head");

        let quiet = changes_task("running", clean.clone(), json!([]), Value::Null, round.clone());
        assert_eq!(changes_shown(&quiet), ChangesShown::RoundNotYet, "a round that has written nothing says so");
        let nothing = changes_task("verifying", clean.clone(), json!([]), Value::Null, Value::Null);
        assert_eq!(changes_shown(&nothing), ChangesShown::CandidateEmpty, "nothing in the worktree and no candidate: the candidate is the reason");
        let queued = changes_task("queued", clean.clone(), json!([]), Value::Null, Value::Null);
        assert_eq!(changes_shown(&queued), ChangesShown::RoundNotYet, "a task whose round has not started says the round has written nothing");

        let older = changes_task("running", Value::Null, json!([]), Value::Null, json!({"kind": "agent", "round": 1, "files": [{"repo": "app", "additions": 1, "deletions": 0, "files": [file]}]}));
        assert_eq!(changes_shown(&older), ChangesShown::Worktree, "a control plane that sends no worktree reading: the open round's files are the worktree's");
        assert!(candidate_changes(&older).is_empty());

        let mut ticket: Task = serde_json::from_value(json!({
            "id": "t", "project": "p", "title": "merge bot/nightwatch", "state": "verifying", "workflow": "merge",
            "worktrees": [{"repo": "app", "branch": "main", "merge_source": "bot/nightwatch"}],
            "worktree": dirty.clone(),
            "approval": {"required": true, "waiting": false, "changes": [], "verifications": []},
        }))
        .unwrap();
        assert_eq!(changes_shown(&ticket), ChangesShown::CandidateEmpty, "a merge ticket with no round open keeps its own rule: the diff appears once the candidate is verified");
        ticket.live = Some(serde_json::from_value(json!({"kind": "agent", "round": 1, "files": []})).unwrap());
        assert_eq!(changes_shown(&ticket), ChangesShown::Worktree, "…and shows its round's worktree while a round runs");
    }

    #[test]
    fn an_empty_merge_changes_pane_says_why_instead_of_a_blank_list() {
        let level = merge_ticket(0, 0, true, true, 3);
        assert_eq!(changes_note(&level).as_deref(), Some("nothing to merge: the branch is level with main"));
        let mut behind = merge_ticket(0, 0, true, false, 1);
        if let Some(m) = behind.merge.as_mut() {
            m.repos[0].behind = 1;
        }
        assert_eq!(changes_note(&behind).as_deref(), Some("nothing to merge: the branch is 1 behind main"), "a branch behind main has nothing to merge and is not called level");
        let verifying = merge_ticket(4, 0, false, false, 2);
        let words = changes_note(&verifying).expect("a candidate still being verified says why there is no diff");
        assert!(words.contains("the diff is not ready yet"), "{words}");
        assert!(words.contains("once the candidate's verifications pass"), "and when it will be there: {words}");
        let verified = merge_ticket(4, 9, true, false, 2);
        assert_eq!(changes_note(&verified), None, "a verified candidate has files to list");
        assert_eq!(changes_note(&task("running", None, json!([]))), None);
    }

}
