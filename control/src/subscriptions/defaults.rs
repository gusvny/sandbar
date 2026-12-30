use chrono::Utc;
use serde_json::json;

use crate::store::{SessionRow, Store, SubscriptionRow};

use super::{TaskEvent, config_for, fmt_at, parse_task_condition, source_kind};

pub const DEFAULT_LANDED_PROMPT: &str = "A task of yours landed: check whether anything else of yours is ready, and keep the work moving toward the goal. One line on what moved.";
pub const DEFAULT_VERIFICATION_RED_PROMPT: &str = "A verification on one of your tasks went red: inspect what failed and keep the work moving toward the goal. One line on what you are doing.";

fn is_bot_session(session: &SessionRow) -> bool {
    session.kind == "bot" && session.bot_name.is_some()
}

pub fn ensure_default_task_subscriptions(store: &Store, session: &SessionRow) -> anyhow::Result<usize> {
    let limit = config_for(store, &session.project).max_subscriptions;
    ensure_default_task_subscriptions_with_limit(store, session, limit)
}

pub(crate) fn ensure_default_task_subscriptions_with_limit(store: &Store, session: &SessionRow, max_subscriptions: i64) -> anyhow::Result<usize> {
    if !is_bot_session(session) || session.ended_at.is_some() {
        return Ok(0);
    }
    let existing = store.subscriptions_of(&session.id)?;
    let mut active_count = store.active_subscription_count(&session.id)?;
    let defaults = [
        (TaskEvent::Landed, "landed", json!({"event": "landed", "owned_only": true}), DEFAULT_LANDED_PROMPT),
        (TaskEvent::VerificationRed, "verification_red", json!({"event": "verification_red", "owned_only": true}), DEFAULT_VERIFICATION_RED_PROMPT),
    ];
    let mut created = 0;
    for (event, name, condition, prompt) in defaults {
        let present = existing.iter().any(|s| {
            s.active && source_kind(&s.source) == Some("task") && parse_task_condition(&s.condition).is_ok_and(|spec| spec.event == event)
        });
        if present {
            continue;
        }
        if active_count >= max_subscriptions {
            eprintln!("[subscriptions] session {} has {active_count} active subscription(s), limit {max_subscriptions}: skipping default {name} subscription", session.id);
            continue;
        }
        let last_event_id = store.max_activity_id()?;
        let mut inserted = false;
        for _ in 0..8 {
            let row = SubscriptionRow {
                id: crate::ids::new_task_id(),
                session_id: session.id.clone(),
                source: json!({"kind": "task"}),
                condition: condition.clone(),
                prompt: prompt.to_owned(),
                created_by: "host".to_owned(),
                created_at: fmt_at(Utc::now()),
                expires_at: None,
                once: false,
                active: true,
                next_due_at: None,
                last_event_id,
                open_event_ids: Vec::new(),
                coalesced: 0,
                coalesced_text: None,
                state: "active".to_owned(),
                last_fired_at: None,
                looked_at: None,
            };
            match store.insert_subscription(&row) {
                Ok(()) => {
                    inserted = true;
                    break;
                }
                Err(e) if e.to_string().contains("UNIQUE") => continue,
                Err(e) => return Err(e),
            }
        }
        if !inserted {
            anyhow::bail!("could not draw a free subscription id for the default {name} subscription");
        }
        active_count += 1;
        created += 1;
    }
    Ok(created)
}

pub fn backfill_default_task_subscriptions(store: &Store) -> anyhow::Result<usize> {
    let mut total = 0;
    for session in store.sessions_of_kinds(None, &["bot"], 1000)? {
        if session.ended_at.is_none() && is_bot_session(&session) {
            total += ensure_default_task_subscriptions(store, &session)?;
        }
    }
    Ok(total)
}
