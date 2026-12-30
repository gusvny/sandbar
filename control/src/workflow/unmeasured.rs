
use super::*;

pub(crate) const UNMEASURED_RUNS: usize = 2;

#[derive(Debug)]
pub(crate) enum ItemVerdict {
    Measured(VerifyOut),
    Unmeasured { why: String, receipt: Option<VerifyOut> },
}

impl ItemVerdict {
    pub(crate) fn of(run: &VerificationRun, outcome: Result<VerifyOut, ActivityExecutionError>) -> Result<Self, Cancelled> {
        match outcome {
            Err(ActivityExecutionError::Cancelled(e)) => Err(Cancelled { during: run.key.clone(), reason: format!("verify:{} was cancelled: {e}", run.id) }),
            Err(e) => Ok(Self::Unmeasured { why: format!("no receipt ({})", activity_message(&e)), receipt: None }),
            Ok(v) if v.receipt.get("stopped").is_some_and(Value::is_object) => Ok(Self::Unmeasured { why: stopped_why(&v.receipt), receipt: Some(v) }),
            Ok(v) => Ok(Self::Measured(v)),
        }
    }
}

fn stopped_why(receipt: &Value) -> String {
    let note = receipt.get("note").and_then(Value::as_str).unwrap_or("").trim();
    let error = receipt.get("error").and_then(Value::as_str).unwrap_or("").trim();
    if !note.is_empty() {
        note.lines().next().unwrap_or(note).to_owned()
    } else if !error.is_empty() {
        error.lines().next().unwrap_or(error).to_owned()
    } else {
        "stopped from outside while it ran; no test result was read".to_owned()
    }
}

pub(crate) fn unmeasured_reason(unmeasured: &[(String, String)]) -> String {
    let why: Vec<String> = unmeasured.iter().map(|(item, why)| format!("{item}: {why}")).collect();
    format!("{} verification item(s) could not be measured ({}): an activity that errored or was stopped from outside is infrastructure, not a verdict", unmeasured.len(), why.join("; "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run() -> VerificationRun {
        VerificationRun { key: "verify:ui-events:app".into(), id: "ui-events".into(), repo: RepoTarget { id: "app".into(), branch: "bot/Otter".into(), mode: "fast-forward".into(), base_commit: "base".into(), worktree: "/runs/t/measured/t-app.measured".into() }, command: None, tool: Some(crate::builtin::UI_EVENTS.into()), timeout_s: DEFAULT_VERIFY_TIMEOUT_S, runtime: RUNTIME_HOST.into() }
    }

    fn out(receipt: Value) -> VerifyOut {
        VerifyOut { receipt, activity_id: 7, elapsed_s: 31.0 }
    }

    #[test]
    fn an_activity_that_errored_decides_nothing_and_says_why() {
        let verdict = ItemVerdict::of(&run(), Err(activity_failure("activity Heartbeat timeout"))).unwrap();
        assert!(matches!(&verdict, ItemVerdict::Unmeasured { why, receipt: None } if why == "no receipt (Payload conversion failed: Encoding error: activity Heartbeat timeout)"), "no receipt: infrastructure, not a verdict: {verdict:?}");
        let verdict = ItemVerdict::of(&run(), Err(activity_failure("Activity failed: the activity was cancelled or timed out while `cd ui && cargo test` ran on the host; its process group was killed"))).unwrap();
        assert!(matches!(verdict, ItemVerdict::Unmeasured { receipt: None, .. }), "{verdict:?}");
    }

    #[test]
    fn a_receipt_stopped_from_outside_in_every_run_decides_nothing_and_any_other_receipt_decides() {
        let stopped = json!({"verdict": crate::builtin::NOT_RUN, "stopped": {"signal": 9, "how": "killed by signal 9 (SIGKILL)"}, "note": "ui-events: stopped, not a result of the code: every run of it was stopped from outside while it ran (2), and no test result was read. Run the item again.\n`cd ui && cargo test` was stopped from outside while it ran"});
        match ItemVerdict::of(&run(), Ok(out(stopped.clone()))).unwrap() {
            ItemVerdict::Unmeasured { why, receipt: Some(v) } => {
                assert_eq!(why, "ui-events: stopped, not a result of the code: every run of it was stopped from outside while it ran (2), and no test result was read. Run the item again.");
                assert_eq!((v.receipt, v.activity_id, v.elapsed_s), (stopped, 7, 31.0), "the receipt is kept for an execution that began before the rule");
            }
            other => panic!("a receipt stopped from outside in every run decides nothing: {other:?}"),
        }
        for verdict in ["green", "red", crate::builtin::NOT_RUN] {
            let receipt = json!({"verdict": verdict, "note": "not run here: the front-end's real-event tests need GPUI's test platform, which builds on the Mac only"});
            assert!(matches!(ItemVerdict::of(&run(), Ok(out(receipt))).unwrap(), ItemVerdict::Measured(_)), "{verdict} is a receipt that decides");
        }
        let no_note = json!({"verdict": crate::builtin::NOT_RUN, "stopped": {"signal": 9}, "error": "ui-events: red (a failure)\nmore"});
        assert!(matches!(ItemVerdict::of(&run(), Ok(out(no_note))).unwrap(), ItemVerdict::Unmeasured { why, .. } if why == "ui-events: red (a failure)"), "the error line names why when there is no note");
    }

    #[test]
    fn the_wait_s_reason_names_every_item_and_why_and_says_it_is_infrastructure() {
        let reason = unmeasured_reason(&[("ui-events".to_owned(), "no receipt (activity Heartbeat timeout)".to_owned()), ("control-tests".to_owned(), "control-tests: stopped, not a result of the code".to_owned())]);
        assert_eq!(reason, "2 verification item(s) could not be measured (ui-events: no receipt (activity Heartbeat timeout); control-tests: control-tests: stopped, not a result of the code): an activity that errored or was stopped from outside is infrastructure, not a verdict");
    }
}
