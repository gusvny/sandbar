//! Which actions the task tab offers for a task in a given state, and the one line that
//! sums up its verification. Plain decisions over the task's fields, so every state can
//! be tested without a window.

use crate::model::Task;
use serde_json::Value;

/// A decision or follow-up the person can take on a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskAction {
    /// Land the changes on main: the primary action while a clean review waits for approval.
    Approve,
    /// Start the next round from the work a stopped round left: the primary action while a
    /// round that stopped (its budget, a stall, a failure) or the rework limit waits.
    Continue,
    /// Send the task back with a reason.
    Reject,
    /// Stop a task that runs.
    Cancel,
    /// Open a new task with the same title and description.
    Reopen,
    Front,
}

/// What a waiting task's `approval.waiting_for` says, as this front-end reads it: a wait
/// `continue` is the way on at (`round`, `rework`, `rebase`). A landing whose rebase conflicts
/// (261204-f1WE) is such a wait: continue starts the round that resolves the conflict, and
/// approve cannot land through it.
pub fn continues_at(waiting_for: Option<&str>) -> bool {
    matches!(waiting_for, Some("round" | "rework" | "rebase"))
}

/// Whether the task waits for this person right now. A round an infrastructure interruption
/// stopped is being resumed by the control plane: it waits for nobody, whatever a stale
/// approval view says.
pub fn waiting(task: &Task) -> bool {
    task.is_open() && task.resuming.is_none() && task.approval.as_ref().is_some_and(|a| a.waiting)
}

/// The control plane is resuming a round an infrastructure interruption stopped: the next
/// round runs by itself, and only a person's cancel applies to it.
pub fn resuming(task: &Task) -> bool {
    task.is_open() && task.resuming.is_some()
}

/// The one primary action of a waiting task, by what its wait is for: a round that stopped,
/// the rework limit, or a landing's rebase conflict continues; a clean review waits for the
/// approve that lands. `None` when nothing waits (the task runs, is being reworked after a
/// blocking review, an interrupted round is resuming, or it is closed). A run that says
/// nothing (an older control plane) takes the approve, as it always did; the server refuses
/// a decision the wait does not take, by name.
///
/// `waiting_for` is the control plane's one reading of the wait (`approval.waiting_for`),
/// which it takes from the task's rows — the round that stopped, the review that passed or
/// still blocks — and not from the approval flag alone (261203-cYsS): a round that failed
/// on the provider's 429 used to be reported as a clean review waiting to be approved, and
/// the Approve here was the button that closed it. This front-end reads that word and
/// nothing else; it never guesses a second time.
pub fn primary(task: &Task) -> Option<TaskAction> {
    if !waiting(task) {
        return None;
    }
    Some(match task.approval.as_ref().and_then(|a| a.waiting_for.as_deref()) {
        Some(w) if continues_at(Some(w)) => TaskAction::Continue,
        _ => TaskAction::Approve,
    })
}

/// What the Continue button says it will do (its tooltip): the plain sentence, or — when the
/// control plane classified the stop as the provider's doing — that it was the model
/// provider's usage limit, and when it resets, before the same sentence. The next round can
/// only run once the provider lets it.
pub fn continue_hint(task: &Task) -> String {
    let stop = task.approval.as_ref().and_then(|a| a.stop.as_ref()).filter(|s| s.class == "infrastructure");
    match stop.and_then(|s| s.reset_at.as_deref()).filter(|at| !at.trim().is_empty()) {
        Some(at) => crate::strings::tf("task.continue_hint_provider", &[("reset", at)]),
        None if stop.is_some() => crate::strings::t("task.continue_hint_provider_plain").to_owned(),
        None => crate::strings::t("task.continue_hint").to_owned(),
    }
}

/// The actions for a task, in order of weight. While it waits: the one decision its wait
/// takes, then Reject. Open but not waiting (pending, running, verifying, a rework round
/// after a blocking review, a round resuming after an infrastructure interruption): Cancel
/// only — nothing is there to approve or continue; a resuming round offers no decision even
/// if a stale approval view still said waiting. Closed: no decision and no cancel, only
/// Reopen.
pub fn actions(task: &Task) -> Vec<TaskAction> {
    if !task.is_open() {
        return vec![TaskAction::Reopen];
    }
    if resuming(task) {
        return vec![TaskAction::Cancel];
    }
    if queued_behind(task) {
        return vec![TaskAction::Front, TaskAction::Cancel];
    }
    match primary(task) {
        Some(go) => vec![go, TaskAction::Reject],
        None => vec![TaskAction::Cancel],
    }
}

pub fn queued_behind(task: &Task) -> bool {
    task.slot.as_ref().is_some_and(|s| s.waiting && s.place.is_some_and(|p| p > 1))
}

/// The verification line: "Checks passed · control-tests", "Checks failed · …",
/// "Checks running · …", or nothing when no check is declared.
pub fn checks_line(verifications: &[Value]) -> Option<(String, String)> {
    // Rounds repeat the same checks: each check counts once, by its latest result.
    let latest = latest_results(verifications);
    let ids = |wanted: &dyn Fn(&str) -> bool| -> Vec<String> {
        latest
            .iter()
            .filter(|v| wanted(v.get("status").and_then(Value::as_str).unwrap_or("")))
            .filter_map(|v| v.get("id").and_then(Value::as_str).map(str::to_owned))
            .collect()
    };
    let green = |s: &str| matches!(s, "green" | "passed" | "done");
    let not_run = |s: &str| s == "not-run";
    if verifications.is_empty() {
        return None;
    }
    let failed = ids(&|s| !s.is_empty() && !green(s) && !not_run(s));
    let running = ids(&|s| s.is_empty());
    let missing = ids(&not_run);
    let id = if !failed.is_empty() {
        "task.checks_failed"
    } else if !running.is_empty() {
        "task.checks_running"
    } else if !missing.is_empty() {
        "task.checks_not_run"
    } else {
        "task.checks_passed"
    };
    let mut names = ids(&green);
    names.extend(failed);
    names.extend(running);
    names.extend(missing);
    Some((id.to_owned(), names.join(" · ")))
}

#[derive(Debug, Clone, PartialEq)]
pub struct CheckRound<'a> {
    pub round: Option<i64>,
    pub rows: Vec<&'a Value>,
}

pub fn round_of(v: &Value) -> Option<i64> {
    v.get("round").and_then(Value::as_i64)
}

pub fn check_rounds(verifications: &[Value]) -> Vec<CheckRound<'_>> {
    let mut rounds: Vec<CheckRound<'_>> = Vec::new();
    for v in verifications {
        let round = round_of(v);
        match rounds.iter_mut().find(|r| r.round == round) {
            Some(found) => found.rows.push(v),
            None => rounds.push(CheckRound { round, rows: vec![v] }),
        }
    }
    rounds.sort_by_key(|r| r.round);
    for r in rounds.iter_mut() {
        r.rows = once_each(&r.rows);
    }
    rounds
}

pub fn latest_results(verifications: &[Value]) -> Vec<&Value> {
    check_rounds(verifications).pop().map(|r| r.rows).unwrap_or_default()
}

pub fn earlier_rounds_words(earlier: usize) -> String {
    crate::strings::tf("task.checks_earlier", &[("n", &earlier.to_string())])
}

fn id_of(v: &Value) -> String {
    v.get("id").and_then(Value::as_str).unwrap_or("").to_owned()
}

fn repo_of(v: &Value) -> Option<String> {
    v.get("repo").and_then(Value::as_str).map(str::trim).filter(|r| !r.is_empty() && *r != "*").map(str::to_owned)
}

fn once_each<'a>(rows: &[&'a Value]) -> Vec<&'a Value> {
    let mut named: Vec<(String, String)> = Vec::new();
    for v in rows {
        if let Some(repo) = repo_of(v) {
            let pair = (id_of(v), repo);
            if !named.contains(&pair) {
                named.push(pair);
            }
        }
    }
    let key = |v: &Value| -> (String, String) {
        let id = id_of(v);
        let repo = repo_of(v).or_else(|| {
            let mut repos = named.iter().filter(|(i, _)| *i == id).map(|(_, r)| r.clone());
            match (repos.next(), repos.next()) {
                (Some(only), None) => Some(only),
                _ => None,
            }
        });
        (id, repo.unwrap_or_default())
    };
    let mut firsts: Vec<(String, String)> = Vec::new();
    let mut last: std::collections::BTreeMap<(String, String), &Value> = Default::default();
    for v in rows {
        let k = key(v);
        if !last.contains_key(&k) {
            firsts.push(k.clone());
        }
        last.insert(k, v);
    }
    firsts.iter().filter_map(|k| last.get(k).copied()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(state: &str, close: Option<&str>, waiting: Option<bool>) -> Task {
        serde_json::from_value(serde_json::json!({
            "id": "t", "project": "p", "title": "t", "state": state, "close_state": close,
            "approval": waiting.map(|w| serde_json::json!({"required": true, "waiting": w})),
        }))
        .unwrap()
    }

    fn waiting_task(state: &str, close: Option<&str>, waiting_for: Option<&str>) -> Task {
        serde_json::from_value(serde_json::json!({
            "id": "t", "project": "p", "title": "t", "state": state, "close_state": close,
            "approval": {"required": true, "waiting": true, "waiting_for": waiting_for},
        }))
        .unwrap()
    }

    /// The primitives the action row reads: a rebase-conflict wait continues (it starts the
    /// resolution round), never approves; the mapping and the action list agree.
    #[test]
    fn a_rebase_conflict_wait_continues_and_is_never_approved() {
        let rebase = waiting_task("awaiting_ruling", None, Some("rebase"));
        assert!(continues_at(Some("rebase")));
        assert_eq!(primary(&rebase), Some(TaskAction::Continue));
        assert_eq!(actions(&rebase), vec![TaskAction::Continue, TaskAction::Reject], "continue resolves the conflict; approve cannot land through it");
        assert!(continues_at(Some("round")) && continues_at(Some("rework")) && continues_at(Some("rebase")) && !continues_at(Some("approval")) && !continues_at(None));
    }

    #[test]
    fn every_state_offers_only_what_applies() {
        assert_eq!(actions(&task("pending", None, None)), vec![TaskAction::Cancel]);
        assert_eq!(actions(&task("running", None, Some(false))), vec![TaskAction::Cancel], "approval declared but not yet waiting");
        assert_eq!(actions(&task("verifying", None, None)), vec![TaskAction::Cancel]);
        assert_eq!(actions(&task("rework", None, None)), vec![TaskAction::Cancel], "a blocking review is being reworked: nothing to approve or continue");
        assert_eq!(actions(&task("awaiting_ruling", None, Some(true))), vec![TaskAction::Approve, TaskAction::Reject], "a run that says nothing takes the approve, as before");
        assert_eq!(actions(&task("awaiting_ruling", Some("canceled"), Some(true))), vec![TaskAction::Reopen], "closed: never approve or reject, even if the approval still says waiting");
        assert_eq!(actions(&task("closed", Some("completed"), None)), vec![TaskAction::Reopen]);
        assert_eq!(actions(&task("closed", Some("canceled"), None)), vec![TaskAction::Reopen]);
        assert_eq!(actions(&task("closed", Some("failed"), None)), vec![TaskAction::Reopen]);
    }

    /// Exactly one primary action by state (261203-AWwZ): a round that stopped continues, a
    /// clean review is approved, and the rework limit continues; a blocking review that is
    /// being reworked offers nothing. One Approve button used to mean both "continue" and
    /// "land", and the workflow could not tell which the person meant.
    #[test]
    fn a_stopped_round_continues_a_clean_review_is_approved_and_a_rework_offers_nothing() {
        let stalled = waiting_task("awaiting_ruling", None, Some("round"));
        assert_eq!(primary(&stalled), Some(TaskAction::Continue));
        assert_eq!(actions(&stalled), vec![TaskAction::Continue, TaskAction::Reject], "the stopped round continues or is rejected; there is no approve to press by mistake");
        assert!(!waiting(&task("running", None, None)) && waiting(&stalled));

        let clean = waiting_task("awaiting_ruling", None, Some("approval"));
        assert_eq!(primary(&clean), Some(TaskAction::Approve));
        assert_eq!(actions(&clean), vec![TaskAction::Approve, TaskAction::Reject], "a clean review waits for the approval that lands");

        let limit = waiting_task("awaiting_ruling", None, Some("rework"));
        assert_eq!(primary(&limit), Some(TaskAction::Continue), "the review still blocks at the limit: one more round is the way on, never an approve");

        let reworking = task("rework", None, Some(false));
        assert_eq!(primary(&reworking), None, "a blocking review that is being reworked offers nothing: the task is working");
        assert_eq!(actions(&reworking), vec![TaskAction::Cancel]);
        assert_eq!(primary(&task("running", None, None)), None);
        assert_eq!(primary(&waiting_task("awaiting_ruling", Some("completed"), Some("approval"))), None, "closed: nothing to decide");

        // A word this front-end does not know: the server refuses what the wait does not
        // take, by name, so the approve it always offered stays.
        assert_eq!(primary(&waiting_task("awaiting_ruling", None, Some("something-new"))), Some(TaskAction::Approve));
        assert_eq!(primary(&waiting_task("awaiting_ruling", None, None)), Some(TaskAction::Approve), "an older run says nothing: its waits take an approve");
        assert!(continues_at(Some("round")) && continues_at(Some("rework")) && !continues_at(Some("approval")) && !continues_at(None));
    }

    /// 261203-cYsS: a round that failed on the provider's 429 is a stopped round the control
    /// plane reads from the rows (`waiting_for: "round"`), so the action row continues it and
    /// never approves it; the Continue button's words say what stopped the round — the
    /// provider's usage limit, with its reset time — and nothing else changes for a stop of
    /// the agent's own doing.
    #[test]
    fn a_round_stopped_by_the_provider_continues_and_its_button_says_what_stopped_it() {
        let mut failed = waiting_task("awaiting_ruling", None, Some("round"));
        failed.approval.as_mut().unwrap().stop = Some(crate::model::Stop { class: "infrastructure".into(), reset_at: Some("2026-12-04 06:26:18".into()) });
        assert_eq!(primary(&failed), Some(TaskAction::Continue));
        assert_eq!(actions(&failed), vec![TaskAction::Continue, TaskAction::Reject], "no approve: the button that used to close a failed round is not offered");
        let hint = continue_hint(&failed);
        assert!(hint.starts_with("The model provider's usage limit stopped the round; it resets at 2026-12-04 06:26:18."), "{hint}");
        assert!(hint.contains("Continue starts the next round from the work the stopped round left. Nothing lands."), "{hint}");

        let mut no_time = waiting_task("awaiting_ruling", None, Some("round"));
        no_time.approval.as_mut().unwrap().stop = Some(crate::model::Stop { class: "infrastructure".into(), reset_at: None });
        assert!(continue_hint(&no_time).starts_with("The model provider's usage limit stopped the round."), "{}", continue_hint(&no_time));

        // Any other stop: the plain words. The agent's own doing, an older server that
        // classifies nothing, and every other wait.
        let mut agent_own = waiting_task("awaiting_ruling", None, Some("round"));
        agent_own.approval.as_mut().unwrap().stop = Some(crate::model::Stop { class: "agent".into(), reset_at: None });
        assert_eq!(continue_hint(&agent_own), crate::strings::t("task.continue_hint"));
        assert_eq!(continue_hint(&waiting_task("awaiting_ruling", None, Some("round"))), crate::strings::t("task.continue_hint"));
        assert_eq!(continue_hint(&waiting_task("awaiting_ruling", None, Some("rework"))), crate::strings::t("task.continue_hint"));
        assert_eq!(continue_hint(&task("running", None, None)), crate::strings::t("task.continue_hint"));
    }

    /// 261203: a round an infrastructure interruption stopped resumes by itself. Nothing is
    /// asked of the person while it does: no approve (nothing was reviewed and nothing is
    /// waiting), no continue (nobody needs to say so), only the cancel a person may make.
    #[test]
    fn a_round_that_is_resuming_offers_no_approve() {
        let resuming: Task = serde_json::from_value(serde_json::json!({
            "id": "t", "state": "running", "resuming": {"attempt": 2, "limit": 3},
            "approval": {"required": true, "waiting": false},
        }))
        .unwrap();
        assert!(super::resuming(&resuming) && !waiting(&resuming));
        assert_eq!(actions(&resuming), vec![TaskAction::Cancel], "it resumes by itself: cancel is the only action");
        assert_eq!(primary(&resuming), None, "no doing action while it resumes");
        // Even if a stale approval view still said waiting, a resuming round offers no approve.
        let stale: Task = serde_json::from_value(serde_json::json!({
            "id": "t", "state": "running", "resuming": {"attempt": 3, "limit": 3},
            "approval": {"required": true, "waiting": true},
        }))
        .unwrap();
        assert_eq!(actions(&stale), vec![TaskAction::Cancel], "the resuming word wins over a stale wait: the server refuses an approve while the task runs");
        // A closed task with a leftover resuming word is closed all the same.
        let closed: Task = serde_json::from_value(serde_json::json!({
            "id": "t", "state": "closed", "close_state": "canceled", "resuming": {"attempt": 2, "limit": 3},
        }))
        .unwrap();
        assert_eq!(actions(&closed), vec![TaskAction::Reopen]);
        // The third interruption waits for a person like any other stopped round: no resuming,
        // and the way on is continue, never an approve.
        let third: Task = serde_json::from_value(serde_json::json!({
            "id": "t", "state": "awaiting_ruling", "resuming": null,
            "approval": {"required": true, "waiting": true, "waiting_for": "round"},
        }))
        .unwrap();
        assert!(!super::resuming(&third) && waiting(&third));
        assert_eq!(actions(&third), vec![TaskAction::Continue, TaskAction::Reject]);
    }
    #[test]
    fn the_checks_line_names_the_result_and_the_checks() {
        let v = |s: &str, id: &str| serde_json::json!({"id": id, "status": s});
        assert_eq!(checks_line(&[]), None);
        assert_eq!(checks_line(&[v("green", "control-tests")]), Some(("task.checks_passed".into(), "control-tests".into())));
        assert_eq!(checks_line(&[v("green", "a"), v("red", "b")]), Some(("task.checks_failed".into(), "a · b".into())));
        assert_eq!(checks_line(&[v("", "a"), v("green", "b")]), Some(("task.checks_running".into(), "b · a".into())));
        assert_eq!(checks_line(&[v("green", "a"), v("not-run", "b")]), Some(("task.checks_not_run".into(), "a · b".into())));
        assert_eq!(checks_line(&[v("red", "a"), v("not-run", "b")]), Some(("task.checks_failed".into(), "a · b".into())));
        // The control plane's rows for two rounds (task 261201-Anb8): the same checks twice,
        // the same check id under two repositories, each counted once by its latest result.
        let w = |s: &str, id: &str, repo: &str| serde_json::json!({"id": id, "status": s, "repo": repo});
        let rows = vec![w("green", "control-tests", "sandbar"), w("green", "no-secrets", "sandbar"), w("green", "frontmatter", "knowledge"), w("red", "control-tests", "sandbar"), w("green", "no-secrets", "sandbar"), w("green", "frontmatter", "knowledge")];
        assert_eq!(checks_line(&rows), Some(("task.checks_failed".into(), "no-secrets · frontmatter · control-tests".into())), "the latest result of each check, in first-seen order");
        assert_eq!(checks_line(&vec![w("green", "a", "x"), w("green", "a", "y")]).unwrap().1, "a · a", "the same id in two repositories is two checks");
    }

    const SEVEN: [&str; 7] = ["control-tests", "ui-events", "gateway-tests", "no-secrets", "no-comments", "frontmatter", "docs-tests"];

    fn three_rounds(statuses: [&str; 3]) -> Vec<Value> {
        let mut rows = Vec::new();
        for (round, status) in [(1, statuses[0]), (2, statuses[1]), (3, statuses[2])] {
            for id in SEVEN {
                rows.push(serde_json::json!({"id": id, "repo": "sandbar", "round": round, "status": status}));
            }
        }
        rows
    }

    #[test]
    fn three_rounds_of_seven_checks_leave_seven_rows_in_the_latest_round() {
        let rows = three_rounds(["red", "red", "green"]);
        let rounds = check_rounds(&rows);
        assert_eq!(rounds.iter().map(|r| (r.round, r.rows.len())).collect::<Vec<_>>(), vec![(Some(1), 7), (Some(2), 7), (Some(3), 7)], "three rounds, each with the same seven checks once");
        let latest = latest_results(&rows);
        assert_eq!(latest.len(), 7, "the latest round's checks, one row per declared check: {latest:?}");
        assert!(latest.iter().all(|v| round_of(v) == Some(3)), "and nothing of an earlier round: {latest:?}");
        assert_eq!(checks_line(&rows), Some(("task.checks_passed".into(), SEVEN.join(" · "))));
    }

    #[test]
    fn a_row_with_no_round_is_the_only_round() {
        let rows = vec![serde_json::json!({"id": "a", "status": "red", "repo": "x"}), serde_json::json!({"id": "a", "status": "green", "repo": "x"}), serde_json::json!({"id": "b", "status": "green", "repo": "x"})];
        let rounds = check_rounds(&rows);
        assert_eq!(rounds.len(), 1, "an older control plane says no round: one round, no fold: {rounds:?}");
        assert_eq!(rounds[0].round, None);
        assert_eq!(latest_results(&rows).iter().map(|v| v.get("status").and_then(Value::as_str).unwrap_or("")).collect::<Vec<_>>(), vec!["green", "green"]);
    }

    #[test]
    fn a_retry_with_another_spelling_of_the_repository_is_one_check() {
        let rows = vec![
            serde_json::json!({"id": "no-secrets", "repo": "", "round": 2, "status": "error"}),
            serde_json::json!({"id": "no-secrets", "repo": "sandbar", "round": 2, "status": "green"}),
            serde_json::json!({"id": "no-secrets", "repo": "*", "round": 2, "status": "red"}),
        ];
        let latest = latest_results(&rows);
        assert_eq!(latest.len(), 1, "the same check, however its rows spell the repository: {latest:?}");
        assert_eq!(latest[0].get("status").and_then(Value::as_str), Some("red"), "the last row of the round is its verdict");

        let two = vec![
            serde_json::json!({"id": "no-secrets", "repo": "sandbar", "round": 2, "status": "red"}),
            serde_json::json!({"id": "no-secrets", "repo": "sandbar-gateway", "round": 2, "status": "green"}),
        ];
        assert_eq!(latest_results(&two).len(), 2, "the same check in two repositories is two checks");
    }
}
