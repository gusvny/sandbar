//! The reviewer's findings on a task, as plain decisions: the header line ("Reviewer: 2
//! blocking · 3 notes · round 2"), which findings are the review's current state and which
//! are an earlier round's history (a later review resolved them, or they came back and their
//! latest report is the current one), whether a task waits for a person because the review
//! still blocks after its limit, and how a blocked agent's reason becomes a list of
//! questions rather than one long line.

use crate::strings;
use serde::Deserialize;
use serde_json::Value;

/// One finding of the review step (`task.review.findings[]`): what the reviewer said in one
/// round, what the rework answered, and where the finding stands across the rounds.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub struct Finding {
    /// It must be fixed before the task can land.
    #[serde(default)]
    pub blocking: bool,
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub line: Option<i64>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub detail: String,
    /// The sentence of the spec the finding is held against.
    #[serde(default)]
    pub spec_quote: String,
    #[serde(default)]
    pub reproduction: String,
    /// What rework answered (`fixed`, `wontfix`…), when the agent answered it.
    #[serde(default)]
    pub disposition: Option<String>,
    #[serde(default)]
    pub answer: Option<String>,
    /// The review round that reported it.
    #[serde(default)]
    pub round: i64,
    /// Every review round that reported a finding of this title, oldest first.
    #[serde(default)]
    pub rounds: Vec<i64>,
    /// `open`, `re-reported` or `resolved`: where it stands across the rounds, as the control
    /// plane computes it. Absent on an older control plane, which clears nothing: read as open.
    #[serde(default)]
    pub status: Option<String>,
    /// The completed review round that did not report it again, when one did.
    #[serde(default)]
    pub resolved_round: Option<i64>,
}

/// The control plane's words for where a finding stands across the rounds.
pub const OPEN: &str = "open";
pub const RESOLVED: &str = "resolved";
pub const RE_REPORTED: &str = "re-reported";

/// Whether a rework answered the finding.
pub fn answered(f: &Finding) -> bool {
    f.disposition.as_deref().is_some_and(|d| !d.is_empty())
}

impl Finding {
    /// A completed review round after its last report did not report it again.
    pub fn resolved(&self) -> bool {
        self.status.as_deref() == Some(RESOLVED)
    }

    /// It stands after coming back: a round after a rework reported it again.
    pub fn re_reported(&self) -> bool {
        self.status.as_deref() == Some(RE_REPORTED)
    }

    /// Whether this is the finding's latest word, the last round that reported it: an
    /// earlier report of a finding that came back is history too.
    pub fn latest(&self) -> bool {
        self.rounds.last().is_none_or(|r| *r == self.round)
    }

    /// Whether the finding is part of the review's current state: no completed round cleared
    /// it, and this is its latest report. Everything else is an earlier round's.
    pub fn current(&self) -> bool {
        !self.resolved() && self.latest()
    }

    /// The round to name with its status: the one that resolved it, or the latest one that
    /// reported it.
    pub fn status_round(&self) -> i64 {
        self.resolved_round.or_else(|| self.rounds.last().copied()).unwrap_or(self.round)
    }
}

/// The review step of a task, as `GET /v1/tasks/{id}` carries it.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub struct Review {
    #[serde(default)]
    pub rounds: i64,
    #[serde(default)]
    pub blocking_now: i64,
    /// The rework rounds allowed before a blocking review is handed to a person, when the
    /// review says it.
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub findings: Vec<Finding>,
    #[serde(default)]
    pub notes: Vec<Note>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub struct Note {
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub line: Option<i64>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub spec_quote: String,
    #[serde(default)]
    pub reproduction: String,
    #[serde(default)]
    pub round: i64,
}

impl Note {
    pub fn headline(&self) -> &str {
        if !self.title.trim().is_empty() {
            return &self.title;
        }
        self.detail.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("")
    }

    pub fn where_(&self) -> String {
        match self.line {
            Some(l) if l > 0 => format!("{}:{}", self.file, l),
            _ => self.file.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RoundRecord<'a> {
    pub round: i64,
    pub status: Option<String>,
    pub blocking: usize,
    pub non_blocking: usize,
    pub findings: Vec<&'a Finding>,
    pub notes: Vec<&'a Note>,
    pub requests: Option<i64>,
    pub elapsed_s: Option<f64>,
    pub summary: String,
    pub started_at: Option<String>,
    pub reason: Option<String>,
}

impl<'a> RoundRecord<'a> {
    fn empty(round: i64) -> RoundRecord<'a> {
        RoundRecord { round, status: None, blocking: 0, non_blocking: 0, findings: Vec::new(), notes: Vec::new(), requests: None, elapsed_s: None, summary: String::new(), started_at: None, reason: None }
    }

    pub fn finished(&self) -> bool {
        self.status.as_deref().is_some_and(|s| s.trim() == "done")
    }

    pub fn runs(&self) -> bool {
        self.status.as_deref().is_none_or(|s| s.trim().is_empty()) && self.started_at.is_some()
    }

    pub fn stopped(&self) -> bool {
        self.status.as_deref().is_some_and(|s| !s.trim().is_empty() && s.trim() != "done")
    }

    pub fn since(&self) -> Option<String> {
        let since = strings::clock(self.started_at.as_deref()?);
        (!since.is_empty()).then_some(since)
    }

    pub fn elapsed(&self, now_ms: i64) -> Option<f64> {
        self.elapsed_s.or_else(|| {
            let started = chrono::DateTime::parse_from_rfc3339(self.started_at.as_deref()?).ok()?.timestamp_millis();
            Some(((now_ms - started).max(0) as f64) / 1000.0)
        })
    }

    pub fn stopped_why(&self) -> Option<String> {
        let said = self.reason.as_deref().map(str::trim).filter(|r| !r.is_empty()).unwrap_or(self.summary.trim());
        (!said.is_empty()).then(|| strings::tf("review.record.stopped_why", &[("reason", said)]))
    }

    pub fn nothing_found(&self) -> bool {
        self.findings.is_empty() && self.notes.is_empty()
    }
}

pub fn record<'a>(review: &'a Review, activities: &[crate::model::Activity]) -> Vec<RoundRecord<'a>> {
    let rows: Vec<&crate::model::Activity> = activities.iter().filter(|a| a.kind == "review").collect();
    let mut rounds: Vec<RoundRecord<'a>> = Vec::new();
    if rows.is_empty() {
        for n in 1..=review.rounds.max(0) {
            rounds.push(RoundRecord::empty(n));
        }
    } else {
        for (n, row) in rows.iter().enumerate() {
            rounds.push(RoundRecord {
                round: row.round.unwrap_or(n as i64 + 1),
                status: row.status.clone(),
                requests: row.turns,
                elapsed_s: row.elapsed_s,
                summary: closing_words(row),
                started_at: Some(row.started_at.clone()),
                reason: crate::timeline::row_reason(row),
                ..RoundRecord::empty(0)
            });
        }
    }
    for named in review.findings.iter().map(|f| f.round).chain(review.notes.iter().map(|n| n.round)).filter(|n| *n > 0) {
        if !rounds.iter().any(|r| r.round == named) {
            rounds.push(RoundRecord::empty(named));
        }
    }
    rounds.sort_by_key(|r| r.round);
    for r in &mut rounds {
        r.findings = review.findings.iter().filter(|f| f.round == r.round).collect();
        r.notes = review.notes.iter().filter(|n| n.round == r.round).collect();
        r.blocking = r.findings.iter().filter(|f| f.blocking).count();
        r.non_blocking = r.findings.len() - r.blocking + r.notes.len();
    }
    rounds
}

fn closing_words(row: &crate::model::Activity) -> String {
    let result = row.result.as_ref();
    let said = result
        .and_then(|r| r.get("report"))
        .and_then(|r| r.get("summary").or_else(|| r.get("error")))
        .and_then(Value::as_str)
        .or_else(|| result.and_then(|r| r.get("error")).and_then(Value::as_str))
        .or(row.reason.as_deref())
        .unwrap_or("");
    said.trim().to_owned()
}

pub fn round_status(status: &str) -> String {
    match status.trim() {
        "done" => strings::t("step.done").to_owned(),
        "failed" | "error" | "blocked" => strings::t("step.stopped").to_owned(),
        "" => strings::t("step.running").to_owned(),
        other => other.to_owned(),
    }
}

pub fn record_status(f: &Finding) -> String {
    if f.resolved() {
        return strings::tf("review.status.resolved", &[("n", &f.status_round().max(0).to_string())]);
    }
    if f.re_reported() {
        return strings::tf("review.status.rereported", &[("n", &f.status_round().max(0).to_string())]);
    }
    strings::t("review.status.open").to_owned()
}

pub fn answer_words(f: &Finding) -> Option<String> {
    let disposition = f.disposition.as_deref().map(str::trim).filter(|d| !d.is_empty())?;
    let mut words = strings::tf(answer_string_id(disposition), &[("answer", disposition)]);
    if let Some(reason) = f.answer.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
        words.push_str(": ");
        words.push_str(reason);
    }
    Some(words)
}

/// The counts of a review for its header line.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tally {
    pub blocking: usize,
    pub notes: usize,
    pub rounds: i64,
}

/// The string table id for what rework answered a finding: the spec's two answers
/// (`fixed`, `not a problem`) and the older `wontfix`/`kept` have their own words; any
/// other answer is shown as the agent wrote it.
pub fn answer_string_id(disposition: &str) -> &'static str {
    match disposition {
        "fixed" => "review.answer_fixed",
        "wontfix" | "kept" => "review.answer_wontfix",
        "not a problem" => "review.answer_not_a_problem",
        _ => "review.answer_other",
    }
}

impl Review {
    /// The review's current state: the latest word on every finding no completed round
    /// cleared, by its index in the list, the latest round's findings first. A finding of an
    /// earlier round that the next completed review did not report again is not in it.
    pub fn current(&self) -> Vec<(usize, &Finding)> {
        let mut out: Vec<(usize, &Finding)> = self.findings.iter().enumerate().filter(|(_, f)| f.current()).collect();
        out.sort_by(|(_, a), (_, b)| b.round.cmp(&a.round));
        out
    }

    /// Earlier rounds' findings: every report that is not the current state (a resolved
    /// finding, or an earlier report of one that came back), by its index, in the order
    /// reported. They are history: never a blocker.
    pub fn earlier(&self) -> Vec<(usize, &Finding)> {
        self.findings.iter().enumerate().filter(|(_, f)| !f.current()).collect()
    }

    /// The current state in two: the findings that block now (blocking, and no rework has
    /// answered them), and the rest, the notes.
    pub fn current_split(&self) -> (Vec<(usize, &Finding)>, Vec<(usize, &Finding)>) {
        let mut blocking = Vec::new();
        let mut rest = Vec::new();
        for (i, f) in self.current() {
            if f.blocking && !answered(f) {
                blocking.push((i, f));
            } else {
                rest.push((i, f));
            }
        }
        (blocking, rest)
    }

    /// The findings that block now: the current ones a rework has not answered.
    pub fn open_blocking(&self) -> Vec<&Finding> {
        self.current_split().0.into_iter().map(|(_, f)| f).collect()
    }

    /// The counts of the current state for its header line.
    pub fn tally(&self) -> Tally {
        let (blocking, rest) = self.current_split();
        Tally { blocking: blocking.len(), notes: rest.len(), rounds: self.rounds }
    }

    /// Whether the review still has blocking findings: the server's `blocking_now` (the
    /// latest round's count) when it says so, else what the current findings show. An earlier
    /// round's finding never counts: the later review that did not report it cleared it.
    pub fn has_blocking(&self) -> bool {
        self.blocking_now > 0 || !self.open_blocking().is_empty()
    }
}

/// Where a finding is: `path:line`, or the path alone, or nothing.
pub fn where_(f: &Finding) -> String {
    match f.line {
        Some(l) if l > 0 => format!("{}:{}", f.file, l),
        _ => f.file.clone(),
    }
}

/// A finding's one line: its title, or its first detail line when the title is empty.
pub fn headline(f: &Finding) -> &str {
    if !f.title.trim().is_empty() {
        return &f.title;
    }
    f.detail.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("")
}

/// The words of the earlier rounds' fold, joined by the view with a dot: "Earlier rounds",
/// then how many of them a later review resolved and how many came back after a rework,
/// each said only when it is not zero.
pub fn earlier_parts(earlier: &[&Finding]) -> Vec<String> {
    let mut parts = vec![strings::t("review.earlier").to_owned()];
    let resolved = earlier.iter().filter(|f| f.resolved()).count();
    let re_reported = earlier.iter().filter(|f| f.re_reported()).count();
    if resolved > 0 {
        parts.push(strings::tf("review.n_resolved", &[("n", &resolved.to_string())]));
    }
    if re_reported > 0 {
        parts.push(strings::tf("review.n_rereported", &[("n", &re_reported.to_string())]));
    }
    parts
}

/// Where a finding of an earlier round stands, in words: the round that resolved it, the
/// latest one that reported it when it came back, or its own round when the control plane
/// says nothing more (nothing at all when it names no round either).
pub fn status_line(f: &Finding) -> String {
    if f.resolved() {
        return strings::tf("review.status.resolved", &[("n", &f.status_round().max(0).to_string())]);
    }
    if f.re_reported() {
        return strings::tf("review.status.rereported", &[("n", &f.status_round().max(0).to_string())]);
    }
    if f.round <= 0 {
        return String::new();
    }
    strings::count("review.n_rounds", f.round as u64, "round", "rounds")
}

/// The header line of the Review block.
pub fn header_line(r: &Review) -> String {
    let t = r.tally();
    if r.findings.is_empty() {
        return strings::t("review.none").to_owned();
    }
    let mut parts = Vec::new();
    if t.blocking > 0 {
        parts.push(strings::count("review.n_blocking", t.blocking as u64, "blocking", "blocking"));
    }
    if t.notes > 0 {
        parts.push(strings::count("review.n_notes", t.notes as u64, "note", "notes"));
    }
    if t.rounds > 0 {
        parts.push(strings::count("review.n_rounds", t.rounds as u64, "round", "rounds"));
    }
    format!("{}: {}", strings::t("review.title"), parts.join(" · "))
}

/// The sentence that says a task waits for a person because the review still blocks after
/// the rework limit; `None` when that is not why it waits. The limit comes from the
/// project file (`workflows.<key>.rework_limit`); a task without a review or without
/// blocking findings does not get the sentence.
/// Whether a waiting task waits because the review still blocks: it waits for a person and
/// the review has blocking findings no rework answered. (The spec: after the rework limit
/// the review's blocking findings are handed to a person, a hard stop.)
pub fn waits_on_review(task: &crate::model::Task, r: &Review) -> bool {
    task.approval.as_ref().is_some_and(|a| a.waiting) && r.has_blocking()
}

/// The limit of rework rounds, when the review says it (`limit`) or the project's workflow
/// declares one (`rework_limit`).
pub fn rework_limit(r: &Review, project: &crate::model::Project, workflow: &str) -> Option<i64> {
    if r.limit.is_some() {
        return r.limit;
    }
    let wf = project.project.get("workflows")?.get(workflow)?;
    wf.get("rework_limit").or_else(|| wf.get("max_rounds")).and_then(Value::as_i64)
}

/// A blocked agent's reason as a list: one item per non-blank line, each with its
/// marker (a bullet, a number) stripped. A line indented deeper than the item before it
/// continues that item. Blank lines and pure decoration are dropped.
pub fn questions(reason: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut item_indent: usize = 0;
    for raw in reason.lines() {
        if raw.trim().is_empty() {
            continue;
        }
        let indent = raw.len() - raw.trim_start().len();
        let (text, marked) = strip_marker(raw.trim());
        if text.is_empty() {
            continue;
        }
        if !marked && !out.is_empty() && indent > item_indent {
            let last = out.last_mut().expect("checked non-empty");
            last.push(' ');
            last.push_str(text);
            continue;
        }
        item_indent = indent;
        out.push(text.to_owned());
    }
    out
}

/// Why a task waits on a person because its agent stopped: what the agent said, and the
/// questions it left. The control plane's reason is `run_agent ended with status
/// "<status>": <summary>` then `Open questions:` and one `- <question>` per line; an
/// older or free-form reason is read as a summary line and a list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentWait {
    pub summary: String,
    pub questions: Vec<String>,
}

pub fn agent_wait(reason: &str) -> AgentWait {
    let mut lines = reason.lines().map(str::trim_end).skip_while(|l| l.trim().is_empty());
    let Some(first) = lines.next() else { return AgentWait::default() };
    let summary = first.trim().strip_prefix("run_agent ended with status ").and_then(|rest| rest.split_once(": ")).map(|(_, s)| s.trim()).filter(|s| !s.is_empty()).map(str::to_owned).unwrap_or_else(|| first.trim().to_owned());
    let mut questions: Vec<String> = Vec::new();
    let mut in_list = false;
    for raw in lines {
        let t = raw.trim();
        if t == "Open questions:" {
            in_list = true;
            continue;
        }
        if !in_list {
            continue;
        }
        let (text, marked) = strip_marker(t);
        if text.is_empty() {
            continue;
        }
        if marked || questions.is_empty() {
            questions.push(text.to_owned());
        } else {
            questions.last_mut().expect("checked non-empty").push(' ');
            questions.last_mut().expect("checked non-empty").push_str(text);
        }
    }
    if !in_list {
        // No "Open questions:" part: the lines after the first are the list, as before.
        let all = crate::review::questions(reason);
        return AgentWait { summary: all.first().cloned().unwrap_or_default(), questions: all.into_iter().skip(1).collect() };
    }
    AgentWait { summary, questions }
}

/// A line without its list marker (`- `, `* `, `• `, `1. `, `2) `): the text and whether
/// a marker was there.
fn strip_marker(l: &str) -> (&str, bool) {
    for m in ["- ", "* ", "• ", "· ", "› ", "-", "*", "•", "·", "›"] {
        if let Some(rest) = l.strip_prefix(m) {
            return (rest.trim(), true);
        }
    }
    let digits = l.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && digits <= 2 {
        let after = &l[digits..];
        if let Some(rest) = after.strip_prefix(". ").or_else(|| after.strip_prefix(") ")) {
            return (rest.trim(), true);
        }
    }
    (l, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(blocking: bool, title: &str, disposition: Option<&str>) -> Finding {
        Finding { blocking, file: "ui/src/x.rs".into(), line: Some(42), title: title.into(), detail: "d".into(), spec_quote: "q".into(), reproduction: "r".into(), disposition: disposition.map(str::to_owned), ..Default::default() }
    }

    /// A finding as the control plane lists it: reported in `round`, every round of it in
    /// `rounds`, and where it stands (`status`, with the round that resolved it).
    fn reported(blocking: bool, title: &str, round: i64, rounds: &[i64], status: &str, resolved_round: Option<i64>, disposition: Option<&str>) -> Finding {
        Finding { round, rounds: rounds.to_vec(), status: Some(status.into()), resolved_round, ..f(blocking, title, disposition) }
    }

    /// The host's case (261203-qNPm): round 1 and round 3 each blocked on one finding, the
    /// rework fixed both, round 4 is clean and the task waits for its approval. Nothing blocks
    /// now: both findings are history, and the band says so.
    #[test]
    fn findings_a_later_review_cleared_are_history_and_never_block() {
        let r = Review {
            limit: None,
            rounds: 4,
            blocking_now: 0,
            findings: vec![
                reported(true, "the guard serves any file", 1, &[1], "resolved", Some(3), Some("fixed")),
                reported(false, "rename the helper", 1, &[1], "resolved", Some(3), None),
                reported(true, "the cache keeps the old root", 3, &[3], "resolved", Some(4), Some("fixed")),
            ],
            notes: Vec::new(),
        };
        assert!(r.current().is_empty(), "nothing is the review's current state");
        assert_eq!(r.earlier().iter().map(|(i, _)| *i).collect::<Vec<_>>(), vec![0, 1, 2], "every finding is an earlier round's");
        assert!(r.open_blocking().is_empty(), "a finding a later review cleared blocks nothing");
        assert!(!r.has_blocking(), "the band says no blocking");
        assert_eq!(r.tally(), Tally { blocking: 0, notes: 0, rounds: 4 }, "the header counts only the current ones");
        let earlier: Vec<&Finding> = r.earlier().iter().map(|(_, f)| *f).collect();
        assert_eq!(earlier_parts(&earlier), vec!["Earlier rounds", "resolved 3"]);
        assert_eq!(status_line(&r.findings[0]), "resolved in round 3");
        assert_eq!(status_line(&r.findings[2]), "resolved in round 4");

        // Round 1 blocking, round 2 clean: resolved in round 2, and the band says no blocking.
        let r = Review { limit: None, rounds: 2, blocking_now: 0, findings: vec![reported(true, "missing test", 1, &[1], "resolved", Some(2), Some("fixed"))], notes: Vec::new() };
        assert!(!r.has_blocking());
        assert_eq!(earlier_parts(&[&r.findings[0]]), vec!["Earlier rounds", "resolved 1"]);
        assert_eq!(status_line(&r.findings[0]), "resolved in round 2");
    }

    /// The same finding in rounds 1 and 3: it came back after the rework. Its latest report
    /// is the current state and blocks; its first report is history, saying it came back.
    #[test]
    fn a_finding_that_came_back_is_current_once_and_its_first_report_is_folded() {
        let r = Review {
            limit: None,
            rounds: 3,
            blocking_now: 1,
            findings: vec![
                reported(true, "still wrong", 1, &[1, 3], "re-reported", None, Some("fixed")),
                reported(false, "a remark", 3, &[3], "open", None, None),
                reported(true, "still wrong", 3, &[1, 3], "re-reported", None, None),
            ],
            notes: Vec::new(),
        };
        assert_eq!(r.current().iter().map(|(i, _)| *i).collect::<Vec<_>>(), vec![1, 2], "the latest round's findings, in their order");
        assert_eq!(r.earlier().iter().map(|(i, _)| *i).collect::<Vec<_>>(), vec![0], "the first report of the finding that came back");
        assert!(r.has_blocking(), "the latest round reports it: it blocks now");
        assert_eq!(r.tally(), Tally { blocking: 1, notes: 1, rounds: 3 });
        let earlier: Vec<&Finding> = r.earlier().iter().map(|(_, f)| *f).collect();
        assert_eq!(earlier_parts(&earlier), vec!["Earlier rounds", "re-reported 1"]);
        assert_eq!(status_line(&r.findings[0]), "re-reported in round 3");
    }

    /// The fold's words count the resolved and the re-reported separately: "Earlier rounds ·
    /// resolved 2 · re-reported 1".
    #[test]
    fn the_fold_counts_the_resolved_and_the_re_reported() {
        let r = Review {
            limit: None,
            rounds: 4,
            blocking_now: 1,
            findings: vec![
                reported(true, "one", 1, &[1], "resolved", Some(2), None),
                reported(true, "two", 1, &[1], "resolved", Some(2), None),
                reported(true, "back", 1, &[1, 3], "re-reported", None, None),
                reported(true, "back", 3, &[1, 3], "re-reported", None, None),
            ],
            notes: Vec::new(),
        };
        let earlier: Vec<&Finding> = r.earlier().iter().map(|(_, f)| *f).collect();
        assert_eq!(earlier_parts(&earlier).join(" · "), "Earlier rounds · resolved 2 · re-reported 1");
        assert_eq!(status_line(&r.findings[2]), "re-reported in round 3");
        assert_eq!(r.current().iter().map(|(i, _)| *i).collect::<Vec<_>>(), vec![3]);
    }

    /// A review round that stopped is the latest round with whatever it reported: its
    /// findings come first, then the finding of the completed round before it that nothing
    /// has cleared. Both are current.
    #[test]
    fn the_latest_round_comes_first_when_more_than_one_round_still_stands() {
        let r = Review {
            limit: None,
            rounds: 2,
            blocking_now: 1,
            findings: vec![
                reported(true, "before the stop", 1, &[1], "open", None, Some("fixed")),
                reported(true, "seen before the stop", 2, &[2], "open", None, None),
            ],
            notes: Vec::new(),
        };
        assert_eq!(r.current().iter().map(|(i, _)| *i).collect::<Vec<_>>(), vec![1, 0], "round 2, then round 1");
        assert_eq!(r.open_blocking().iter().map(|f| f.title.as_str()).collect::<Vec<_>>(), vec!["seen before the stop"], "the answered one is a note");
        assert!(r.earlier().is_empty());
    }

    /// A control plane that says nothing of status (an older one) clears nothing: every
    /// finding is the current state, as it always was.
    #[test]
    fn findings_without_a_status_are_current() {
        let r = Review { limit: None, rounds: 2, blocking_now: 0, findings: vec![f(true, "a", None), f(false, "b", None)], notes: Vec::new() };
        assert_eq!(r.current().len(), 2);
        assert!(r.earlier().is_empty());
        assert!(r.has_blocking());
        assert_eq!(status_line(&r.findings[0]), "", "a finding with no status and no round has nothing to say");
        assert_eq!(status_line(&Finding { round: 2, ..f(false, "b", None) }), "round 2", "…and one with a round says it");
    }

    #[test]
    fn the_answers_the_agent_gives_have_plain_words() {
        // The dispositions of a real review (task 261201-Anb8).
        assert_eq!(answer_string_id("fixed"), "review.answer_fixed");
        assert_eq!(answer_string_id("not a problem"), "review.answer_not_a_problem");
        assert_eq!(answer_string_id("wontfix"), "review.answer_wontfix");
        assert_eq!(answer_string_id("Kept"), "review.answer_other", "unknown: shown as written");
    }

    #[test]
    fn the_header_counts_blocking_and_notes_and_the_round() {
        let r = Review { limit: None, rounds: 2, blocking_now: 1, findings: vec![f(true, "a", None), f(true, "b", Some("fixed")), f(false, "c", None), f(false, "d", None), f(false, "e", None)], notes: Vec::new() };
        assert_eq!(r.open_blocking().len(), 1);
        // The notes are what the card folds under its header: the non-blocking findings and
        // the blocking one a rework answered.
        assert_eq!(r.tally(), Tally { blocking: 1, notes: 4, rounds: 2 });
        assert_eq!(header_line(&r), "Reviewer: 1 blocking · 4 notes · round 2");
        let r2 = Review { limit: None, rounds: 3, blocking_now: 2, findings: vec![f(true, "a", None), f(true, "b", None)], notes: Vec::new() };
        assert_eq!(header_line(&r2), "Reviewer: 2 blocking · round 3");
        let r3 = Review::default();
        assert_eq!(header_line(&r3), "Reviewer: no findings");
        assert!(!r3.has_blocking());
        // the server's count wins when the findings are not listed
        assert!(Review { blocking_now: 1, ..Default::default() }.has_blocking());
        assert_eq!(where_(&f(true, "a", None)), "ui/src/x.rs:42");
        assert_eq!(where_(&Finding { line: Some(0), ..f(true, "a", None) }), "ui/src/x.rs");
        assert_eq!(headline(&Finding { title: "  ".into(), detail: "\nfirst line\nsecond".into(), ..f(true, "a", None) }), "first line");
    }

    #[test]
    fn a_waiting_task_with_blocking_findings_waits_on_the_review() {
        let r = Review { limit: None, rounds: 3, blocking_now: 1, findings: vec![f(true, "a", None)], notes: Vec::new() };
        let mut task: crate::model::Task = serde_json::from_str(r#"{"id":"t","state":"awaiting_ruling","approval":{"waiting":true}}"#).unwrap();
        assert!(waits_on_review(&task, &r));
        task.approval = Some(crate::model::Approval { waiting: false, ..Default::default() });
        assert!(!waits_on_review(&task, &r), "not waiting: not on the review");
        let ok = Review { limit: None, rounds: 3, blocking_now: 0, findings: vec![f(true, "a", Some("fixed"))], notes: Vec::new() };
        task.approval = Some(crate::model::Approval { waiting: true, ..Default::default() });
        assert!(!waits_on_review(&task, &ok), "everything answered: the person is asked to approve, not to arbitrate");
        let p: crate::model::Project = serde_json::from_str(r#"{"id":"p","project":{"workflows":{"quickdev":{"definition":"builtin.quickdev","approve":"landing","rework_limit":3},"record":{"definition":"builtin.land-only"}}}}"#).unwrap();
        assert_eq!(rework_limit(&Review { limit: Some(2), ..r.clone() }, &p, "record"), Some(2), "the review's own limit wins");
        assert_eq!(rework_limit(&r, &p, "quickdev"), Some(3));
        assert_eq!(rework_limit(&r, &p, "record"), None);
        assert_eq!(rework_limit(&r, &p, "nope"), None);
    }

    #[test]
    fn a_reason_becomes_a_list_of_questions() {
        let reason = "I need a decision before going on.\n\n1. Should the title truncate or wrap?\n2. Is the accent colour the project's or the app's?\n- Which endpoint: /v1/models or the session's list?\n\nNothing else blocks.";
        assert_eq!(questions(reason), vec!["I need a decision before going on.", "Should the title truncate or wrap?", "Is the accent colour the project's or the app's?", "Which endpoint: /v1/models or the session's list?", "Nothing else blocks."]);
        assert_eq!(questions("Just one line."), vec!["Just one line."]);
        assert!(questions("").is_empty());
        // a wrapped item continues until the next marker
        assert_eq!(questions("- First question\n  continues here\n- Second"), vec!["First question continues here", "Second"]);
        assert_eq!(questions("• bullet one\n• bullet two"), vec!["bullet one", "bullet two"]);
        assert_eq!(questions("1) numbered\n2. also"), vec!["numbered", "also"]);
        assert!(questions("- ").is_empty(), "a bare marker is nothing");
    }

    #[test]
    fn a_blocked_agents_reason_is_its_summary_and_its_questions() {
        // The control plane's text (control/src/workflow.rs, agent_report_reason).
        let reason = "run_agent ended with status \"blocked\": Implemented the change but could not reach the knowledge repository.\nOpen questions:\n- Should the knowledge edit be done by someone with access?\n- Is the second question preserved?";
        let w = agent_wait(reason);
        assert_eq!(w.summary, "Implemented the change but could not reach the knowledge repository.");
        assert_eq!(w.questions, vec!["Should the knowledge edit be done by someone with access?", "Is the second question preserved?"]);
        // Without questions: the summary alone, no "Open questions" decoration.
        let w = agent_wait("run_agent ended with status \"blocked\": Stopped.\nOpen questions:\n- ");
        assert_eq!(w, AgentWait { summary: "Stopped.".into(), questions: vec![] });
        // A report without a summary.
        assert_eq!(agent_wait("run_agent ended with status \"blocked\" without a report").summary, "run_agent ended with status \"blocked\" without a report");
        // The control plane's words for a blocked round without the status prefix: the
        // summary line, then the label and one line per question (control/src/types.rs,
        // report_words_with_questions). The questions are the reason's, and they are read.
        let w = agent_wait("Needs a decision.\nOpen questions:\n- Truncate or wrap?");
        assert_eq!(w, AgentWait { summary: "Needs a decision.".into(), questions: vec!["Truncate or wrap?".into()] });
        // The older free form: the first line, then the list.
        let w = agent_wait("I need two decisions before going on.\n\n1. Should the row be 56 px for every font size?\n2. Is the super agent's row taller than the others?\n- Which mock shows the 150 px sidebar?");
        assert_eq!(w.summary, "I need two decisions before going on.");
        assert_eq!(w.questions.len(), 3);
        assert_eq!(agent_wait(""), AgentWait::default());
    }

    #[test]
    fn the_record_lists_every_round_with_its_verdict_findings_notes_and_figures() {
        let v: Review = serde_json::from_str(
            r#"{"rounds":2,"blocking_now":0,"findings":[
                {"blocking":true,"file":"a.rs","line":10,"title":"T","detail":"D","spec_quote":"Q","reproduction":"R","disposition":"fixed","answer":"added it","round":1,"rounds":[1],"status":"resolved","resolved_round":2},
                {"blocking":false,"file":"b.rs","title":"U","detail":"d","reproduction":"I changed the test; the red is the test's, not the product's","round":1,"rounds":[1],"status":"resolved","resolved_round":2}
            ],"notes":[{"round":1,"title":"the commit body should name the gate","detail":"n"}]}"#,
        )
        .unwrap();
        let acts: Vec<crate::model::Activity> = serde_json::from_str(
            r#"[
                {"id":1,"kind":"agent","round":1,"status":"done"},
                {"id":2,"kind":"review","round":1,"status":"done","turns":14,"elapsed_s":284.0,"result":{"report":{"summary":"Read the changed files and ran the checks."}}},
                {"id":3,"kind":"agent","round":2,"status":"done","result":{"rework":true}},
                {"id":4,"kind":"review","round":2,"status":"done","turns":6,"elapsed_s":61.5,"result":{"report":{"summary":"Read the change again."}}}
            ]"#,
        )
        .unwrap();
        let rounds = record(&v, &acts);
        assert_eq!(rounds.iter().map(|r| r.round).collect::<Vec<_>>(), vec![1, 2], "one entry per review row, oldest first");
        assert_eq!((rounds[0].blocking, rounds[0].non_blocking), (1, 2), "the verdict counts the non-blocking finding and the note");
        assert_eq!(rounds[0].findings.iter().map(|f| f.title.as_str()).collect::<Vec<_>>(), vec!["T", "U"]);
        assert_eq!(rounds[0].notes.iter().map(|n| n.title.as_str()).collect::<Vec<_>>(), vec!["the commit body should name the gate"]);
        assert_eq!((rounds[0].requests, rounds[0].elapsed_s), (Some(14), Some(284.0)));
        assert_eq!(rounds[0].summary, "Read the changed files and ran the checks.");
        assert!(rounds[0].finished() && !rounds[0].nothing_found());
        assert_eq!((rounds[1].blocking, rounds[1].non_blocking), (0, 0));
        assert!(rounds[1].finished() && rounds[1].nothing_found());
        assert_eq!(rounds[1].summary, "Read the change again.");
        assert_eq!(record_status(rounds[0].findings[0]), "resolved in round 2");
        assert_eq!(record_status(&reported(true, "back", 3, &[1, 3], "re-reported", None, None)), "re-reported in round 3");
        assert_eq!(record_status(&reported(true, "new", 2, &[2], "open", None, None)), "open");
        assert_eq!(answer_words(rounds[0].findings[0]).as_deref(), Some("Fixed in rework: added it"));
        assert_eq!(answer_words(rounds[0].findings[1]), None, "no rework answered it");
        assert_eq!(answer_words(&Finding { disposition: Some("Kept".into()), ..f(true, "a", None) }).as_deref(), Some("Kept"), "an answer the table does not name is shown as written");
        assert_eq!(round_status("done"), "done");
        assert_eq!(round_status("failed"), "stopped");
        assert_eq!(round_status("blocked"), "stopped");
        assert_eq!(round_status(""), "running");
        assert_eq!(round_status("weird"), "weird");
    }

    #[test]
    fn a_record_without_the_ledger_rows_reads_the_rounds_the_review_names() {
        let v: Review = serde_json::from_str(
            r#"{"rounds":2,"findings":[{"blocking":true,"title":"T","round":1},{"blocking":true,"title":"T","round":2,"rounds":[1,2],"status":"re-reported"}],"notes":[{"round":2,"title":"N"}]}"#,
        )
        .unwrap();
        let rounds = record(&v, &[]);
        assert_eq!(rounds.iter().map(|r| r.round).collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!((rounds[0].blocking, rounds[0].non_blocking), (1, 0));
        assert_eq!((rounds[1].blocking, rounds[1].non_blocking), (1, 1));
        assert_eq!((rounds[1].status.clone(), rounds[1].requests, rounds[1].elapsed_s, rounds[1].summary.clone()), (None, None, None, String::new()));
        assert!(!rounds[1].finished());
        assert!(!rounds[1].runs(), "a round no row backs is not said to run");
        let clean: Review = serde_json::from_str(r#"{"rounds":3,"findings":[]}"#).unwrap();
        assert_eq!(record(&clean, &[]).iter().map(|r| r.round).collect::<Vec<_>>(), vec![1, 2, 3], "a clean round is still a round");
        assert!(record(&Review::default(), &[]).is_empty(), "a task no review has judged has no record");
        let acts: Vec<crate::model::Activity> = serde_json::from_str(
            r#"[{"id":1,"kind":"review","status":"failed","reason":"review timed out after 1800 s","result":{"report":{"summary":"review timed out after 1800 s"}}},{"id":2,"kind":"review","status":"failed","reason":"no changed worktree to review","result":{"error":"no changed worktree to review"}},{"id":3,"kind":"review","status":"failed","result":null,"reason":"the model call died"}]"#,
        )
        .unwrap();
        let stopped = record(&clean, &acts);
        assert_eq!(stopped.iter().map(|r| r.summary.as_str()).collect::<Vec<_>>(), vec!["review timed out after 1800 s", "no changed worktree to review", "the model call died"], "a round that did not finish says why, in its own words");
        assert_eq!(stopped.iter().map(|r| r.round).collect::<Vec<_>>(), vec![1, 2, 3], "a row that names no round is the next one");
        let named: Review = serde_json::from_str(r#"{"rounds":1,"findings":[{"blocking":true,"title":"T","round":4}]}"#).unwrap();
        assert_eq!(record(&named, &acts).iter().map(|r| r.round).collect::<Vec<_>>(), vec![1, 2, 3, 4], "a finding of a round no row carries still has its round");
        assert_eq!(stopped[0].stopped_why().as_deref(), Some("stopped: review timed out after 1800 s"), "a round that stopped says why, in its own words");
        assert!(stopped[1].stopped() && stopped[2].stopped() && record(&clean, &[])[0].stopped_why().is_none());
        let halfway: Vec<crate::model::Activity> = serde_json::from_str(r#"[{"id":1,"kind":"review","status":"failed","reason":"heartbeat lost after 300 s","result":{"report":{"summary":"was halfway through the diff"}}}]"#).unwrap();
        assert_eq!(record(&clean, &halfway)[0].stopped_why().as_deref(), Some("stopped: heartbeat lost after 300 s"), "the row's own reason is the why, not what the reviewer was doing");
    }

    #[test]
    fn a_review_round_in_flight_says_it_runs_since_when_and_its_time_counts_on() {
        let clean: Review = serde_json::from_str(r#"{"rounds":1,"findings":[]}"#).unwrap();
        let acts: Vec<crate::model::Activity> = serde_json::from_str(
            r#"[{"id":2,"kind":"review","round":1,"started_at":"2026-12-13T16:19:45Z"},{"id":3,"kind":"verify:tests","started_at":"2026-12-13T16:20:10Z"}]"#,
        )
        .unwrap();
        let rounds = record(&clean, &acts);
        assert_eq!(rounds.iter().map(|r| r.round).collect::<Vec<_>>(), vec![1]);
        let running = &rounds[0];
        assert!(running.runs(), "an open review row runs, whatever follows it in the ledger");
        assert!(!running.finished() && !running.stopped() && running.stopped_why().is_none());
        assert_eq!(running.since().as_deref(), Some(strings::clock("2026-12-13T16:19:45Z")).as_deref());
        assert_eq!(round_status(running.status.as_deref().unwrap_or("")), "running");
        let started = chrono::DateTime::parse_from_rfc3339("2026-12-13T16:19:45Z").unwrap().timestamp_millis();
        assert_eq!(running.elapsed(started + 95_000), Some(95.0), "its time counts on from the moment its row opened");
        assert_eq!(running.elapsed(started - 1_000), Some(0.0));
        assert_eq!(rounds[0].elapsed(started), Some(0.0));
        let ended: Vec<crate::model::Activity> = serde_json::from_str(
            r#"[{"id":2,"kind":"review","round":1,"started_at":"2026-12-13T16:19:45Z","status":"failed","elapsed_s":95.0,"reason":"http error 429"}]"#,
        )
        .unwrap();
        let rounds = record(&clean, &ended);
        assert!(!rounds[0].runs(), "a row that ended does not run, whatever the clock says");
        assert_eq!(rounds[0].elapsed(started + 95_000), Some(95.0), "an ended round keeps its own time");
        assert_eq!(rounds[0].stopped_why().as_deref(), Some("stopped: http error 429"));
    }

    #[test]
    fn findings_parse_with_the_shape_the_review_sends() {
        let v: Review = serde_json::from_str(
            r#"{"rounds":3,"blocking_now":1,"findings":[{"blocking":true,"file":"a.rs","line":10,"title":"T","detail":"D","spec_quote":"Q","reproduction":"R","disposition":"fixed","round":1,"rounds":[1,3],"status":"re-reported","resolved_round":null},{"blocking":false,"file":"b.rs","title":"U","round":2,"rounds":[2],"status":"resolved","resolved_round":3},{"blocking":true,"file":"a.rs","line":10,"title":"T","round":3,"rounds":[1,3],"status":"re-reported","resolved_round":null}]}"#,
        )
        .unwrap();
        assert_eq!(v.findings.len(), 3);
        assert!(v.findings[0].blocking && v.findings[0].disposition.as_deref() == Some("fixed"));
        assert_eq!((v.findings[0].round, v.findings[0].rounds.clone(), v.findings[0].resolved_round), (1, vec![1, 3], None));
        assert!(v.findings[0].re_reported() && !v.findings[0].current(), "the first report of a finding that came back is history");
        assert_eq!(v.findings[1].line, None);
        assert!(v.findings[1].resolved());
        assert_eq!(v.findings[1].resolved_round, Some(3));
        assert!(v.findings[2].current(), "the latest report of the finding that came back is the current state");
        assert_eq!(v.current().iter().map(|(i, _)| *i).collect::<Vec<_>>(), vec![2]);
        assert_eq!(v.earlier().iter().map(|(i, _)| *i).collect::<Vec<_>>(), vec![0, 1]);
    }
}
