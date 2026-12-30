//! The built-in `quickdev` workflow.
//!
//! Command sequence, always in this order:
//!   run_agent -> verify (every verifications[] item)
//!     -> [a red item and under `rework_limit`: run_agent rework -> verify again]
//!     -> [all green] review (the project's `reviewer` role; skipped when it declares none)
//!        -> [blocking findings and under `rework_limit`: run_agent rework -> verify -> review]
//!     -> [approve = "landing": wait for a person (signal `decide`)]
//!     -> rebase onto the current branch tip when main moved
//!     -> land -> close(completed)
//! A red verification opens a rework round exactly like blocking review findings, and both
//! kinds share one `rework_limit`; at the limit the task waits for a person with a reason that
//! names the red items and rounds. The developer gets the original spec plus the red rows
//! (item, verdict, the findings or the output tail) or the review findings. A refused
//! approval or a cancelled step ends the run with close(canceled) and a named reason; no
//! automatic retry of the agent's own failure. The only "changed nothing" close is the first
//! agent ending `done` with an unchanged worktree. A rebase conflict is its own cause
//! (`cause: rebase`, 261204-f1WE): the approved work is rebased in its worktree, and when
//! that conflicts the worktree is restored to the approved commit and the workflow starts a
//! resolution round by itself (main's new tip and the conflicting files in its spec; keep
//! both sides' intent, then verify and review as usual). That shares the infrastructure
//! allowance's counter, three automatic rounds per task; at the limit the task waits at a
//! `rebase` wait that names the files and offers continue (one more round by hand) or reject.
//! Red checks after a rebase, or any other landing failure, still does NOT close: the task
//! goes back to awaiting_ruling with the reason and keeps its worktree. A landing refusal is
//! non-retryable and leaves one row per approval; an infrastructure failure of land (a killed
//! worker, a start-to-close timeout, a container that cannot start) is retried three times,
//! one row per real attempt, before the task waits for a person. A retry that finds the branch
//! already at this task's commit reports `already-landed`; that is a successful landing for the
//! repository: the remaining repositories, the history and the completed close carry on,
//! never a wait.
//!
//! What a wait is for (261203-AWwZ): one `decide` signal carries `approve`, `reject` or
//! `continue`, and each wait takes only the decisions that are its own (the `state` query's
//! `waiting_for` says which):
//!   - a round that stopped (a stall, an agent or review failure, a blocked report; a budget,
//!     on a round that stopped before 261204) waits for `continue`: the next round runs from
//!     the kept worktree (the same spec plus "continue", the uncommitted work kept); `reject`
//!     closes canceled. A round's COST is never such a stop any more: the token and turn
//!     thresholds are notice points the activity counts, so no new round waits for a person
//!     over what it spent.
//!   - the rework limit (a red verification or a blocking finding after `rework_limit`
//!     rounds) waits for `continue` (one more rework round) or `reject`.
//!   - only a clean review waits for `approve`, and approve lands. Nothing lands without a
//!     review round, and an approve that reaches any other wait is dropped: the task keeps
//!     waiting.
//! An execution that began before PATCH_CONTINUE_ROUND replays with the old rule (an approve
//! continues a budget stop, and an approve at any other wait lands what is there).
//!
//! What a person is offered is read from the task's rows, not from the run's word alone
//! (261203-cYsS; `api::waiting_for`). An execution that began on the older rule reports every
//! wait as an approval one, so a round that stopped on it — the 429s of 261204 — looked like
//! a clean review waiting to be landed, and its continue was refused. The rows say a round
//! stopped, so the API offers `continue` there; the older wait takes it (a `Wait` with
//! `older` set) and the next round runs from the kept worktree, exactly as on a new
//! execution. The approve such a history recorded still ends its wait as it always did, so
//! an in-flight execution replays; what the approve went on to do is unchanged.
//!
//! Why a round stopped is classified by one function (`types::stop_cause`: infrastructure |
//! agent | budget | stall). Infrastructure is something under the round that gave way — the
//! control plane restarted while the round ran, the worker lost its heartbeat, the
//! connection to the model broke, the model provider's 429 usage limit (its quota, not the
//! agent's doing) — and every other stop is the round's own. The class is written where it is
//! known (the runtime puts `cause` on the report; the control plane puts it on the row and on
//! the task view) and is the last field of the first line of every reason a round's stop waits
//! on (`cause: …`); the 429's reason also says the reset time the message carries.
//!
//! An interruption by INFRASTRUCTURE is not the round's doing (261203) and resumes by itself.
//! The task's counter is stepped once per interrupted round, and the next round starts
//! through the same path `continue` uses — the same task, the same worktree, `resume: true`,
//! nothing reset or committed — at most INTERRUPT_LIMIT attempts per task. At the limit the
//! task waits for a person with "interrupted three times", and a `continue` runs the round
//! once more (an approve lands nothing there, as at any stopped round). The same holds for a
//! review round. A round that was running when serve stopped is found at the next start by
//! the reconcile (`reconcile_interrupted_rounds`: its row says what happened, its token is
//! revoked) and resumes when Temporal reports the dead activity. A stall and the agent's own
//! failure still ask a person; a budget does too only on a row written before 261204 (no new
//! round produces one). Everything here is behind PATCH_INFRASTRUCTURE_RETRY:
//! an execution that began before the marker keeps the old shape on replay and the old wait
//! at its first interruption.
//!
//! A landing's rebase conflict is neither the agent's failure nor infrastructure: it needs a
//! round. The rebase activity restores the approved commit, and the workflow runs a
//! rework-style round whose spec says main moved to the tip, to merge/rebase onto it, to
//! resolve the files that conflicted, and to keep both sides' intent. The round's own verify
//! and review follow it, so nothing lands through a conflict without green evidence and a
//! clean review. The automatic attempts are bounded by the same task counter as the
//! infrastructure resumes ([`INTERRUPT_LIMIT`]); after them the task waits at a `rebase` wait
//! with the file list, where continue starts one more round by hand and reject closes. The
//! rebase rows carry the landing attempt so the counter is stepped once per conflict.
//!
//! The stale-base path is behind PATCH_STALE_BASE_REBASE, the non-done agent wait behind
//! PATCH_AGENT_RULING, the review rounds behind PATCH_REVIEW_ROUNDS, the red-verification
//! rework behind PATCH_VERIFICATION_REWORK, the infrastructure retries behind
//! PATCH_INFRASTRUCTURE_RETRY, and the rebase conflict's own cause and resolution round
//! behind PATCH_REBASE_CONFLICT.
//!
//! The wait is a Temporal wait on workflow state: it lives in Temporal's history, survives
//! `sandbar down` / `up` and the worker, and has no timeout.
//!
//! The workflow holds the task's state (one of the seven) and the green receipt in memory and
//! hands it to `land`, but `land` decides from the ACTIVITY TABLE (green verification rows it
//! wrote itself for this tree, in this run); the receipt is only cross-checked.
//! If the sequence ever changes while executions are running, the change goes behind
//! `ctx.patched(PATCH_COMMAND_SEQUENCE)`.
#![allow(unreachable_pub)]
use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{Value, json};
use temporalio_macros::{workflow, workflow_methods};
use temporalio_sdk::{
    ActivityExecutionError, ActivityOptions, WorkflowContext, WorkflowContextView, WorkflowResult,
};
use temporalio_workflow::{ChildWorkflowOptions, ParentClosePolicy, TimerResult, WorkflowCancellationToken};
use temporalio_common::RetryPolicy;

use crate::activities::Acts;
use crate::types::*;

mod options;
mod verifications;
mod rebase;
mod landing;
mod handover;
mod quickdev;
mod waits;
mod rounds;
mod land_only;
mod merge;
mod measuring;
mod unmeasured;
mod slot_wait;

pub(crate) use options::*;
pub(crate) use verifications::*;
pub(crate) use rebase::*;
pub(crate) use landing::*;
pub(crate) use waits::*;
pub(crate) use rounds::*;
pub(crate) use merge::*;
pub(crate) use measuring::*;
pub(crate) use unmeasured::*;
pub(crate) use slot_wait::*;
pub use handover::handover_record;
pub use land_only::LandOnly;
pub use merge::Merge;
pub use merge::PATCH_MERGE_UP_TO_DATE_RULE;
pub use merge::merge_run_brings_its_branch_up_to_date;
pub use options::ACTIVITY_POLICIES;
pub use quickdev::Quickdev;

#[cfg(test)]
mod handover_record_tests;

#[cfg(test)]
mod landing_failure_tests;
#[cfg(test)]
mod merge_unmeasured_tests;

#[cfg(test)]
mod rebase_conflict_tests;

#[cfg(test)]
mod bot_branch_landing_tests;

#[cfg(test)]
mod taken_commit_tests;

#[cfg(test)]
mod red_landing_tests;

#[cfg(test)]
mod already_landed_tests;

#[cfg(test)]
mod agent_ruling_tests;

#[cfg(test)]
mod stopped_round_tests;

#[cfg(test)]
mod policy_tests;

#[cfg(test)]
mod slot_wait_tests;

fn activity_message(e: &ActivityExecutionError) -> String {
    let mut msg = String::new();
    let mut f = e.failure();
    while let Some(cur) = f {
        if !cur.message.is_empty() {
            msg = cur.message.clone();
        }
        f = cur.cause.as_deref();
    }
    if msg.is_empty() { e.to_string() } else { msg }
}

#[cfg(test)]
fn activity_failure(message: &str) -> ActivityExecutionError {
    ActivityExecutionError::Serialization(temporalio_common::data_converters::PayloadConversionError::EncodingError(anyhow::Error::msg(message.to_owned()).into()))
}

fn run_end(r: RunResult) -> WorkflowResult<RunResult> {
    match &r.history_error {
        Some(err) => Err(temporalio_sdk::WorkflowTermination::failed_application(
            temporalio_sdk::ApplicationFailure::builder(anyhow::anyhow!("closed, history not written: {err}")).build(),
        )),
        None => Ok(r),
    }
}
#[cfg(test)]
mod run_end_tests;

#[cfg(test)]
mod merge_ticket_tests;

#[cfg(test)]
mod merge_auto_approve_tests;

#[cfg(test)]
mod measuring_tests;
