use super::*;
use sandbar_agent::round_token::{Renewal, RoundToken};
use sandbar_agent::services::IssuedToken;
use sandbar_agent::usage::{Figures, GATEWAY_USAGE_MISSING, USAGE_SOURCE_GATEWAY, USAGE_SOURCE_NONE, agent_usage_since, classes_of, disagreement_event, disagreement_line, moved_from_of, sources_of};

pub(crate) struct RoundUsageIn<'a> {
    pub task: &'a str,
    pub role: &'a str,
    pub round: i64,
    pub token_ids: &'a [String],
    pub transcript: &'a Path,
    pub since_ms: i64,
}

impl Acts {
    pub(crate) async fn issue_round_token(c: &Ctx, task: &str, project: &str) -> anyhow::Result<crate::gateway::Issued> {
        let owner = task_bot(c, task).await;
        c.gateway.issue_for(task, project, TOKEN_TTL_S, owner.as_deref()).await
    }

    pub(crate) async fn round_lease(c: &Ctx, act: i64, kind: &str, issued: &crate::gateway::Issued) -> Arc<RoundToken> {
        let owner = task_bot(c, &issued.task_id).await;
        let lease = RoundToken::renewing(
            IssuedToken { id: issued.id.clone(), token: issued.token.clone(), expires_at: issued.expires_at },
            Renewal { task_id: issued.task_id.clone(), project: issued.project.clone(), ttl_s: TOKEN_TTL_S, bot: owner },
            Arc::new(c.gateway.clone()),
        );
        let store = c.store.clone();
        let events = c.events.clone();
        let task = issued.task_id.clone();
        let kind = kind.to_owned();
        lease.on_renewed(move |tokens| {
            let ids: Vec<String> = tokens.iter().map(|t| t.id.clone()).collect();
            let (store, events, task, kind) = (store.clone(), events.clone(), task.clone(), kind.clone());
            Box::pin(async move {
                if let Err(e) = store.blocking().set_activity_tokens(act, &Acts::tokens_named(&ids), None).await {
                    eprintln!("[{kind}] activity {act}: a renewed gateway token could not be recorded: {e}");
                }
                events.push(&task, "token", json!({"kind": kind, "activity_id": act, "renewed": true, "previous": ids.iter().rev().nth(1), "current": ids.last(), "token_ids": ids}));
            })
        });
        Arc::new(lease)
    }

    pub(crate) fn tokens_named(ids: &[String]) -> Value {
        json!({ "token_id": ids.first(), "token_ids": ids })
    }

    pub(crate) async fn revoke_round_tokens(c: &Ctx, ids: &[String]) -> String {
        let one = ids.len() == 1;
        let mut said = Vec::new();
        for id in ids {
            said.push(match c.gateway.revoke(id).await {
                Ok(word) if one => word.to_owned(),
                Ok(word) => format!("{id}: {word}"),
                Err(e) if one => format!("NOT revoked: {e}"),
                Err(e) => format!("{id}: NOT revoked: {e}"),
            });
        }
        said.join("; ")
    }

    pub(crate) async fn round_tokens(c: &Ctx, round: RoundUsageIn<'_>) -> Value {
        let answers: Vec<Value> = futures::future::join_all(round.token_ids.iter().map(|id| c.gateway.usage(id))).await.into_iter().flatten().collect();
        let answered = (!answers.is_empty()).then(|| merge_usage(&answers));
        let rows = answered.as_ref().map(Figures::of_gateway);
        let known = rows.is_some_and(|rows| rows.known());
        let mut tokens = json!({
            "input": rows.map(|rows| rows.input), "output": rows.map(|rows| rows.output), "cached": rows.map(|rows| rows.cached),
            "requests": answered.as_ref().and_then(|usage| usage.get("requests")).cloned().unwrap_or(Value::Null),
            "token_id": round.token_ids.first(),
            "token_ids": round.token_ids,
            "sources": answered.as_ref().map(sources_of).unwrap_or_default(),
            "moved_from": answered.as_ref().map(moved_from_of).unwrap_or_default(),
            "usage_source": if known { USAGE_SOURCE_GATEWAY } else { USAGE_SOURCE_NONE },
        });
        if let Some(classes) = answered.as_ref().and_then(classes_of) {
            tokens["classes"] = classes;
        }
        if !known {
            tokens["usage_missing"] = json!(GATEWAY_USAGE_MISSING);
        }
        if crate::sessions::fake_model_url().is_none() && known {
            if let Some(agent) = agent_usage_since(round.transcript, round.since_ms).await {
                let gateway = rows.unwrap_or_default();
                if agent.disagrees_with(&gateway) {
                    tokens["usage_disagreement"] = json!(disagreement_line(&agent, &gateway));
                    c.events.push(round.task, "usage_disagreement", disagreement_event(round.role, round.round, &agent, &gateway));
                }
            }
        }
        tokens
    }

    pub(crate) async fn announce_cap(c: &Ctx, task: &str) -> Vec<String> {
        let activity = match c.store.blocking().activities_of(task).await {
            Ok(activity) => activity,
            Err(e) => {
                eprintln!("[usage] task {task}: a round closed and its rows could not be read for the cap: {e}");
                return Vec::new();
            }
        };
        let rows = match c.gateway.usage_rows(task).await {
            Ok(rows) => rows,
            Err(e) => {
                eprintln!("[usage] task {task}: a round closed and the gateway's rows could not be read for the cap: {e:#}");
                return Vec::new();
            }
        };
        let report = crate::usage::report(task, &activity, &rows, chrono::Utc::now().timestamp());
        crate::usage::announce(task, &report.buckets, report.cap)
    }
}

pub(crate) fn merge_usage(answers: &[Value]) -> Value {
    let mut merged = json!({});
    for answer in answers {
        merge_into(&mut merged, answer);
    }
    merged
}

fn merge_into(into: &mut Value, from: &Value) {
    match (into, from) {
        (Value::Object(into), Value::Object(from)) => {
            for (key, value) in from {
                merge_into(into.entry(key.clone()).or_insert(Value::Null), value);
            }
        }
        (Value::Number(into), Value::Number(from)) => match (into.as_i64(), from.as_i64()) {
            (Some(a), Some(b)) => *into = serde_json::Number::from(a.saturating_add(b)),
            _ => *into = from.clone(),
        },
        (Value::Array(into), Value::Array(from)) => into.extend(from.iter().cloned()),
        (into, from) => *into = from.clone(),
    }
}

pub(crate) async fn task_bot(c: &Ctx, task: &str) -> Option<String> {
    c.store
        .blocking()
        .task(task)
        .await
        .ok()
        .flatten()
        .and_then(|t| t.owner)
        .map(|owner| owner.trim().to_owned())
        .filter(|owner| !owner.is_empty())
}
