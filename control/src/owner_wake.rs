#![allow(unreachable_pub)]
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::store::{ActivityRow, OwnedWaitRow, SessionMessageRow, SessionRow, Store};
use crate::subscriptions::{RoundSink, TaskEvent, fmt_at, parse_at, waited};

pub const PROMPT: &str = "A task you own stopped and waits: read its state and the reason, then answer it or say what a person must decide.";

pub const TICKET_REBASE: &str = "its rebase onto the project's branch stopped on a conflict; resolve the files in its worktree and stage them, and resolve_rebase on it finishes the rebase, or a person continues it for one more resolution round";

const STATE_PREFIX: &str = "owner-wake:";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WakeReport {
    pub woken: usize,
    pub busy: usize,
    pub no_session: usize,
    pub failed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WakeState {
    pub at: String,
    pub count: i64,
}

pub fn backoff(count: i64) -> ChronoDuration {
    ChronoDuration::minutes(match count {
        0 | 1 => 1,
        n => (1i64 << (n.min(7) - 1)).min(60),
    })
}

pub fn state_key(wait: i64) -> String {
    format!("{STATE_PREFIX}{wait}")
}

pub fn source(waits: &[i64]) -> Value {
    json!({"kind": "task", "condition": "a task of its own waits", "wake": "owner", "waits": waits})
}

pub fn wake_of(source: Option<&Value>, wait: i64) -> bool {
    let Some(source) = source else { return false };
    source.get("wake").and_then(Value::as_str) == Some("owner") && source.get("waits").and_then(Value::as_array).is_some_and(|waits| waits.iter().any(|w| w.as_i64() == Some(wait)))
}

pub fn next_wake(state: Option<&WakeState>, last_turn: Option<&SessionMessageRow>, wait: i64) -> (Option<DateTime<Utc>>, i64) {
    let other = last_turn.filter(|row| !wake_of(row.source.as_ref(), wait)).and_then(|row| parse_at(&row.at));
    let Some((woken, count)) = state.and_then(|s| Some((parse_at(&s.at)?, s.count))) else { return (None, 1) };
    match other {
        Some(t) if t > woken => (Some(t + backoff(0)), 1),
        _ => (Some(woken + backoff(count)), count + 1),
    }
}

pub fn waiting_for_the_owner(acts: &[ActivityRow], workflow: &str) -> Option<&'static str> {
    let (kind, state) = waited(acts)?;
    if workflow == crate::types::MERGE_WORKFLOW_NAME {
        return (kind == crate::types::WaitKind::Rebase).then_some(TICKET_REBASE);
    }
    kind.continues().then_some(state)
}

pub async fn last_turn(store: &Store, session: &SessionRow) -> anyhow::Result<Option<SessionMessageRow>> {
    let rows = match session.path.as_deref() {
        Some(path) => sandbar_agent::transcript::read_transcript_tail(Path::new(path)).await.map(|tail| tail.rows).unwrap_or_default(),
        None => store.blocking().session_messages(&session.id).await?,
    };
    Ok(rows.into_iter().rev().find(|row| row.role == "user"))
}

async fn states(store: &Store, waits: &[OwnedWaitRow]) -> anyhow::Result<BTreeMap<i64, WakeState>> {
    let open: BTreeSet<i64> = waits.iter().map(|w| w.id).collect();
    let mut out = BTreeMap::new();
    for (key, value) in store.blocking().scheduler_meta_from(STATE_PREFIX).await? {
        let Some(id) = key.strip_prefix(STATE_PREFIX).and_then(|id| id.parse::<i64>().ok()) else { continue };
        if !open.contains(&id) {
            store.blocking().set_scheduler_meta(&key, None).await?;
            continue;
        }
        if let Ok(state) = serde_json::from_str::<WakeState>(&value) {
            out.insert(id, state);
        }
    }
    Ok(out)
}

pub async fn tick(store: &Store, now: DateTime<Utc>, sink: &dyn RoundSink) -> anyhow::Result<WakeReport> {
    let mut report = WakeReport::default();
    let settings = crate::settings::Settings::load_async(store).await;
    let open = store.blocking().owner_waits().await?;
    let states = states(store, &open).await?;
    let task_ids: Vec<String> = open.iter().map(|w| w.task_id.clone()).collect::<BTreeSet<_>>().into_iter().collect();
    let acts = store.blocking().activities_of_tasks(&task_ids).await?;
    let mut by_owner: BTreeMap<(String, String), Vec<(OwnedWaitRow, &'static str)>> = BTreeMap::new();
    for wait in open {
        let Some(state) = acts.get(&wait.task_id).and_then(|rows| waiting_for_the_owner(rows, &wait.workflow)) else { continue };
        by_owner.entry((wait.project.clone(), wait.owner.clone())).or_default().push((wait, state));
    }
    for ((project, owner), waits) in by_owner {
        let Some(session) = store.blocking().bot_by_name(&project, &owner).await? else {
            report.no_session += waits.len();
            continue;
        };
        if session.ended_at.is_some() {
            report.no_session += waits.len();
            continue;
        }
        if sink.is_busy(&session.id).await {
            report.busy += waits.len();
            continue;
        }
        let last = last_turn(store, &session).await?;
        let mut lines = Vec::new();
        let mut due = Vec::new();
        for (wait, state) in waits {
            let stored = states.get(&wait.id);
            let (at, count) = next_wake(stored, last.as_ref(), wait.id);
            if at.is_none_or(|at| now >= at) {
                let line = TaskEvent::Waiting.line(&wait.task_id);
                lines.push(if count > 1 { format!("{line}: {state} (this is wake {count}: the task still waited after the last round)") } else { format!("{line}: {state}") });
                due.push((wait.id, count));
            }
        }
        if due.is_empty() {
            continue;
        }
        let text = format!("{}\n{PROMPT}", lines.join("\n"));
        let ids: Vec<i64> = due.iter().map(|(id, _)| *id).collect();
        let delivered = match crate::reopen::at_wake(store, &session, &settings).await {
            Some(reason) => sink.reopen(store, &session, text, source(&ids), reason, now).await,
            None => sink.deliver_wake(&session, text, source(&ids)).await,
        };
        match delivered {
            Ok(()) => {
                for (id, count) in due {
                    let state = WakeState { at: fmt_at(now), count };
                    store.blocking().set_scheduler_meta(&state_key(id), Some(&serde_json::to_string(&state)?)).await?;
                }
                report.woken += ids.len();
            }
            Err(_) => report.failed += ids.len(),
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests;
