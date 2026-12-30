//! The review step of quickdev: the pure rules, the reviewer's input, and the views that
//! `GET /v1/tasks/{id}`, `task show` and the history read.
//!
//! The reviewer activity runs the reviewer in process and hands back blocking findings and
//! non-blocking notes. This module never starts an agent or a container: it decides what a
//! review means, how a rework prompt is built, and how the stored rows are turned into
//! findings with a disposition and a status across the rounds, and a separate notes list.
#![allow(unreachable_pub)]
use serde_json::{Value, json};

use crate::store::ActivityRow;
use crate::types::{
    FindingAnswer, FindingStatus, RepoTarget, ReviewFinding, ReviewFindingView, ReviewNote,
    ReviewNoteView, ReviewOut, ReviewRoundView, ReviewView, ReviewerRole, TaskInput,
};

/// What the workflow does after one review round.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewDecision {
    /// No blocking finding: the task goes on to the approval wait (or the landing).
    Pass,
    /// Blocking findings and the limit is not reached: run the developer again.
    Rework,
    /// Blocking findings and the rework limit is reached: wait for a person.
    Limit { reason: String },
    /// The reviewer did not end with status "done": a person decides what happens next.
    Failed { reason: String },
}

/// What the workflow does after one verification run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerificationDecision {
    /// No red item: the run continues (to the review, or to the approval/landing).
    Green,
    /// A red item and the limit is not reached: run the developer again.
    Rework,
    /// A red item and the rework limit is reached: wait for a person.
    Limit { reason: String },
}

/// Counts the review and rework rounds of one task and remembers the latest findings.
#[derive(Debug, Clone, Default)]
pub struct ReviewTracker {
    /// Review activities run so far (each is one round).
    pub rounds: i64,
    /// Rework rounds already asked for.
    pub rework_rounds: i64,
    /// Findings of the latest review round.
    pub latest: Vec<ReviewFinding>,
    /// Non-blocking notes of the latest review round. They never open a rework round.
    pub latest_notes: Vec<ReviewNote>,
}

impl ReviewTracker {
    /// Record one review result and decide what follows. `limit` is the workflow's
    /// `rework_limit`: the number of rework rounds allowed before a person decides.
    pub fn record(&mut self, out: &ReviewOut, limit: i64) -> ReviewDecision {
        self.rounds += 1;
        self.latest = out.findings.clone();
        self.latest_notes = out.notes.clone();
        if out.status != "done" {
            return ReviewDecision::Failed { reason: review_failure_reason(&out.status, &out.report) };
        }
        let blocking = out.findings.iter().filter(|f| f.blocking).count();
        if blocking == 0 {
            return ReviewDecision::Pass;
        }
        if self.rework_rounds >= limit {
            return ReviewDecision::Limit { reason: blocking_reason(limit) };
        }
        self.rework_rounds += 1;
        ReviewDecision::Rework
    }

    /// Record one verification run. A red item opens the same kind of rework round as a
    /// blocking finding, and both count against the one `rework_limit`.
    pub fn record_verifications(&mut self, reds: &[String], limit: i64) -> VerificationDecision {
        if reds.is_empty() {
            return VerificationDecision::Green;
        }
        if self.rework_rounds >= limit {
            return VerificationDecision::Limit { reason: verification_limit_reason(self.rework_rounds, reds) };
        }
        self.rework_rounds += 1;
        VerificationDecision::Rework
    }

    pub fn blocking(&self) -> usize {
        self.latest.iter().filter(|f| f.blocking).count()
    }
}

/// The exact sentence a task waiting at the limit after red verifications carries: the
/// rounds already run and every red item, so a person sees what is still failing.
pub fn verification_limit_reason(rounds: i64, reds: &[String]) -> String {
    format!("verification still red after {rounds} rounds: {}", reds.join("; "))
}

/// The exact sentence a task waiting at the rework limit carries.
pub fn blocking_reason(limit: i64) -> String {
    format!("review still has blocking findings after {limit} rounds")
}

/// The reason a failed review puts on the task: the reviewer's own report summary or error.
/// A stop the provider caused (its 429 usage limit) says so, with the reset time, after the
/// status.
pub fn review_failure_reason(status: &str, report: &Value) -> String {
    // A named stop (stall, cost ceiling, a person) is the task's reason exactly as the
    // activity wrote it, not a generic failed-review prefix.
    if let Some(reason) = report.get("wait_reason").and_then(Value::as_str).map(str::trim).filter(|r| !r.is_empty()) {
        return reason.to_owned();
    }
    let cause = crate::types::stop_cause(status, report);
    let summary = report.get("summary").and_then(Value::as_str).unwrap_or("").trim();
    let error = report.get("error").and_then(Value::as_str).unwrap_or("").trim();
    let detail = if !summary.is_empty() { summary } else { error };
    if detail.starts_with("review timed out after ") {
        // The reviewer ran out of time: the named reason is the timeout itself, not a
        // generic failed-review prefix. A timeout is never a green review.
        return detail.to_owned();
    }
    if detail.is_empty() {
        cause.noted(status, &format!("review ended with status \"{status}\" without a report"))
    } else {
        cause.noted(status, &format!("review ended with status \"{status}\": {detail}"))
    }
}

pub const MAX_REVIEW_INFRA_RETRIES: u32 = 4;
pub const REVIEW_INFRA_BACKOFF_FLOOR_S: u64 = 60;
pub const REVIEW_INFRA_BACKOFF_CAP_S: u64 = 600;
const REVIEW_INFRA_ATTEMPT_RESERVE_S: u64 = 45;
const REVIEW_INFRA_MIN_ATTEMPT_S: u64 = 60;

pub fn review_infra_backoff_secs(retry_index: u32) -> u64 {
    let factor = 1u64 << retry_index.min(10);
    REVIEW_INFRA_BACKOFF_FLOOR_S.saturating_mul(factor).min(REVIEW_INFRA_BACKOFF_CAP_S)
}

pub fn review_infra_retry_plan(retry_index: u32, timeout_s: Option<u64>, elapsed_s: u64, budget_s: Option<u64>) -> Option<(u64, Option<u64>)> {
    if retry_index >= MAX_REVIEW_INFRA_RETRIES {
        return None;
    }
    let delay_s = review_infra_backoff_secs(retry_index);
    let Some(budget) = budget_s else {
        return Some((delay_s, timeout_s));
    };
    let remaining = budget.saturating_sub(elapsed_s);
    if remaining <= delay_s + REVIEW_INFRA_ATTEMPT_RESERVE_S + REVIEW_INFRA_MIN_ATTEMPT_S {
        return None;
    }
    let room = remaining - delay_s - REVIEW_INFRA_ATTEMPT_RESERVE_S;
    let attempt_timeout = Some(timeout_s.map_or(room, |t| t.min(room)));
    Some((delay_s, attempt_timeout))
}

fn mentions_status_code(text: &str, code: &str) -> bool {
    text.match_indices(code).any(|(at, _)| {
        let before_digit = text[..at].chars().next_back().is_some_and(|c| c.is_ascii_digit());
        let after_digit = text[at + code.len()..].chars().next().is_some_and(|c| c.is_ascii_digit());
        !before_digit && !after_digit
    })
}

pub fn is_transient_review_infra_text(text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    for hard in [
        "stalled for",
        "no model call or tool result",
        "review timed out after",
        "stopped by a person",
        "without a valid review_report",
    ] {
        if t.contains(hard) {
            return false;
        }
    }
    let upstream_limit = t.contains("upstream_rate_limited") || t.contains("upstream rate limit");
    if t.contains("usage limit") && !upstream_limit {
        return false;
    }
    if upstream_limit
        || t.contains("workspace_billing")
        || t.contains("workspace billing")
        || t.contains("database_unavailable")
        || t.contains("database unavailable")
    {
        return true;
    }
    if ["502", "503", "504"].iter().any(|code| mentions_status_code(&t, code)) {
        return true;
    }
    [
        "bad gateway",
        "gateway timeout",
        "service unavailable",
        "temporarily unavailable",
        "http error: error sending",
        "error sending request",
        "connection reset",
        "reset by peer",
        "connection closed",
        "connection aborted",
        "operation timed out",
        "request timed out",
        "transport timeout",
        "transport error",
    ]
    .iter()
    .any(|mark| t.contains(mark))
}

pub fn is_transient_review_infra(status: &str, report: &Value) -> bool {
    if status == "done" {
        return false;
    }
    if report.get("wait_reason").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty()) {
        return false;
    }
    let summary = report.get("summary").and_then(Value::as_str).unwrap_or("");
    let error = report.get("error").and_then(Value::as_str).unwrap_or("");
    is_transient_review_infra_text(summary) || (!error.is_empty() && is_transient_review_infra_text(error))
}

pub fn person_stop_report() -> Value {
    let reason = "stopped by a person";
    json!({"summary": reason, "wait_reason": reason, "cause": "agent"})
}

pub fn person_stopped_review(mut r: crate::reviewer::ReviewRoundOut) -> crate::reviewer::ReviewRoundOut {
    r.status = "failed".to_owned();
    r.findings.clear();
    r.notes.clear();
    r.report = person_stop_report();
    r
}

/// The rework brief: the original spec, every finding (blocking marked), and what the
/// developer must answer. The agent's own final report carries the answers.
pub fn rework_spec(spec: &str, findings: &[ReviewFinding]) -> String {
    let mut out = String::from(spec.trim_end());
    out.push_str("\n\nReview findings from the round just finished (all of them; the blocking ones must be fixed):\n");
    for (i, f) in findings.iter().enumerate() {
        out.push_str(&format!(
            "{}. [{}] {} — {}:{} — {}\n",
            i + 1,
            if f.blocking { "blocking" } else { "non-blocking" },
            f.title,
            if f.file.is_empty() { "?" } else { f.file.as_str() },
            f.line,
            f.detail,
        ));
        if !f.spec_quote.trim().is_empty() {
            out.push_str(&format!("   spec: {}\n", f.spec_quote.trim()));
        }
        if !f.reproduction.trim().is_empty() {
            out.push_str(&format!("   reproduction: {}\n", f.reproduction.trim()));
        }
    }
    out.push_str(
        "\nFix every blocking finding. Answer every finding in your final_report's finding_answers: \
one entry per finding with the finding's title, disposition \"fixed\" or \"not a problem\", and the reason. \
Do not widen the scope beyond the spec and these findings.\n",
    );
    out
}

/// One line per repository for the reviewer: where its worktree is, what the task changed,
/// and the base it started from.
pub fn repository_layout(input: &TaskInput, changed: &std::collections::BTreeMap<String, String>) -> String {
    let mut out = String::new();
    for r in input.repos.iter() {
        let state = if let Some(c) = changed.get(&r.id) { format!("changed, HEAD {c}") } else { "unchanged".to_owned() };
        out.push_str(&format!(
            "- {}: worktree {}, branch {}, base {}, {state}\n",
            r.id, r.worktree, r.branch, r.base_commit,
        ));
    }
    out
}

/// The worktrees the reviewer may inspect: only the changed ones, in declaration order.
pub fn changed_worktrees(input: &TaskInput, changed: &std::collections::BTreeMap<String, String>) -> Vec<RepoTarget> {
    input.repos.iter().filter(|r| changed.contains_key(&r.id)).cloned().collect()
}

/// The findings a review row carries, in their wire order.
pub fn findings_of_row(row: &ActivityRow) -> Vec<ReviewFinding> {
    row.result
        .as_ref()
        .and_then(|r| r.get("findings"))
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|v| serde_json::from_value::<ReviewFinding>(v.clone()).ok()).collect())
        .unwrap_or_default()
}

/// The notes a review row carries, in their wire order.
pub fn notes_of_row(row: &ActivityRow) -> Vec<ReviewNote> {
    row.result
        .as_ref()
        .and_then(|r| r.get("notes"))
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|v| serde_json::from_value::<ReviewNote>(v.clone()).ok()).collect())
        .unwrap_or_default()
}

/// The answers a rework agent row carries (its final report's `finding_answers`).
pub fn answers_of_row(row: &ActivityRow) -> Vec<FindingAnswer> {
    if row.kind != "agent" || row.result.as_ref().and_then(|r| r.get("rework")).and_then(Value::as_bool) != Some(true) {
        return Vec::new();
    }
    row.result
        .as_ref()
        .and_then(|r| r.get("report"))
        .and_then(|r| r.get("finding_answers"))
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|v| serde_json::from_value::<FindingAnswer>(v.clone()).ok()).collect())
        .unwrap_or_default()
}

/// What every review round of one task says about one finding (findings of one title are
/// one finding): the rounds that reported it, where it stands, and the round that cleared it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FindingHistory {
    /// Every review round that reported it, oldest first.
    pub rounds: Vec<i64>,
    pub status: FindingStatus,
    /// The first completed round after its last report, which did not report it: the round
    /// that resolved it. Absent while it is open or re-reported.
    pub resolved_round: Option<i64>,
}

/// The status of every finding of a task across its review rounds, by title: the same
/// finding in two rounds is the one the reviewer titled the same (the title the rework
/// answers name too).
///
/// A finding is `open` while the latest completed review still reports it (or none has come
/// since one did), `resolved` from the first completed round after its last report that did
/// not report it, and `re-reported` while it stands after coming back: a round after a
/// rework reported it again. A review round that did not end `done` judged nothing (the
/// workflow waits for a person and runs the review again): it resolves no finding, and a
/// finding it did report counts as reported, never as cleared. So the two findings of
/// 261203-qNPm (rounds 1 and 3, a failed round 2 between them, round 4 clean) are resolved
/// in rounds 3 and 4, not in the round that stopped.
pub fn finding_histories(acts: &[ActivityRow]) -> std::collections::BTreeMap<String, FindingHistory> {
    use std::collections::BTreeMap;
    // Every review row: its round, whether it ended `done`, and where it stands among the rows.
    let reviews: Vec<(i64, bool, usize)> = acts
        .iter()
        .enumerate()
        .filter(|(_, row)| row.kind == "review")
        .enumerate()
        .map(|(n, (at, row))| (row.round.unwrap_or(n as i64 + 1), row.status.as_deref() == Some("done"), at))
        .collect();
    let judged: Vec<i64> = reviews.iter().filter(|(_, done, _)| *done).map(|(round, _, _)| *round).collect();
    let is_rework = |row: &ActivityRow| {
        row.kind == "agent" && row.result.as_ref().and_then(|r| r.get("rework")).and_then(Value::as_bool) == Some(true)
    };
    let at_of = |round: i64| reviews.iter().find(|(r, _, _)| *r == round).map(|(_, _, at)| *at);

    let mut out: BTreeMap<String, FindingHistory> = BTreeMap::new();
    for (round, _, at) in &reviews {
        for f in findings_of_row(&acts[*at]) {
            let rounds = &mut out.entry(f.title.clone()).or_default().rounds;
            if !rounds.contains(round) {
                rounds.push(*round);
            }
        }
    }
    for h in out.values_mut() {
        // The rounds are the review rows' own, in row order; the last report is the latest of them.
        h.rounds.sort_unstable();
        let Some(last) = h.rounds.last().copied() else { continue };
        h.resolved_round = judged.iter().copied().find(|r| *r > last);
        h.status = match h.resolved_round {
            Some(_) => FindingStatus::Resolved,
            // It came back: a rework was asked for after its first report and a round after
            // that reported it again.
            None if h.rounds.len() > 1 => {
                let between = match (h.rounds.first().and_then(|first| at_of(*first)), at_of(last)) {
                    (Some(from), Some(to)) if from < to => acts[from + 1..to].iter().any(is_rework),
                    _ => false,
                };
                if between { FindingStatus::ReReported } else { FindingStatus::Open }
            }
            None => FindingStatus::Open,
        };
    }
    out
}

/// Every review row, oldest first, with each finding's disposition taken from the first
/// rework answer after that review that names the same title, and its status across every
/// round (`finding_histories`).
pub fn review_rounds(acts: &[ActivityRow]) -> Vec<ReviewRoundView> {
    let histories = finding_histories(acts);
    let mut out = Vec::new();
    for (i, row) in acts.iter().enumerate() {
        if row.kind != "review" {
            continue;
        }
        let round = row.round.unwrap_or(out.len() as i64 + 1);
        let status = row.status.clone().unwrap_or_else(|| "unknown".into());
        let findings = findings_of_row(row)
            .into_iter()
            .map(|f| {
                let answer = acts
                    .iter()
                    .skip(i + 1)
                    .filter(|a| a.kind == "agent")
                    .flat_map(answers_of_row)
                    .find(|a| a.title == f.title);
                let history = histories.get(&f.title).cloned().unwrap_or_default();
                ReviewFindingView {
                    round,
                    disposition: answer.as_ref().map(|a| a.disposition.clone()),
                    answer: answer.as_ref().map(|a| a.reason.clone()).filter(|r| !r.trim().is_empty()),
                    finding: f,
                    status: history.status,
                    resolved_round: history.resolved_round,
                    rounds: history.rounds,
                }
            })
            .collect();
        let notes = notes_of_row(row).into_iter().map(|note| ReviewNoteView { round, note }).collect();
        out.push(ReviewRoundView { round, status, findings, notes });
    }
    out
}

/// The task view's `review`: rounds, every finding of every round with its disposition and
/// its status across the rounds, every note, and how many findings of the latest round block
/// now.
pub fn review_view(acts: &[ActivityRow]) -> ReviewView {
    let rounds = review_rounds(acts);
    let blocking_now = rounds.last().map(|r| r.findings.iter().filter(|f| f.finding.blocking).count()).unwrap_or(0);
    ReviewView {
        rounds: rounds.len() as i64,
        findings: rounds.iter().flat_map(|r| r.findings.iter().cloned()).collect(),
        notes: rounds.into_iter().flat_map(|r| r.notes).collect(),
        blocking_now,
    }
}

/// The `review` object as JSON (what `GET /v1/tasks/{id}` returns).
pub fn review_json(acts: &[ActivityRow]) -> Value {
    serde_json::to_value(review_view(acts)).unwrap_or_else(|_| json!({"rounds": 0, "findings": [], "notes": [], "blocking_now": 0}))
}

/// The reviewer role a task was created with, as the activity input carries it.
pub fn reviewer_of(input: &TaskInput) -> Option<&ReviewerRole> {
    input.reviewer.as_ref()
}

/// The note the history carries when the project declares no reviewer role: quickdev skips
/// the review step. `None` when there is a reviewer to run.
pub fn skip_note(input: &TaskInput) -> Option<&'static str> {
    reviewer_of(input).is_none().then_some(crate::types::NO_REVIEWER_NOTE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{FindingStatus, ReviewOut, ReviewVerification};
    use serde_json::json;

    fn finding(blocking: bool, title: &str) -> ReviewFinding {
        ReviewFinding {
            blocking,
            file: "src/lib.rs".into(),
            line: 12,
            title: title.into(),
            detail: format!("{title} detail"),
            spec_quote: "the spec sentence".into(),
            reproduction: "run the test".into(),
        }
    }

    fn note(title: &str) -> ReviewNote {
        ReviewNote {
            file: "src/lib.rs".into(),
            line: 20,
            title: title.into(),
            detail: format!("{title} detail"),
            spec_quote: String::new(),
            reproduction: String::new(),
        }
    }

    fn review(status: &str, findings: Vec<ReviewFinding>) -> ReviewOut {
        ReviewOut { status: status.into(), findings, notes: Vec::new(), report: json!({"summary": "looked at it"}), session: String::new(), token_id: String::new(), activity_id: 0, round: 0 }
    }

    fn review_with_notes(status: &str, findings: Vec<ReviewFinding>, notes: Vec<ReviewNote>) -> ReviewOut {
        ReviewOut { notes, ..review(status, findings) }
    }

    fn row(id: i64, kind: &str, round: i64, status: &str, result: Value) -> ActivityRow {
        ActivityRow {
            id,
            task_id: "t".into(),
            kind: kind.into(),
            round: Some(round),
            started_at: String::new(),
            elapsed_s: Some(1.0),
            tokens: None,
            turns: None,
            status: Some(status.into()),
            result: Some(result),
            attempts: None,
            reason: None,
            attempt: Some(1),
        }
    }

    #[test]
    fn a_blocking_finding_opens_a_rework_round_and_a_second_review() {
        let mut t = ReviewTracker::default();
        assert_eq!(t.record(&review("done", vec![finding(true, "missing test")]), 5), ReviewDecision::Rework);
        assert_eq!((t.rounds, t.rework_rounds, t.blocking()), (1, 1, 1), "one review, one rework round asked for");
        assert_eq!(t.record(&review("done", vec![]), 5), ReviewDecision::Pass, "the second review can pass");
        assert_eq!((t.rounds, t.rework_rounds), (2, 1), "two reviews, still one rework round");
    }

    #[test]
    fn a_red_verification_opens_a_rework_round_and_a_second_verification() {
        let mut t = ReviewTracker::default();
        assert_eq!(t.record_verifications(&["control-tests: test_div".into()], 5), VerificationDecision::Rework);
        assert_eq!(t.rework_rounds, 1, "the red item asked for one rework round");
        assert_eq!(t.record_verifications(&[], 5), VerificationDecision::Green, "the second verification is green");
        assert_eq!(t.rework_rounds, 1, "a green rerun does not ask for another round");
    }

    #[test]
    fn red_verifications_and_review_findings_share_the_one_rework_limit() {
        let mut t = ReviewTracker::default();
        assert_eq!(t.record_verifications(&["control-tests: test_div".into()], 2), VerificationDecision::Rework);
        assert_eq!(t.record(&review("done", vec![finding(true, "still wrong")]), 2), ReviewDecision::Rework);
        assert_eq!(t.rework_rounds, 2, "one red rework and one review rework");
        match t.record_verifications(&["control-tests: test_div".into()], 2) {
            VerificationDecision::Limit { reason } => {
                assert_eq!(reason, "verification still red after 2 rounds: control-tests: test_div");
            }
            other => panic!("expected the limit, got {other:?}"),
        }
    }

    #[test]
    fn a_stub_reviewer_drives_the_whole_loop() {
        // The production loop asks the tracker after each review; a stub sequence stands in
        // for the reviewer activity so the decisions and the number of rounds are visible.
        fn run(sequence: Vec<ReviewOut>, limit: i64) -> (Vec<ReviewDecision>, ReviewTracker) {
            let mut t = ReviewTracker::default();
            let mut decisions = Vec::new();
            for out in sequence {
                let d = t.record(&out, limit);
                let stop = !matches!(d, ReviewDecision::Rework);
                decisions.push(d);
                if stop { break; }
            }
            (decisions, t)
        }
        let (d, t) = run(vec![review("done", vec![finding(true, "first")]), review("done", vec![])], 5);
        assert_eq!(d, vec![ReviewDecision::Rework, ReviewDecision::Pass]);
        assert_eq!((t.rounds, t.rework_rounds), (2, 1), "one rework, two reviews");
        let (d, t) = run(vec![review("done", vec![finding(true, "first")]), review("done", vec![finding(true, "still")])], 1);
        assert_eq!(d.len(), 2);
        assert!(matches!(&d[1], ReviewDecision::Limit { reason } if reason == "review still has blocking findings after 1 rounds"));
        assert_eq!(t.latest[0].title, "still");
        let (d, _) = run(vec![review("failed", vec![])], 5);
        assert!(matches!(d[0], ReviewDecision::Failed { .. }), "a failed review stops for a person");
        let (d, t) = run(vec![review("done", vec![finding(false, "remark")])], 5);
        assert_eq!(d, vec![ReviewDecision::Pass]);
        assert_eq!((t.rounds, t.rework_rounds), (1, 0), "a non-blocking finding does not rework");
    }

    #[test]
    fn a_non_blocking_finding_never_asks_for_rework() {
        let mut t = ReviewTracker::default();
        assert_eq!(t.record(&review("done", vec![finding(false, "a remark")]), 5), ReviewDecision::Pass);
        assert_eq!((t.rounds, t.rework_rounds), (1, 0));
    }

    #[test]
    fn notes_alone_pass_with_the_notes_recorded_and_never_open_a_rework() {
        let mut t = ReviewTracker::default();
        let out = review_with_notes("done", vec![], vec![note("the commit body should name the gate")]);
        assert_eq!(t.record(&out, 5), ReviewDecision::Pass, "a note is not blocking, so the task goes on to approval");
        assert_eq!((t.rounds, t.rework_rounds, t.blocking()), (1, 0, 0));
        assert_eq!(t.latest_notes.len(), 1);
        assert_eq!(t.latest_notes[0].title, "the commit body should name the gate");
        assert!(t.latest.is_empty(), "a note never enters the blocking findings list");
    }

    #[test]
    fn one_blocking_finding_opens_a_rework_even_when_notes_are_present() {
        let mut t = ReviewTracker::default();
        let out = review_with_notes("done", vec![finding(true, "missing test")], vec![note("rename the helper")]);
        assert_eq!(t.record(&out, 5), ReviewDecision::Rework);
        assert_eq!((t.rounds, t.rework_rounds, t.blocking()), (1, 1, 1));
        assert_eq!(t.latest_notes.len(), 1, "the notes are kept with the blocking finding that opened the round");
    }

    #[test]
    fn the_limit_stops_with_the_named_reason_and_keeps_the_findings() {
        let mut t = ReviewTracker::default();
        assert_eq!(t.record(&review("done", vec![finding(true, "still wrong")]), 1), ReviewDecision::Rework);
        let d = t.record(&review("done", vec![finding(true, "still wrong")]), 1);
        match d {
            ReviewDecision::Limit { reason } => assert_eq!(reason, "review still has blocking findings after 1 rounds"),
            other => panic!("expected the limit, got {other:?}"),
        }
        assert_eq!(t.latest.len(), 1);
        assert_eq!(t.latest[0].title, "still wrong");
    }

    #[test]
    fn a_failed_review_stops_for_a_person_with_its_own_words() {
        let mut t = ReviewTracker::default();
        match t.record(&review("failed", vec![]), 5) {
            ReviewDecision::Failed { reason } => assert_eq!(reason, "review ended with status \"failed\": looked at it"),
            other => panic!("expected a failed review, got {other:?}"),
        }
        assert_eq!(t.rework_rounds, 0, "a failed review never reworks");
        let empty = review_failure_reason("blocked", &Value::Null);
        assert_eq!(empty, "review ended with status \"blocked\" without a report");
    }

    /// The provider's 429 during a review (261204's quota): the reason says it was the
    /// provider's usage limit, not the reviewer's doing, and when it resets.
    #[test]
    fn a_review_stopped_by_the_providers_quota_says_so_with_its_reset_time() {
        let report = json!({"summary": "review: http error 429: {\"error\":{\"message\":\"Usage limit reached for 5 hour. Your limit will reset at 2026-12-04 06:26:18\"}}"});
        let reason = review_failure_reason("failed", &report);
        assert_eq!(
            reason,
            "review ended with status \"failed\" (infrastructure: the model provider's usage limit, which resets at 2026-12-04 06:26:18): review: http error 429: {\"error\":{\"message\":\"Usage limit reached for 5 hour. Your limit will reset at 2026-12-04 06:26:18\"}}"
        );
        // The same words on the wait the workflow opens for it.
        let mut out = review("failed", vec![]);
        out.report = report;
        match ReviewTracker::default().record(&out, 5) {
            ReviewDecision::Failed { reason: waited } => assert_eq!(waited, reason),
            other => panic!("a quota-stopped review is a failed review, for a person to continue: {other:?}"),
        }
    }

    #[test]
    fn a_timed_out_review_stops_for_a_person_with_the_named_timeout_reason() {
        let mut t = ReviewTracker::default();
        let out = review("failed", vec![]);
        let out = ReviewOut { report: json!({"summary": "review timed out after 1800 s"}), ..out };
        match t.record(&out, 5) {
            ReviewDecision::Failed { reason } => assert_eq!(reason, "review timed out after 1800 s"),
            other => panic!("expected a failed review, got {other:?}"),
        }
        assert_eq!(t.rework_rounds, 0, "a timeout never reworks and never turns green");
    }

    #[test]
    fn the_rework_brief_carries_the_spec_every_finding_and_the_answers_to_give() {
        let s = rework_spec("original spec", &[finding(true, "missing test"), finding(false, "a remark")]);
        assert!(s.starts_with("original spec"), "{s}");
        assert!(s.contains("1. [blocking] missing test — src/lib.rs:12 — missing test detail"), "{s}");
        assert!(s.contains("2. [non-blocking] a remark"), "{s}");
        assert!(s.contains("finding_answers") && s.contains("\"fixed\"") && s.contains("\"not a problem\""), "{s}");
    }

    #[test]
    fn the_task_view_carries_the_review_with_dispositions_and_blocking_now() {
        let acts = vec![
            row(1, "review", 1, "done", json!({"findings": [finding(true, "missing test")]})),
            row(2, "agent", 2, "done", json!({"rework": true, "report": {"finding_answers": [{"title": "missing test", "disposition": "fixed", "reason": "added it"}]}})),
            row(3, "review", 2, "done", json!({"findings": [finding(false, "a remark")]})),
        ];
        let v = review_view(&acts);
        assert_eq!(v.rounds, 2);
        assert_eq!(v.blocking_now, 0, "the latest review has no blocking finding");
        assert_eq!(v.findings.len(), 2);
        assert_eq!(v.findings[0].disposition.as_deref(), Some("fixed"));
        assert_eq!(v.findings[0].answer.as_deref(), Some("added it"));
        assert_eq!(v.findings[1].disposition, None);
        assert_eq!(v.findings[1].round, 2);
        let j = review_json(&acts);
        assert_eq!(j["rounds"], 2);
        assert_eq!(j["findings"][0]["disposition"], "fixed");
        assert_eq!(j["findings"][0]["title"], "missing test");
        assert!(j["findings"][1]["disposition"].is_null(), "an unanswered finding has no disposition, not a made-up word");
        assert_eq!(j["blocking_now"], 0);
    }

    /// A rework row: the agent's report answers the findings of the review before it.
    fn rework(id: i64, answers: &[(&str, &str)]) -> ActivityRow {
        let answers: Vec<Value> = answers.iter().map(|(title, disposition)| json!({"title": title, "disposition": disposition, "reason": "did it"})).collect();
        row(id, "agent", 2, "done", json!({"rework": true, "report": {"finding_answers": answers}}))
    }

    /// Round 1 blocks on one finding, round 2 (after the rework) is clean: the finding is
    /// resolved in round 2, and nothing blocks now.
    #[test]
    fn a_finding_a_later_clean_round_did_not_report_is_resolved_in_that_round() {
        let acts = vec![
            row(1, "review", 1, "done", json!({"findings": [finding(true, "missing test")]})),
            rework(2, &[("missing test", "fixed")]),
            row(3, "review", 2, "done", json!({"findings": []})),
        ];
        let v = review_view(&acts);
        assert_eq!(v.findings.len(), 1, "one finding, once");
        assert_eq!(v.findings[0].status, FindingStatus::Resolved);
        assert_eq!(v.findings[0].resolved_round, Some(2), "resolved in round 2, the clean round");
        assert_eq!(v.findings[0].rounds, vec![1], "the rounds that reported it");
        assert_eq!(v.findings[0].disposition.as_deref(), Some("fixed"), "the rework's answer stays with it");
        assert_eq!(v.blocking_now, 0, "the latest round's count, as before");
        let j = review_json(&acts);
        assert_eq!(j["findings"][0]["status"], "resolved");
        assert_eq!(j["findings"][0]["resolved_round"], 2);
        assert_eq!(j["findings"][0]["rounds"], json!([1]));
    }

    /// The same finding in rounds 1 and 3: it came back after the rework, so it is
    /// re-reported with both rounds, and it is the latest round's, so it blocks now.
    #[test]
    fn a_finding_that_comes_back_after_a_rework_is_re_reported_with_every_round() {
        let acts = vec![
            row(1, "review", 1, "done", json!({"findings": [finding(true, "still wrong")]})),
            rework(2, &[("still wrong", "fixed")]),
            row(3, "review", 2, "failed", json!({"findings": [], "error": "http error 429"})),
            row(4, "approval", 2, "continued", json!({"decision": "continue"})),
            row(5, "review", 3, "done", json!({"findings": [finding(true, "still wrong")]})),
        ];
        let v = review_view(&acts);
        assert_eq!(v.findings.len(), 2, "the finding is listed once per round that reported it");
        for f in &v.findings {
            assert_eq!(f.status, FindingStatus::ReReported);
            assert_eq!(f.rounds, vec![1, 3], "both rounds are kept");
            assert_eq!(f.resolved_round, None);
        }
        assert_eq!((v.findings[0].round, v.findings[1].round), (1, 3));
        assert_eq!(v.findings[0].disposition.as_deref(), Some("fixed"), "the first report keeps the rework's answer");
        assert_eq!(v.findings[1].disposition, None, "nobody has answered the second report yet");
        assert_eq!(v.blocking_now, 1, "the latest round reports it: it blocks now");
        let j = review_json(&acts);
        assert_eq!(j["findings"][1]["status"], "re-reported");
        assert_eq!(j["findings"][1]["rounds"], json!([1, 3]));
        assert!(j["findings"][1]["resolved_round"].is_null());
    }

    /// The host's case (261203-qNPm): round 1 and round 3 each block on one finding, round 2
    /// stopped before it judged anything, and round 4 is clean: both findings are resolved, by
    /// the completed rounds after them (3 and 4), not by the round that stopped; and the
    /// task waiting for its approval has nothing blocking.
    #[test]
    fn a_round_that_stopped_resolves_nothing_and_the_clean_round_after_it_does() {
        let acts = vec![
            row(1, "review", 1, "done", json!({"findings": [finding(true, "the guard serves any file")]})),
            rework(2, &[("the guard serves any file", "fixed")]),
            row(3, "review", 2, "failed", json!({"findings": []})),
            row(4, "review", 3, "done", json!({"findings": [finding(true, "the cache keeps the old root")]})),
            rework(5, &[("the cache keeps the old root", "fixed")]),
            row(6, "review", 4, "done", json!({"findings": []})),
            row(7, "approval", 4, "", Value::Null),
        ];
        let v = review_view(&acts);
        assert_eq!(v.rounds, 4);
        assert_eq!(v.blocking_now, 0);
        let by_title = |t: &str| v.findings.iter().find(|f| f.finding.title == t).unwrap_or_else(|| panic!("no finding {t:?}"));
        assert_eq!((by_title("the guard serves any file").status, by_title("the guard serves any file").resolved_round), (FindingStatus::Resolved, Some(3)), "round 2 stopped: round 3 is the one that cleared it");
        assert_eq!((by_title("the cache keeps the old root").status, by_title("the cache keeps the old root").resolved_round), (FindingStatus::Resolved, Some(4)));
        assert_eq!(by_title("the guard serves any file").rounds, vec![1]);

        // While the stopped round is the latest one (the task waits to continue it), the
        // finding before it stands: open, not resolved by a round that judged nothing.
        let waiting = &acts[..3];
        let v = review_view(waiting);
        assert_eq!(v.findings[0].status, FindingStatus::Open);
        assert_eq!(v.findings[0].resolved_round, None);
    }

    /// A finding a stopped round reported is reported, not cleared: the review that runs
    /// again after the person continues may report it too, with no rework between the two,
    /// and then it is open with both rounds kept (nothing was asked of the developer).
    #[test]
    fn a_finding_reported_again_without_a_rework_between_is_open_with_both_rounds() {
        let acts = vec![
            row(1, "review", 1, "failed", json!({"findings": [finding(true, "seen before the stop")]})),
            row(2, "approval", 1, "continued", json!({"decision": "continue"})),
            row(3, "review", 2, "done", json!({"findings": [finding(true, "seen before the stop")]})),
        ];
        let v = review_view(&acts);
        assert_eq!(v.findings.len(), 2);
        for f in &v.findings {
            assert_eq!(f.status, FindingStatus::Open, "no rework was asked for between the two reports");
            assert_eq!(f.rounds, vec![1, 2]);
        }
        assert_eq!(v.blocking_now, 1);
    }

    /// A finding reported twice and then cleared is resolved, with both rounds kept; and two
    /// findings of one title in one round are one finding, reported once.
    #[test]
    fn a_re_reported_finding_a_clean_round_clears_is_resolved_and_keeps_its_rounds() {
        let acts = vec![
            row(1, "review", 1, "done", json!({"findings": [finding(true, "back again")]})),
            rework(2, &[("back again", "fixed")]),
            row(3, "review", 2, "done", json!({"findings": [finding(true, "back again")]})),
            rework(4, &[("back again", "fixed")]),
            row(5, "review", 3, "done", json!({"findings": []})),
            // The same title twice in one round.
            row(6, "review", 4, "done", json!({"findings": [finding(false, "a name"), finding(false, "a name")]})),
        ];
        let v = review_view(&acts);
        let back: Vec<&ReviewFindingView> = v.findings.iter().filter(|f| f.finding.title == "back again").collect();
        assert_eq!(back.len(), 2);
        for f in back {
            assert_eq!((f.status.clone(), f.resolved_round, f.rounds.clone()), (FindingStatus::Resolved, Some(3), vec![1, 2]));
        }
        let names: Vec<&ReviewFindingView> = v.findings.iter().filter(|f| f.finding.title == "a name").collect();
        assert_eq!(names.len(), 2, "the view lists every finding the row carries");
        for f in names {
            assert_eq!((f.status.clone(), f.rounds.clone()), (FindingStatus::Open, vec![4]), "one round reported it, once");
        }
        assert_eq!(v.blocking_now, 0, "two notes in the latest round block nothing");
    }

    #[test]
    fn the_task_view_lists_findings_and_notes_separately() {
        let acts = vec![row(1, "review", 1, "done", json!({
            "findings": [finding(true, "missing test")],
            "notes": [{"file": "src/lib.rs", "line": 20, "title": "rename this", "detail": "the old name lies"}]
        }))];
        let v = review_view(&acts);
        assert_eq!((v.rounds, v.blocking_now, v.findings.len(), v.notes.len()), (1, 1, 1, 1));
        assert_eq!(v.notes[0].round, 1);
        assert_eq!(v.notes[0].note.title, "rename this");
        let j = review_json(&acts);
        assert_eq!(j["findings"][0]["title"], "missing test");
        assert_eq!(j["notes"][0]["title"], "rename this");
        assert!(j["notes"][0].get("blocking").is_none(), "a note has no blocking flag to confuse the workflow: {j}");

        let notes_only = vec![row(2, "review", 2, "done", json!({"findings": [], "notes": [{"title": "rename this"}]}))];
        let v = review_view(&notes_only);
        assert_eq!((v.blocking_now, v.findings.len(), v.notes.len()), (0, 0, 1), "notes alone leave nothing blocking");
    }

    fn task_input() -> TaskInput {
        TaskInput {
            task: "t".into(), project: "p".into(), workspace: "/w".into(), title: "t".into(), desc: "d".into(), spec_files: vec![],
            repos: vec![RepoTarget { id: "app".into(), branch: "main".into(), mode: "fast-forward".into(), base_commit: "b".into(), worktree: "/w/app".into() }],
            base_branches: Default::default(), merge_sources: Default::default(), merge_commits: Default::default(),
            verifications: vec![], verification_tools: Default::default(), verification_timeouts: Default::default(), verification_runtimes: Default::default(), history: Value::Null, run_dir: "/r".into(),
            approve: None, role: "developer".into(), role_prompt: String::new(), model: "m".into(), fallback: Vec::new(), thinking: "medium".into(), permission: "workspace-write".into(),
            reviewer: None, rework_limit: 5, review_timeout: None,
            review_stall_s: crate::types::DEFAULT_REVIEW_STALL_S, review_token_budget: crate::types::DEFAULT_REVIEW_TOKEN_BUDGET,
            review_turn_budget: crate::types::DEFAULT_REVIEW_TURN_BUDGET, agent_timeout: None,
            agent_stall_s: crate::types::DEFAULT_AGENT_STALL_S, agent_token_budget: crate::types::DEFAULT_AGENT_TOKEN_BUDGET,
            agent_turn_budget: crate::types::DEFAULT_AGENT_TURN_BUDGET, review_note: None,
            reattach: None,
        }
    }

    #[test]
    fn an_unchanged_tree_still_has_a_review_layout_and_verification_shape() {
        let input = task_input();
        let changed = std::collections::BTreeMap::from([("app".to_owned(), "c".to_owned())]);
        let layout = repository_layout(&input, &changed);
        assert!(layout.contains("app: worktree /w/app, branch main, base b, changed, HEAD c"), "{layout}");
        assert!(!layout.contains("mounted at"), "the reviewer is told the worktree's path and nothing about a mount: {layout}");
        assert_eq!(changed_worktrees(&input, &changed).len(), 1);
        let v = ReviewVerification { item: "tests".into(), verdict: "green".into(), duration_s: 1.5 };
        assert_eq!(v.item, "tests");
    }

    #[test]
    fn a_project_without_a_reviewer_role_skips_the_review_and_the_history_says_so() {
        let mut input = task_input();
        assert_eq!(skip_note(&input), Some(crate::types::NO_REVIEWER_NOTE), "no reviewer role: quickdev skips the step");
        let facts = crate::history::HistoryFacts { task_id: "t".into(), project: "p".into(), close_state: "completed".into(), review_note: skip_note(&input).map(str::to_owned), ..Default::default() };
        let md = crate::history::render_body(&facts, &[]);
        assert!(md.contains("## Review\n\n- no reviewer role; not reviewed"), "{md}");
        input.reviewer = Some(ReviewerRole { id: "reviewer".into(), prompt: "review".into(), model: "m".into(), fallback: Vec::new(), thinking: "medium".into(), permission: "read-only".into(), agent: "pi".into() });
        assert_eq!(skip_note(&input), None, "a declared reviewer is run");
    }

    #[test]
    fn transient_review_infra_classification_covers_provider_and_gateway_failures_only() {
        let text = |s: &str| is_transient_review_infra_text(s);
        for good in [
            "review: http error 503: {\"error\":{\"code\":\"upstream_rate_limited\"}}",
            "review: http error 502: Bad Gateway",
            "http error 504: Gateway Timeout",
            "upstream_rate_limited",
            "workspace_billing_unavailable",
            "workspace_billing",
            "database_unavailable",
            "database unavailable right now",
            "infrastructure failure (503): review ended with status \"failed\": review: http error 503: model service down",
            "review: error sending request for url (https://gateway/v1): operation timed out",
            "transport timeout after 60s",
            "status code 503 upstream unavailable",
        ] {
            assert!(text(good), "should classify as transient infra: {good}");
        }
        for bad in [
            "stalled for 300 s: no model call or tool result",
            "review timed out after 1800 s",
            "stopped by a person",
            "review: The reviewer ended without a valid review_report. Last assistant text: http 503 upstream_rate_limited",
            "review: http error 429: usage limit reached; resets at 20:00Z",
            "http error 400: invalid request (code 5032 in message)",
            "http error 429: rate limit, retry after 5s",
            "blocking findings reported: 2",
        ] {
            assert!(!text(bad), "must not classify as transient infra: {bad}");
        }

        assert!(is_transient_review_infra("failed", &json!({"summary": "review: http error 503: upstream_rate_limited"})));
        assert!(is_transient_review_infra("failed", &json!({"summary": "x", "error": "database_unavailable"})));
        assert!(!is_transient_review_infra("done", &json!({"summary": "review: http error 503"})));
        assert!(!is_transient_review_infra("failed", &json!({"summary": "review: http error 503", "wait_reason": "stalled for 60 s"})));
        assert!(!is_transient_review_infra("failed", &json!({"summary": "The reviewer ended without a valid review_report."})));
    }

    #[test]
    fn person_stop_report_yields_to_a_person_not_infra_retry() {
        let report = person_stop_report();
        assert!(!is_transient_review_infra("failed", &report));
        assert!(!crate::types::stop_cause("failed", &report).class.is_infrastructure());
        assert_eq!(report["wait_reason"], json!("stopped by a person"));
    }

    #[test]
    fn review_infra_backoff_schedule_is_exponential_and_capped() {
        let got: Vec<u64> = (0..7).map(review_infra_backoff_secs).collect();
        assert_eq!(got, vec![60, 120, 240, 480, 600, 600, 600]);
    }

    #[test]
    fn review_infra_retry_plan_is_bounded_and_respects_activity_budget() {
        assert_eq!(review_infra_retry_plan(0, None, 0, None), Some((60, None)));
        assert_eq!(review_infra_retry_plan(1, Some(900), 10, None), Some((120, Some(900))));
        assert_eq!(review_infra_retry_plan(MAX_REVIEW_INFRA_RETRIES, None, 0, None), None);
        assert_eq!(review_infra_retry_plan(0, Some(600), 0, Some(720)), Some((60, Some(600))));
        assert_eq!(review_infra_retry_plan(0, Some(600), 560, Some(720)), None, "too little activity budget left after backoff");
        let plan = review_infra_retry_plan(1, Some(600), 200, Some(720)).expect("fits");
        assert_eq!(plan.0, 120);
        assert!(plan.1.unwrap() < 600, "attempt timeout is clamped to remaining activity budget: {plan:?}");
    }
}
