//! The Steps of a task: how each step stands, read from that step's own latest row.
//!
//! The task screen's fold carries a small timeline (Worked → Checks → Review → Approval →
//! Land → History) and, opened, one line per step. Both say the same of a step, and both
//! read it from the step's own rows in the task's ledger (`GET /v1/tasks/{id}/activities`)
//! alone: the step's latest row, for the round the run is on. Nothing is inferred from
//! another step — not the review's round count against the agent's (261203-lqdj showed the
//! Review step "in progress" while the third agent round ran), not an approval row that is
//! merely not an error (the same task showed Approval green although its row was a
//! `continue`).
//!
//! How a row reads:
//! - ended well (`done`, a check's `green`, a rebase's `rebased`, a history note's `done`…):
//!   green.
//! - `failed`, `error`, `red`, `conflict`: red.
//! - `budget`, a stall, a round `blocked` on questions for a person: amber, the word saying
//!   which.
//! - a row of an earlier round (one that ends before the current round began, in a step each
//!   round repeats): the step has no row for this round yet — grey, `waiting for round N`,
//!   never `in progress`. No row at all reads the same. A failure or a stop is not hidden by
//!   the round that follows it: it stays until the step runs again.
//!
//! The approval step is read by its decision: `approved` is green, `continued` is neutral and
//! names the round it started, `rejected` is red, a wait a closed task left open is amber
//! (`Stopped`), an open wait is amber (`Waiting for you`). A continue is never green and
//! never says approved.
//!
//! The control plane's live view carries a timeline of its own (`live.timeline`); the fold
//! does not read it: it cannot say a continue from an approve, and its "current" was placed
//! by rules of its own. The rows are the ledger; the words are made here.

use crate::model::{Activity, Task};
use crate::strings;
use serde_json::Value;

/// The steps of the run, in the order the timeline names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Worked,
    Checks,
    Review,
    Approval,
    Land,
    History,
}

impl Step {
    pub const ALL: [Step; 6] = [Step::Worked, Step::Checks, Step::Review, Step::Approval, Step::Land, Step::History];

    /// The id the control plane's live view names the stage by.
    pub fn id(self) -> &'static str {
        match self {
            Step::Worked => "worked",
            Step::Checks => "checks",
            Step::Review => "review",
            Step::Approval => "approval",
            Step::Land => "land",
            Step::History => "history",
        }
    }

    /// The string-table id of the stage's name on the fold's row.
    pub fn label(self) -> &'static str {
        crate::live::stage_label(self.id())
    }

    /// The step an activity row belongs to, when it is one of the six.
    pub fn of_row(row: &Activity) -> Option<Step> {
        match row.step() {
            "agent" => Some(Step::Worked),
            "verify" => Some(Step::Checks),
            "review" => Some(Step::Review),
            "approval" => Some(Step::Approval),
            "land" => Some(Step::Land),
            "close" => Some(Step::History),
            _ => None,
        }
    }
}

/// How a step stands, from its own latest row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepState {
    /// Ended well: green.
    Done,
    Running,
    /// Its row ended in failure: red.
    Failed,
    /// The run stopped at it for a person: amber, and why.
    Stopped(Stop),
    /// Its row says it was skipped (a landing with nothing to land): neutral.
    Skipped,
    /// No row for the current round yet: grey.
    Waiting,
    /// The approval step, by the decision its latest row carries.
    Approval(Decision),
}

/// Why a step stopped for a person.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// The round's cost ceiling (`budget`).
    Budget,
    /// No model call or tool result for the stall time.
    Stalled,
    /// The agent blocked on questions for a person.
    Questions,
    /// Any other stop (a person stopped the round, a crash or a cancel left the row open).
    Other,
}

/// What the approval step's latest row says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// `approved`: the person approved; the run lands.
    Approved,
    /// `continued`: the person continued a stopped round into round `n`. Nothing was approved.
    Continued(i64),
    /// `rejected`.
    Rejected,
    /// The wait was left open on a task that closed (a cancel): `stopped`.
    Stopped,
    /// The row is open: the run waits for the person.
    Open,
}

/// The colour family of a state, before the theme names the colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Ok,
    Running,
    Bad,
    Warn,
    Neutral,
    Waiting,
}

impl StepState {
    pub fn tone(self) -> Tone {
        match self {
            StepState::Done => Tone::Ok,
            StepState::Running => Tone::Running,
            StepState::Failed => Tone::Bad,
            StepState::Stopped(_) => Tone::Warn,
            StepState::Skipped => Tone::Neutral,
            StepState::Waiting => Tone::Waiting,
            StepState::Approval(Decision::Approved) => Tone::Ok,
            StepState::Approval(Decision::Continued(_)) => Tone::Neutral,
            StepState::Approval(Decision::Rejected) => Tone::Bad,
            StepState::Approval(Decision::Stopped | Decision::Open) => Tone::Warn,
        }
    }

    pub fn is_running(self) -> bool {
        self == StepState::Running
    }

    /// Whether the run stopped here: for a person (the amber states), or broke (red). Where
    /// the timeline's marker sits when nothing runs.
    pub fn is_stop(self) -> bool {
        matches!(self, StepState::Failed | StepState::Stopped(_) | StepState::Approval(Decision::Stopped | Decision::Open))
    }

    pub fn word(self, round: i64) -> String {
        let n = round.max(1).to_string();
        match self {
            StepState::Done => strings::t("step.done").to_owned(),
            StepState::Running => strings::t("step.running").to_owned(),
            StepState::Failed | StepState::Stopped(_) => strings::t("step.stopped").to_owned(),
            StepState::Skipped => strings::t("step.skipped").to_owned(),
            StepState::Waiting => strings::tf("step.waiting_round", &[("n", &n)]),
            StepState::Approval(Decision::Approved) => strings::t("step.approved").to_owned(),
            StepState::Approval(Decision::Continued(n)) => strings::tf("step.continued", &[("n", &n.max(1).to_string())]),
            StepState::Approval(Decision::Rejected) => strings::t("step.rejected").to_owned(),
            StepState::Approval(Decision::Stopped) => strings::t("step.wait_stopped").to_owned(),
            StepState::Approval(Decision::Open) => strings::t("step.waiting_for_you").to_owned(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Standing {
    pub reason: Option<String>,
    pub attempts: usize,
    pub name: Option<String>,
    pub since: Option<String>,
}

/// A task's steps as its rows say them: the six stages' states, the round the run is on,
/// and which of them runs now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timeline {
    /// The round the run is on: the latest agent or review row's round (1 when no row says).
    round: i64,
    /// The first row of the current round, when there is one: a row that ends before it
    /// belongs to an earlier round.
    round_start_id: Option<i64>,
    running_rows: Vec<i64>,
    /// How each of the six steps stands, in `Step::ALL`'s order.
    states: [StepState; 6],
}

impl Timeline {
    /// The timeline of a task from its rows. The rows come in ledger order (the API's order,
    /// by id); `task` says whether the task is open — a closed task runs nothing.
    pub fn of(rows: &[Activity], task: &Task) -> Timeline {
        let round_row = |r: &Activity| matches!(r.kind.as_str(), "agent" | "review");
        let round = rows.iter().rev().find(|r| round_row(r) && r.round.is_some()).and_then(|r| r.round).unwrap_or(1).max(1);
        let round_start_id = rows.iter().position(|r| round_row(r) && r.round == Some(round)).map(|i| rows[i].id);
        let running_rows = rows.iter().filter(|r| runs(r, rows) && task.is_open()).map(|r| r.id).collect();
        let mut tl = Timeline { round, round_start_id, running_rows, states: [StepState::Waiting; 6] };
        for (i, step) in Step::ALL.iter().enumerate() {
            let of_step: Vec<&Activity> = rows.iter().filter(|r| Step::of_row(r) == Some(*step)).collect();
            let state = match step {
                Step::Approval => of_step.last().map(|last| approval(last, rows, round, task.is_open())).unwrap_or(StepState::Waiting),
                _ => tl.state_of(&of_step),
            };
            tl.states[i] = state;
        }
        tl
    }

    /// The round the run is on.
    pub fn round(&self) -> i64 {
        self.round
    }

    /// How one of the six steps stands.
    pub fn state(&self, step: Step) -> StepState {
        self.states[Step::ALL.iter().position(|s| *s == step).expect("the six steps")]
    }

    /// How any step's rows say it stands, from its latest row alone: one of the six (the
    /// approval step by its decision), or another kind of row the opened fold lists (the
    /// work a stopped round kept, a rebase, a step of a land-only task).
    pub fn state_of(&self, rows: &[&Activity]) -> StepState {
        let Some(last) = rows.last() else { return StepState::Waiting };
        if last.step() == "approval" {
            return self.state(Step::Approval);
        }
        if last.step() == "verify" {
            return self.checks(rows);
        }
        self.row_state(last)
    }

    /// How a step's one latest row says it stands: open, halted, or ended. A row that ended
    /// well but belongs to an earlier round (the steps each round repeats) leaves the step
    /// with no row for this round yet; a failure or a stop stays until the step runs again.
    fn row_state(&self, last: &Activity) -> StepState {
        if is_open(last) {
            return if self.running_rows.contains(&last.id) { StepState::Running } else { StepState::Stopped(Stop::Other) };
        }
        match halted(last) {
            Some(state) => state,
            None if recurs_every_round(last) && self.before_this_round(last) => StepState::Waiting,
            None if status(last) == "skipped" => StepState::Skipped,
            None => StepState::Done,
        }
    }

    /// The checks, from each check's own latest row (rounds repeat the same checks, and one
    /// check's row says nothing of another's): the one still running, else the one that
    /// failed or stopped, else where their rows stand.
    fn checks(&self, rows: &[&Activity]) -> StepState {
        self.check_driver(rows).map(|r| self.row_state(r)).unwrap_or(StepState::Waiting)
    }

    fn check_driver<'a>(&self, rows: &[&'a Activity]) -> Option<&'a Activity> {
        let mut latest: Vec<&Activity> = Vec::new();
        for r in rows {
            match latest.iter_mut().find(|l| l.kind == r.kind) {
                Some(l) => *l = r,
                None => latest.push(r),
            }
        }
        latest
            .iter()
            .copied()
            .find(|r| self.row_state(r).is_running())
            .or_else(|| latest.iter().copied().find(|r| matches!(self.row_state(r), StepState::Failed | StepState::Stopped(_))))
            .or_else(|| latest.last().copied())
    }

    pub fn driver<'a>(&self, step: Step, rows: &'a [Activity]) -> Option<&'a Activity> {
        let of_step: Vec<&Activity> = rows.iter().filter(|r| Step::of_row(r) == Some(step)).collect();
        if step == Step::Checks {
            return self.check_driver(&of_step);
        }
        of_step.last().copied()
    }

    pub fn standing(&self, step: Step, rows: &[Activity]) -> Standing {
        let Some(driver) = self.driver(step, rows) else { return Standing::default() };
        let stopped = matches!(self.state(step), StepState::Failed | StepState::Stopped(_));
        let reason = stopped.then(|| row_reason(driver)).flatten();
        let name = (step == Step::Checks).then(|| driver.kind.trim_start_matches("verify:").to_owned()).filter(|n| !n.is_empty());
        let attempts = rows.iter().filter(|r| r.kind == driver.kind).count();
        let since = if self.state(step).is_running() { Some(strings::clock(&driver.started_at)).filter(|c| !c.is_empty()) } else { None };
        Standing { reason, attempts, name, since }
    }

    pub fn running(&self) -> Option<Step> {
        self.states.iter().rposition(|s| s.is_running()).map(|i| Step::ALL[i])
    }

    /// Where the timeline's marker sits: on the step that runs now; when nothing runs, on
    /// the step where the run stopped — for a person, or broke — (the one furthest along the
    /// run); nowhere when the run is between steps or is over.
    pub fn current(&self) -> Option<Step> {
        self.running().or_else(|| Step::ALL.into_iter().rev().find(|s| self.state(*s).is_stop()))
    }

    /// Whether a row ends before the current round began: an earlier round's row.
    fn before_this_round(&self, row: &Activity) -> bool {
        self.round_start_id.is_some_and(|id| row.id < id)
    }
}

/// Whether a row is open: no end yet (the API sends no status, or an empty one).
fn is_open(row: &Activity) -> bool {
    status(row).is_empty()
}

fn runs(row: &Activity, rows: &[Activity]) -> bool {
    is_open(row) && row.step() != "approval" && !rows.iter().any(|later| later.id > row.id && ends_the_run(row, later))
}

fn ends_the_run(open: &Activity, later: &Activity) -> bool {
    matches!(later.step(), "approval" | "land" | "close") || later.kind == open.kind
}

pub fn open_elapsed_s(row: &Activity, now_ms: i64) -> Option<f64> {
    if !is_open(row) {
        return None;
    }
    let started = chrono::DateTime::parse_from_rfc3339(&row.started_at).ok()?.timestamp_millis();
    Some(((now_ms - started).max(0) as f64) / 1000.0)
}

/// The steps each round repeats: the agent's round, the checks, the review, the changes found.
/// A row of an earlier round's is not this round's.
fn recurs_every_round(row: &Activity) -> bool {
    matches!(row.step(), "agent" | "verify" | "review" | "changed")
}

fn status(row: &Activity) -> &str {
    row.status.as_deref().unwrap_or("").trim()
}

pub fn row_reason(row: &Activity) -> Option<String> {
    let result = row.result.as_ref();
    [
        row.reason.as_deref(),
        result.and_then(|r| r.get("wait_reason")).and_then(Value::as_str),
        result.and_then(|r| r.get("error")).and_then(Value::as_str),
        result.and_then(|r| r.get("report")).and_then(|p| p.get("error")).and_then(Value::as_str),
    ]
    .into_iter()
    .flatten()
    .map(str::trim)
    .find(|t| !t.is_empty())
    .map(str::to_owned)
}

/// A stop or a failure a row names, by its status and its own words: the budget, a stall,
/// questions for a person, a person's stop, a failure. `None` when the row ended in a way
/// that is none of these.
fn halted(row: &Activity) -> Option<StepState> {
    let said = |needle: &str| {
        let reason = row.reason.as_deref().unwrap_or("");
        let wait = row.result.as_ref().and_then(|r| r.get("wait_reason")).and_then(Value::as_str).unwrap_or("");
        [reason, wait].iter().any(|t| t.trim().to_ascii_lowercase().contains(needle))
    };
    match status(row) {
        "budget" => Some(StepState::Stopped(Stop::Budget)),
        "blocked" => Some(StepState::Stopped(Stop::Questions)),
        s if fails(s) && said("stalled for") => Some(StepState::Stopped(Stop::Stalled)),
        s if fails(s) && said("budget reached") => Some(StepState::Stopped(Stop::Budget)),
        s if fails(s) && said("stopped by a person") => Some(StepState::Stopped(Stop::Other)),
        s if fails(s) => Some(StepState::Failed),
        _ => None,
    }
}

/// The statuses that mean a step failed.
fn fails(status: &str) -> bool {
    matches!(status, "failed" | "error" | "red" | "conflict")
}

/// The approval step's state from its latest row: its decision, or the wait it left.
fn approval(last: &Activity, all: &[Activity], round: i64, task_open: bool) -> StepState {
    match status(last) {
        "approved" => StepState::Approval(Decision::Approved),
        "continued" => StepState::Approval(Decision::Continued(continued_round(last, all, round))),
        "rejected" => StepState::Approval(Decision::Rejected),
        // A wait that was never decided: the task still open, it waits for the person; a
        // closed task left it behind — stopped.
        "" if task_open => StepState::Approval(Decision::Open),
        _ => StepState::Approval(Decision::Stopped),
    }
}

/// The round a continue started: the first agent round after the approval row; before that
/// row is written, one past the last round that ran before the decision (the round the person
/// continued, as the control plane numbers the next one); with no round before it either, the
/// round the run is on.
fn continued_round(last: &Activity, all: &[Activity], round: i64) -> i64 {
    let after = all.iter().find(|r| r.kind == "agent" && r.id > last.id).and_then(|r| r.round);
    let before = all.iter().filter(|r| matches!(r.kind.as_str(), "agent" | "review") && r.id < last.id).filter_map(|r| r.round).max().map(|n| n + 1);
    after.or(before).unwrap_or(round).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: i64, kind: &str, round: Option<i64>, status: Option<&str>) -> Activity {
        serde_json::from_value(serde_json::json!({
            "id": id, "task_id": "t", "kind": kind, "round": round, "started_at": "2026-12-03T10:00:00Z",
            "status": status, "elapsed_s": if status.is_some() { Some(10.0) } else { None }
        }))
        .unwrap()
    }

    fn task(state: &str, close: Option<&str>) -> Task {
        serde_json::from_value(serde_json::json!({"id": "t", "state": state, "close_state": close})).unwrap()
    }

    fn said(mut r: Activity, reason: &str, wait_reason: &str) -> Activity {
        r.reason = Some(reason.to_owned());
        r.result = Some(serde_json::json!({"wait_reason": wait_reason}));
        r
    }

    /// The rows of the host's task 261203-lqdj, as its ledger had them: the first round
    /// done and reviewed, the second failed, the person continued, the third running.
    fn continued_rows() -> Vec<Activity> {
        vec![
            row(1, "agent", Some(1), Some("done")),
            row(2, "review", Some(1), Some("done")),
            row(3, "agent", Some(2), Some("failed")),
            row(4, "approval", Some(1), Some("continued")),
            row(5, "agent", Some(3), None),
        ]
    }

    fn beside_rows() -> Vec<Activity> {
        vec![
            row(1, "agent", Some(1), Some("done")),
            Activity { started_at: "2026-12-13T16:19:45Z".into(), ..row(2, "review", Some(1), None) },
            row(3, "verify:control-tests", Some(1), None),
        ]
    }

    fn states(tl: &Timeline) -> Vec<StepState> {
        Step::ALL.iter().map(|s| tl.state(*s)).collect()
    }

    #[test]
    fn a_step_reads_its_own_latest_row() {
        let t = task("running", None);
        let tl = Timeline::of(&[row(1, "agent", Some(1), Some("done"))], &t);
        assert_eq!(states(&tl), vec![Done, Waiting, Waiting, Waiting, Waiting, Waiting]);
        assert_eq!(tl.current(), None, "nothing runs and nothing waits: no marker");
        assert_eq!(tl.state(Step::Worked).word(1), "done");

        let tl = Timeline::of(&[row(1, "agent", Some(1), Some("done")), row(2, "review", Some(1), None)], &t);
        assert_eq!(states(&tl), vec![Done, Waiting, Running, Waiting, Waiting, Waiting]);
        assert_eq!(tl.current(), Some(Step::Review), "the marker sits on the step that runs");
        assert_eq!(tl.state(Step::Review).word(1), "running");
        assert_eq!(tl.round(), 1);

        // Every other way a row ends, by its own word.
        let one = |kind: &str, status: Option<&str>| {
            let r = row(1, kind, Some(1), status);
            Timeline::of(std::slice::from_ref(&r), &t).state_of(&[&r])
        };
        assert_eq!(one("agent", Some("failed")), Failed);
        assert_eq!(one("agent", Some("error")), Failed);
        assert_eq!(one("verify:tests", Some("red")), Failed);
        assert_eq!(one("rebase", Some("conflict")), Failed);
        assert_eq!(one("agent", Some("budget")), Stopped(Stop::Budget));
        assert_eq!(one("land", Some("skipped")), Skipped);
        assert_eq!(one("verify:tests", Some("green")), Done);
        assert_eq!(one("close", Some("completed")), Done);
        assert_eq!(one("land", Some("rebased")), Done);
        assert_eq!(one("preserve_wip", Some("kept")), Done, "a status this front-end does not name is an end, not a failure");
        for state in [Failed, Stopped(Stop::Budget), Stopped(Stop::Stalled), Stopped(Stop::Questions), Stopped(Stop::Other)] {
            assert_eq!(state.word(1), "stopped", "one word for every stop: {state:?}");
        }
        assert_eq!(Done.word(1), "done");
        assert_eq!(Running.word(1), "running");
        assert_eq!(Waiting.word(3), "waiting for round 3");
    }

    #[test]
    fn a_stall_and_a_blocked_round_are_stops_not_failures() {
        let t = task("awaiting_ruling", None);
        let stalled = said(row(1, "agent", Some(1), Some("failed")), "stalled for 300 s: no model call or tool result", "stalled for 300 s: no model call or tool result");
        let tl = Timeline::of(&[stalled.clone()], &t);
        assert_eq!(tl.state(Step::Worked), Stopped(Stop::Stalled));
        assert_eq!(tl.state(Step::Worked).tone(), Tone::Warn, "a stop for a person is amber, a failure red");
        assert_eq!(tl.standing(Step::Worked, &[stalled]).reason.as_deref(), Some("stalled for 300 s: no model call or tool result"), "the stop says why, in the row's own words");
        assert_eq!(tl.current(), Some(Step::Worked), "the marker sits where the run stopped for the person");

        let blocked = row(1, "agent", Some(1), Some("blocked"));
        let tl = Timeline::of(&[blocked], &t);
        assert_eq!(tl.state(Step::Worked), Stopped(Stop::Questions));

        // A review's budget is written `failed` with its reason; the reason says budget.
        let review = said(row(2, "review", Some(1), Some("failed")), "", "review budget reached (100 tokens, 3 turns); it was still working");
        let tl = Timeline::of(&[row(1, "agent", Some(1), Some("done")), review], &t);
        assert_eq!(tl.state(Step::Review), Stopped(Stop::Budget));
        assert_eq!(tl.state(Step::Review).tone(), Tone::Warn);

        // A provider's 429 is a failure of the round, said so.
        let quota = said(row(1, "agent", Some(1), Some("failed")), "agent: http error 429: usage limit reached", "");
        let tl = Timeline::of(&[quota.clone()], &t);
        assert_eq!(tl.state(Step::Worked), Failed);
        assert_eq!(tl.state(Step::Worked).tone(), Tone::Bad);
        assert_eq!(tl.standing(Step::Worked, &[quota]).reason.as_deref(), Some("agent: http error 429: usage limit reached"));

        // A person's stop: stopped.
        let stopped = said(row(1, "agent", Some(1), Some("failed")), "stopped by a person", "stopped by a person");
        assert_eq!(Timeline::of(&[stopped], &t).state(Step::Worked), Stopped(Stop::Other));
    }

    #[test]
    fn the_review_runs_beside_the_suite_and_the_suite_beside_the_review() {
        let t = task("verifying", None);
        let rows = beside_rows();
        let tl = Timeline::of(&rows, &t);
        assert_eq!(states(&tl), vec![Done, Running, Running, Waiting, Waiting, Waiting], "the review and the suite's item both run: {tl:?}");
        assert_eq!(tl.running(), Some(Step::Review), "the furthest step that runs is the review");
        assert_eq!(tl.current(), Some(Step::Review), "the marker sits on the review, where the run is");
        assert_eq!(tl.state(Step::Review).tone(), Tone::Running);
        assert_eq!(tl.state(Step::Review).word(1), "running");
        let standing = tl.standing(Step::Review, &rows);
        let since = strings::clock("2026-12-13T16:19:45Z");
        assert_eq!(standing.since.as_deref(), Some(since.as_str()), "the review says since when it runs");
        assert_eq!((standing.reason.clone(), standing.attempts), (None, 1));
        let started = chrono::DateTime::parse_from_rfc3339("2026-12-13T16:19:45Z").unwrap().timestamp_millis();
        assert_eq!(open_elapsed_s(&rows[1], started + 125_000), Some(125.0), "its time counts on from the moment its row opened");
        assert_eq!(open_elapsed_s(&rows[1], started - 5_000), Some(0.0), "a clock that went back adds nothing");
        assert_eq!(open_elapsed_s(&rows[0], started), None, "a row that ended keeps its own time");
        let checks = tl.standing(Step::Checks, &rows);
        let check_since = strings::clock("2026-12-03T10:00:00Z");
        assert_eq!((checks.name.as_deref(), checks.since.as_deref()), (Some("control-tests"), Some(check_since.as_str())), "the check that runs is named, with since when");

        let rows = vec![row(1, "agent", Some(1), Some("done")), rows[1].clone(), row(3, "verify:control-tests", Some(1), Some("green")), row(4, "verify:ui-events", Some(1), Some("green"))];
        let tl = Timeline::of(&rows, &t);
        assert_eq!(states(&tl), vec![Done, Done, Running, Waiting, Waiting, Waiting], "the suite is done and the review still runs: nothing stopped");
        assert_eq!(tl.running(), Some(Step::Review));
        assert!(!tl.state(Step::Review).is_stop(), "an open review is never a stop");

        let rows = vec![row(1, "agent", Some(1), Some("done")), row(2, "verify:control-tests", Some(1), None), beside_rows()[1].clone()];
        let tl = Timeline::of(&rows, &t);
        assert_eq!(states(&tl), vec![Done, Running, Running, Waiting, Waiting, Waiting], "the review's row is the ledger's last and an item beside it is still open");

        let rows = vec![row(1, "agent", Some(1), Some("done")), beside_rows()[1].clone(), row(3, "verify:control-tests", Some(1), Some("red")), row(4, "agent", Some(2), None), row(5, "verify:ui-events", Some(1), None)];
        let tl = Timeline::of(&rows, &t);
        assert_eq!(states(&tl), vec![Running, Running, Running, Waiting, Waiting, Waiting], "a red item beside the review opens a rework round beside them both: three steps run at once: {tl:?}");
        assert_eq!(tl.running(), Some(Step::Review));
        assert_eq!(tl.round(), 2);
        assert_eq!(tl.state(Step::Checks), Running, "the item still going speaks for the checks, not the red one");
        let checks = tl.standing(Step::Checks, &rows);
        assert_eq!((checks.name.as_deref(), checks.reason.clone()), (Some("ui-events"), None), "a step that runs has nothing to be sorry for");
    }

    #[test]
    fn a_later_row_that_ends_the_run_stops_an_open_row() {
        let t = task("running", None);
        let review = beside_rows()[1].clone();
        let with = |later: Activity, state: &str, close: Option<&str>| {
            let mut rows = vec![row(1, "agent", Some(1), Some("done")), review.clone(), later];
            for (i, r) in rows.iter_mut().enumerate() {
                r.id = i as i64 + 1;
            }
            Timeline::of(&rows, &task(state, close))
        };
        assert_eq!(with(row(3, "approval", Some(1), None), "awaiting_ruling", None).state(Step::Review), Stopped(Stop::Other), "the wait opened: the open review is a leftover");
        assert_eq!(with(row(3, "approval", Some(1), Some("continued")), "running", None).state(Step::Review), Stopped(Stop::Other));
        assert_eq!(with(row(3, "close", Some(1), Some("canceled")), "closed", Some("canceled")).state(Step::Review), Stopped(Stop::Other), "a cancel while the review ran");
        assert_eq!(with(row(3, "land", Some(1), None), "running", None).state(Step::Review), Stopped(Stop::Other));
        assert_eq!(with(row(3, "review", Some(2), None), "running", None).state(Step::Review), Running, "a review started again: the new row runs");
        let twice = vec![row(1, "review", Some(1), None), row(2, "review", Some(2), None)];
        assert_eq!(Timeline::of(&twice, &t).standing(Step::Review, &twice).attempts, 2, "the review's tries count its rows");

        let same_check = vec![row(1, "verify:tests", Some(1), None), row(2, "verify:tests", Some(1), Some("green"))];
        assert_eq!(Timeline::of(&same_check, &t).state(Step::Checks), Done, "an item that ran again: the open row before is a leftover, the latest row speaks");

        let closed = Timeline::of(&beside_rows(), &task("closed", Some("canceled")));
        assert_eq!((closed.state(Step::Review), closed.state(Step::Checks), closed.running()), (Stopped(Stop::Other), Stopped(Stop::Other), None), "a closed task runs nothing");
    }

    #[test]
    fn the_standing_names_the_check_that_broke_how_often_it_was_tried_and_why() {
        let t = task("closed", Some("failed"));
        let red = said(row(3, "verify:no-secrets", Some(1), Some("red")), "the built-in tool panicked on a multibyte character", "");
        let rows = vec![row(1, "agent", Some(1), Some("done")), row(2, "verify:no-secrets", Some(1), Some("red")), row(3, "verify:control-tests", Some(1), Some("green")), red];
        let tl = Timeline::of(&rows, &t);
        assert_eq!(tl.state(Step::Checks), Failed);
        let standing = tl.standing(Step::Checks, &rows);
        assert_eq!(standing.name.as_deref(), Some("no-secrets"), "the check that broke, not the one that passed");
        assert_eq!(standing.attempts, 2, "tried twice");
        assert_eq!(standing.reason.as_deref(), Some("the built-in tool panicked on a multibyte character"));
        assert_eq!(standing.since, None, "nothing runs, so nothing says since when");
        assert_eq!(tl.driver(Step::Checks, &rows).map(|r| r.id), Some(3), "the red item's latest row speaks for the checks");
    }

    #[test]
    fn a_continued_task_shows_the_round_that_runs_and_waits_the_review() {
        // The host's 261203-lqdj: the third agent round runs, the review did one round, the
        // approval was a continue. Work in progress; Review waits for round 3; Approval
        // neutral, "Continued (round 3)".
        let tl = Timeline::of(&continued_rows(), &task("running", None));
        assert_eq!(states(&tl), vec![Running, Waiting, Waiting, Approval(Decision::Continued(3)), Waiting, Waiting]);
        assert_eq!(tl.current(), Some(Step::Worked), "the current marker sits on the step that runs now");
        assert_eq!(tl.round(), 3);
        assert_eq!(tl.state(Step::Worked).word(tl.round()), "running");
        assert_eq!(tl.state(Step::Review).word(tl.round()), "waiting for round 3", "never running: the review's count against the agent's says nothing");
        let approval = tl.state(Step::Approval);
        assert_eq!(approval.word(tl.round()), "Continued (round 3)");
        assert_eq!(approval.tone(), Tone::Neutral, "a continue is neither green nor a failure");
        assert_eq!(tl.state(Step::Checks).word(tl.round()), "waiting for round 3");
        assert_eq!(tl.state(Step::Checks).tone(), Tone::Waiting);

        // The rows each round repeats (the changes found) wait with the round; a row that is
        // not a round's (the work a stopped round kept) keeps its end.
        let mut rows = continued_rows();
        rows.insert(3, row(4, "preserve_wip", Some(1), Some("kept")));
        rows.insert(1, row(2, "changed", Some(1), Some("done")));
        for (i, r) in rows.iter_mut().enumerate() {
            r.id = i as i64 + 1;
        }
        let tl = Timeline::of(&rows, &task("running", None));
        let wip: Vec<&Activity> = rows.iter().filter(|r| r.step() == "other").collect();
        let changes: Vec<&Activity> = rows.iter().filter(|r| r.step() == "changed").collect();
        assert_eq!(tl.state_of(&wip), Done, "the kept work was kept: an end, not a wait");
        assert_eq!(tl.state_of(&changes), Waiting, "the changes of round 1 are not round 3's");
        assert_eq!(tl.state_of(&changes).word(3), "waiting for round 3");

        // The checks of the first round are an earlier round's: they wait for round 3 too,
        // and a red one would stay red until the checks run again.
        let mut rows = continued_rows();
        rows.insert(1, row(2, "verify:tests", Some(1), Some("green")));
        for (i, r) in rows.iter_mut().enumerate().skip(1) {
            r.id = i as i64 + 1;
        }
        let tl = Timeline::of(&rows, &task("running", None));
        assert_eq!(tl.state(Step::Checks), Waiting, "green for round 1, and round 3 has not been checked: {tl:?}");
        let mut red = rows.clone();
        red[1].status = Some("red".into());
        let tl = Timeline::of(&red, &task("running", None));
        assert_eq!(tl.state(Step::Checks), Failed, "a red check is not hidden by the round that follows it");
    }

    #[test]
    fn an_approved_wait_is_green_a_rejected_one_red_an_open_one_amber() {
        let base = vec![row(1, "agent", Some(1), Some("done")), row(2, "review", Some(1), Some("done"))];
        let with = |status: Option<&str>, state: &str, close: Option<&str>| {
            let mut rows = base.clone();
            rows.push(row(3, "approval", Some(1), status));
            Timeline::of(&rows, &task(state, close))
        };
        let tl = with(Some("approved"), "closed", Some("completed"));
        assert_eq!(tl.state(Step::Approval), Approval(Decision::Approved));
        assert_eq!(tl.state(Step::Approval).word(1), "Approved");
        assert_eq!(tl.state(Step::Approval).tone(), Tone::Ok);
        assert_eq!(tl.current(), None, "landed: nothing runs, nothing waits");

        let tl = with(Some("rejected"), "closed", Some("canceled"));
        assert_eq!(tl.state(Step::Approval), Approval(Decision::Rejected));
        assert_eq!(tl.state(Step::Approval).word(1), "Rejected");
        assert_eq!(tl.state(Step::Approval).tone(), Tone::Bad);

        // The wait is open: the run stopped here for the person.
        let tl = with(None, "awaiting_ruling", None);
        assert_eq!(tl.state(Step::Approval), Approval(Decision::Open));
        assert_eq!(tl.state(Step::Approval).word(1), "Waiting for you");
        assert_eq!(tl.current(), Some(Step::Approval));
        assert_eq!(tl.state(Step::Approval).tone(), Tone::Warn);

        // A cancel leaves the wait open on a closed task (the four tasks of 261204): stopped.
        let tl = with(None, "closed", Some("canceled"));
        assert_eq!(tl.state(Step::Approval), Approval(Decision::Stopped));
        assert_eq!(tl.state(Step::Approval).word(1), "Stopped");
        assert_eq!(tl.state(Step::Approval).tone(), Tone::Warn);
        assert_eq!(tl.current(), Some(Step::Approval), "the marker sits where the run was stopped");

        // A continue names the round it started: the first agent round after it; before that
        // round's row exists, one past the round the person continued (the control plane's
        // next number); with no round before it either, the round the run is on.
        let rows = vec![row(1, "agent", Some(1), Some("budget")), row(2, "approval", Some(1), Some("continued")), row(3, "agent", Some(2), None)];
        assert_eq!(Timeline::of(&rows, &task("running", None)).state(Step::Approval), Approval(Decision::Continued(2)));
        // The host's task again with its third round's row not written yet (the person just
        // continued the failed second round): the continue already says round 3.
        let mut rows = continued_rows();
        rows.pop();
        assert_eq!(Timeline::of(&rows, &task("running", None)).state(Step::Approval), Approval(Decision::Continued(3)));
        let rows = vec![row(1, "agent", Some(1), Some("failed")), row(2, "approval", Some(1), Some("continued"))];
        assert_eq!(Timeline::of(&rows, &task("awaiting_ruling", None)).state(Step::Approval), Approval(Decision::Continued(2)), "a continue of round 1 starts round 2");
        let rows = vec![row(1, "approval", Some(1), Some("continued"))];
        assert_eq!(Timeline::of(&rows, &task("running", None)).state(Step::Approval), Approval(Decision::Continued(1)));
    }

    #[test]
    fn only_an_open_row_no_later_row_ended_runs_and_a_closed_task_runs_nothing() {
        let t = task("running", None);
        let tl = Timeline::of(&[row(1, "agent", Some(1), None), row(2, "close", Some(1), Some("canceled"))], &t);
        assert_eq!(tl.state(Step::Worked), Stopped(Stop::Other), "a crash left the round open and the task closed: stopped, never running");
        assert_eq!(tl.running(), None);
        // The same rows on a closed task.
        let tl = Timeline::of(&[row(1, "agent", Some(1), None)], &task("closed", Some("canceled")));
        assert_eq!(tl.state(Step::Worked), Stopped(Stop::Other));
        assert_eq!(tl.running(), None);
        // A check that runs: the ledger's last row, open.
        let tl = Timeline::of(&[row(1, "agent", Some(1), Some("done")), row(2, "verify:tests", Some(1), None)], &t);
        assert_eq!(states(&tl), vec![Done, Running, Waiting, Waiting, Waiting, Waiting]);
        assert_eq!(tl.current(), Some(Step::Checks));
        // Two checks, one red and one green: the red one is what the checks say, and the
        // marker sits on the step where the run broke.
        let tl = Timeline::of(&[row(1, "verify:a", Some(1), Some("red")), row(2, "verify:b", Some(1), Some("green"))], &t);
        assert_eq!(tl.state(Step::Checks), Failed);
        assert_eq!(tl.current(), Some(Step::Checks));
        assert_eq!(tl.state(Step::Checks).word(1), "stopped");
        let tl = Timeline::of(&[row(1, "verify:a", Some(1), Some("green")), row(2, "verify:b", Some(1), None)], &t);
        assert_eq!(tl.state(Step::Checks), Running);
    }

    #[test]
    fn a_rework_round_leaves_the_first_rounds_steps_waiting_and_the_landed_task_green() {
        let t = task("running", None);
        let rows = vec![
            row(1, "agent", Some(1), Some("done")),
            row(2, "verify:tests", Some(1), Some("green")),
            row(3, "review", Some(1), Some("done")),
            row(4, "agent", Some(2), None),
        ];
        let tl = Timeline::of(&rows, &t);
        assert_eq!(states(&tl), vec![Running, Waiting, Waiting, Waiting, Waiting, Waiting]);
        assert_eq!(tl.state(Step::Review).word(2), "waiting for round 2");
        assert_eq!(tl.state(Step::Checks).word(2), "waiting for round 2");

        let landed = vec![
            row(1, "agent", Some(1), Some("done")),
            row(2, "verify:tests", Some(1), Some("green")),
            row(3, "review", Some(1), Some("done")),
            row(4, "approval", Some(1), Some("approved")),
            row(5, "land", Some(1), Some("green")),
            row(6, "close", Some(1), Some("completed")),
        ];
        let tl = Timeline::of(&landed, &task("closed", Some("completed")));
        assert_eq!(states(&tl), vec![Done, Done, Done, Approval(Decision::Approved), Done, Done]);
        assert_eq!(tl.current(), None);
        assert_eq!(Step::ALL.iter().map(|s| tl.state(*s).tone()).collect::<Vec<_>>(), vec![Tone::Ok, Tone::Ok, Tone::Ok, Tone::Ok, Tone::Ok, Tone::Ok]);

        // No rows at all: every step waits for the first round, and nothing runs.
        let tl = Timeline::of(&[], &t);
        assert_eq!(states(&tl), vec![Waiting; 6]);
        assert_eq!((tl.round(), tl.current(), tl.running()), (1, None, None));
        assert_eq!(tl.standing(Step::Review, &[]), Standing::default());
    }

    use StepState::*;
}
