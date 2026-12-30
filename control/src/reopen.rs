#![allow(unreachable_pub)]
use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::settings::Settings;
use crate::store::{Handover, SessionRow, Store};
use crate::subscriptions::RoundSink;

pub const REOPENED: &str = "reopened";

pub const HANDOVER_REQUEST: &str = "Write your hand-over: the state of your work toward your goal, what is open and waits on whom, and what you learned that stays true. Plain text, as long as it needs to be: it is all your next session starts from.";

pub const NOT_A_PERSON: &str = "The control plane wrote this message; it is not a person's.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StaleReason {
    GoalChanged,
    Threshold { tokens: i64, at: i64 },
    Person,
}

impl StaleReason {
    pub fn because(self, session: &SessionRow) -> String {
        match self {
            StaleReason::GoalChanged if goal_of(session).is_some() => "its goal was set again after it opened".to_owned(),
            StaleReason::GoalChanged => "its goal was cleared after it opened".to_owned(),
            StaleReason::Threshold { tokens, at } => {
                format!("the input of its last model call, {tokens} tokens as the provider counted it, is at the {at} tokens from which a bot's session is reopened")
            }
            StaleReason::Person => "a person reopened it".to_owned(),
        }
    }
}

fn time(text: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text).ok().map(|t| t.with_timezone(&Utc))
}

pub fn fmt(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn goal_of(session: &SessionRow) -> Option<&str> {
    session.bot_goal.as_deref().map(str::trim).filter(|g| !g.is_empty())
}

pub fn stale(session: &SessionRow, settings: &Settings, last_call_tokens: Option<i64>) -> Option<StaleReason> {
    if session.kind != "bot" || session.bot_name.is_none() || !settings.bot_auto_reopen {
        return None;
    }
    let goal_set_again =
        time(&session.created_at).is_some_and(|opened| session.bot_goal_at.as_deref().and_then(time).is_some_and(|set| set > opened));
    if goal_set_again {
        return Some(StaleReason::GoalChanged);
    }
    let tokens = last_call_tokens?;
    (tokens >= settings.bot_reopen_at_tokens).then_some(StaleReason::Threshold { tokens, at: settings.bot_reopen_at_tokens })
}

pub async fn at_wake(store: &Store, session: &SessionRow, settings: &Settings) -> Option<StaleReason> {
    if !settings.bot_auto_reopen || session.kind != "bot" {
        return None;
    }
    let last_call = last_call_tokens(store, session).await;
    stale(session, settings, last_call)
}

pub async fn last_call_tokens(store: &Store, session: &SessionRow) -> Option<i64> {
    let usage = crate::sessions::session_context(store, session, crate::gateway::DEFAULT_CONTEXT_WINDOW).await.ok()?;
    (usage.turns > 0).then(|| usage.used_tokens.saturating_sub(i64::try_from(usage.summarised_tokens).unwrap_or(i64::MAX)))
}

pub fn handover_request(reason: StaleReason, session: &SessionRow) -> String {
    let goal = match (reason, goal_of(session)) {
        (StaleReason::GoalChanged, Some(goal)) => format!(" Your goal is now: {goal}"),
        (StaleReason::GoalChanged, None) => " You have no goal now; a person cleared it".to_owned(),
        _ => String::new(),
    };
    format!(
        "{NOT_A_PERSON} This session is being reopened because {}, so this is its last turn: a new session of yours continues from the hand-over you write now.{goal}\n\n{HANDOVER_REQUEST}",
        reason.because(session)
    )
}

pub fn successor(old: &SessionRow, handover_text: &str, at: &str) -> SessionRow {
    SessionRow {
        id: crate::ids::new_task_id(),
        project: old.project.clone(),
        role: old.role.clone(),
        title: old.title.clone(),
        model: old.model.clone(),
        thinking: old.thinking.clone(),
        permission: old.permission.clone(),
        created_at: at.to_owned(),
        ended_at: None,
        agent_session: None,
        gateway_token_id: None,
        api_token_hash: None,
        kind: "bot".into(),
        path: None,
        bot_name: old.bot_name.clone(),
        bot_goal: old.bot_goal.clone(),
        history_window: old.history_window,
        history_refresh: old.history_refresh,
        ended_reason: None,
        reopened_as: None,
        handover: Some(Handover { text: handover_text.trim().to_owned(), at: at.to_owned(), from_session: old.id.clone() }),
        bot_goal_at: old.bot_goal.as_ref().map(|_| at.to_owned()),
    }
}

pub fn opening_message(old: &SessionRow, new: &SessionRow, reason: StaleReason) -> String {
    let name = new.bot_name.as_deref().unwrap_or(new.title.as_str()).trim();
    let goal = match goal_of(new) {
        Some(goal) => format!("Your goal carries over unchanged: {goal}"),
        None => "You have no goal; a person may set one".to_owned(),
    };
    let kept = match new.handover.as_ref().filter(|h| !h.text.trim().is_empty()) {
        Some(h) => format!("Its hand-over, recorded at {}, is all this session starts from:\n\n{}", h.at, h.text),
        None => "Its hand-over turn ended without text, so there is no hand-over: start from your goal and from the project as you find it.".to_owned(),
    };
    format!(
        "{NOT_A_PERSON} This is a new session for {name}, the same bot with the same model: it continues session {}, opened at {}, which is closed now because {}. {goal}. {kept}",
        old.id,
        old.created_at,
        reason.because(old)
    )
}

fn reopen_now(store: &Store, old: &SessionRow, handover_text: &str, at: &str) -> Result<SessionRow, String> {
    let mut last = String::new();
    for _ in 0..4 {
        let new = successor(old, handover_text, at);
        match store.reopen_session(&old.id, &new, at) {
            Ok(()) => {
                if let Err(e) = crate::subscriptions::ensure_default_task_subscriptions(store, &new) {
                    eprintln!("[scheduler] default task subscriptions of session {} could not be ensured after reopen: {e:#}", new.id);
                }
                return Ok(new);
            }
            Err(e) if e.to_string().contains("session.id") => last = e.to_string(),
            Err(e) => return Err(e.to_string()),
        }
    }
    Err(last)
}

pub async fn run<S: RoundSink + ?Sized>(
    store: &Store,
    sink: &S,
    old: &SessionRow,
    wake: Option<(String, Value)>,
    reason: StaleReason,
    now: DateTime<Utc>,
) -> Result<SessionRow, String> {
    let text = sink.hand_over(old, &handover_request(reason, old)).await?;
    let (reopen_store, reopen_old, reopen_at) = (store.clone(), old.clone(), fmt(now));
    let new = reopen_store
        .blocking()
        .run(move |store| reopen_now(store, &reopen_old, &text, &reopen_at))
        .await
        .map_err(|e| e.to_string())??;
    if let Err(e) = sink.open_with(&new, &opening_message(old, &new, reason)).await {
        eprintln!("[scheduler] the opening of session {}, which continues {}, could not be written: {e}", new.id, old.id);
    }
    let Some((wake, source)) = wake else { return Ok(new) };
    sink.deliver_wake(&new, wake, source).await.map_err(|e| format!("session {} (continuing {}): {e}", new.id, old.id))?;
    Ok(new)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bot(id: &str, opened: &str, goal: Option<&str>, goal_at: Option<&str>) -> SessionRow {
        SessionRow {
            id: id.into(),
            project: "p".into(),
            role: "bot".into(),
            title: "nightwatch (p)".into(),
            model: "m".into(),
            thinking: "high".into(),
            permission: "workspace-write".into(),
            created_at: opened.into(),
            ended_at: None,
            agent_session: None,
            gateway_token_id: None,
            kind: "bot".into(),
            path: None,
            bot_name: Some("nightwatch".into()),
            bot_goal: goal.map(str::to_owned),
            history_window: Some(120_000),
            history_refresh: Some(30_000),
            ended_reason: None,
            reopened_as: None,
            handover: None,
            bot_goal_at: goal_at.map(str::to_owned),
            api_token_hash: None,
        }
    }

    const TWO_DAYS_OLD: &str = "2026-12-19T00:00:00Z";

    fn on() -> Settings {
        Settings { bot_auto_reopen: true, ..Settings::default() }
    }

    #[test]
    fn with_the_setting_off_no_session_is_stale_however_old_regoaled_or_large_its_last_call() {
        let off = Settings::default();
        let old = bot("261221-b001", TWO_DAYS_OLD, Some("watch"), Some(TWO_DAYS_OLD));
        assert_eq!(stale(&old, &off, Some(900_000)), None, "two days old and far over the threshold");
        assert_eq!(stale(&old, &off, None), None);
        let regoaled = bot("261221-b002", TWO_DAYS_OLD, Some("new watch"), Some("2026-12-20T01:00:00Z"));
        assert_eq!(stale(&regoaled, &off, Some(900_000)), None, "a goal set after it opened");
        assert_eq!(stale(&regoaled, &off, None), None);
    }

    #[test]
    fn with_the_setting_on_the_last_call_s_input_at_or_over_the_threshold_reopens_whatever_the_age() {
        let at_default = Settings { bot_auto_reopen: true, ..Settings::default() };
        assert_eq!(at_default.bot_reopen_at_tokens, 75_000);
        let old = bot("261221-b003", TWO_DAYS_OLD, Some("watch"), Some(TWO_DAYS_OLD));
        assert_eq!(stale(&old, &at_default, Some(75_000)), Some(StaleReason::Threshold { tokens: 75_000, at: 75_000 }), "at the figure");
        assert_eq!(stale(&old, &at_default, Some(87_000)), Some(StaleReason::Threshold { tokens: 87_000, at: 75_000 }), "above it");
        assert_eq!(stale(&old, &at_default, Some(74_999)), None, "below it");
        let this_morning = bot("261221-b004", "2026-12-21T11:00:00Z", Some("watch"), Some("2026-12-21T11:00:00Z"));
        assert_eq!(stale(&this_morning, &at_default, Some(75_000)), Some(StaleReason::Threshold { tokens: 75_000, at: 75_000 }), "an hour old");
        assert_eq!(stale(&this_morning, &at_default, Some(74_999)), None, "an hour old and below it");
        let unmeasured = bot("261221-b005", TWO_DAYS_OLD, Some("watch"), None);
        assert_eq!(stale(&unmeasured, &at_default, None), None, "no model call yet: nothing is measured");
        let moved = Settings { bot_auto_reopen: true, bot_reopen_at_tokens: 100_000, ..Settings::default() };
        assert_eq!(stale(&old, &moved, Some(87_000)), None, "the figure is the setting's, not a constant");
        assert_eq!(stale(&old, &moved, Some(100_000)), Some(StaleReason::Threshold { tokens: 100_000, at: 100_000 }));
    }

    #[test]
    fn a_goal_set_again_names_itself_first_and_only_a_bot_s_session_is_a_candidate() {
        let regoaled = bot("261221-b006", "2026-12-21T10:00:00Z", Some("new watch"), Some("2026-12-21T11:00:00Z"));
        assert_eq!(stale(&regoaled, &on(), None), Some(StaleReason::GoalChanged), "fresh, no call measured, a goal set after the open");
        assert_eq!(stale(&regoaled, &on(), Some(900_000)), Some(StaleReason::GoalChanged), "the goal names itself first");
        let same_goal = bot("261221-b007", TWO_DAYS_OLD, Some("watch"), Some(TWO_DAYS_OLD));
        assert_eq!(stale(&same_goal, &on(), Some(10_000)), None, "a goal timed at the open is not a goal set again");
        let cleared = bot("261221-b008", "2026-12-21T10:00:00Z", None, Some("2026-12-21T11:00:00Z"));
        assert_eq!(stale(&cleared, &on(), None), Some(StaleReason::GoalChanged), "a cleared goal is a goal set again");
        let mut person = bot("261221-c001", "2026-12-01T00:00:00Z", None, None);
        person.kind = "chat".into();
        person.bot_name = None;
        assert_eq!(stale(&person, &on(), Some(900_000)), None, "a person's session is never reopened");
        let mut nameless = bot("261221-b009", "2026-12-01T00:00:00Z", Some("watch"), None);
        nameless.bot_name = None;
        assert_eq!(stale(&nameless, &on(), Some(900_000)), None, "a session with no bot name is not a bot's");
        let broken = bot("261221-b010", "yesterday", Some("watch"), None);
        assert_eq!(stale(&broken, &on(), None), None, "a time that cannot be read says nothing");
        assert_eq!(stale(&broken, &on(), Some(900_000)), Some(StaleReason::Threshold { tokens: 900_000, at: 75_000 }), "but a measured call is still a measured call");
    }

    #[test]
    fn the_hand_over_request_carries_the_fixed_wording_and_names_why_the_session_is_reopened() {
        let measured = bot("261221-b011", "2026-12-21T08:00:00Z", Some("keep the suite green"), Some("2026-12-21T08:00:00Z"));
        let over = StaleReason::Threshold { tokens: 87_000, at: 75_000 };
        let text = handover_request(over, &measured);
        assert!(text.ends_with(HANDOVER_REQUEST), "{text}");
        assert!(text.starts_with(NOT_A_PERSON), "{text}");
        assert!(text.contains("so this is its last turn"), "{text}");
        assert!(text.contains("because the input of its last model call, 87000 tokens as the provider counted it, is at the 75000 tokens from which a bot's session is reopened, so this is its last turn"), "{text}");
        assert!(!text.contains("keep the suite green"), "a session over the threshold is not told its own goal as news: {text}");
        let text = handover_request(StaleReason::Person, &measured);
        assert!(text.contains("because a person reopened it, so this is its last turn") && text.ends_with(HANDOVER_REQUEST), "the turn is told a person asked: {text}");
        assert!(text.starts_with(NOT_A_PERSON), "and that these words are the control plane's: {text}");
        assert!(!text.contains("keep the suite green"), "{text}");
        let regoaled = bot("261221-b012", "2026-12-13T00:00:00Z", Some("keep the fault suite green"), Some("2026-12-13T01:00:00Z"));
        let text = handover_request(StaleReason::GoalChanged, &regoaled);
        assert!(text.contains("Your goal is now: keep the fault suite green"), "the turn is told the new goal: {text}");
        assert!(text.contains("set again after it opened") && text.ends_with(HANDOVER_REQUEST), "{text}");
        let cleared = bot("261221-b013", "2026-12-13T00:00:00Z", None, Some("2026-12-13T01:00:00Z"));
        let text = handover_request(StaleReason::GoalChanged, &cleared);
        assert!(text.contains("no goal now") && text.contains("cleared after it opened"), "{text}");
    }

    #[test]
    fn the_successor_is_the_same_bot_with_the_hand_over_and_the_opening_names_what_it_continues() {
        let old = bot("261221-b014", "2026-12-13T00:00:00Z", Some("keep the suite green"), Some("2026-12-13T00:00:00Z"));
        let at = "2026-12-14T02:00:00Z";
        let new = successor(&old, "  the suite is green; the flaky test is mine  ", at);
        assert_ne!(new.id, old.id);
        assert_eq!((new.kind.as_str(), new.project.as_str(), new.role.as_str()), ("bot", "p", "bot"));
        assert_eq!((new.model.as_str(), new.thinking.as_str(), new.permission.as_str()), ("m", "high", "workspace-write"));
        assert_eq!((new.title.as_str(), new.bot_name.as_deref(), new.bot_goal.as_deref()), (old.title.as_str(), Some("nightwatch"), Some("keep the suite green")));
        assert_eq!((new.history_window, new.history_refresh), (old.history_window, old.history_refresh), "the same session budget");
        assert_eq!((new.created_at.as_str(), new.ended_at.clone(), new.path.clone(), new.api_token_hash.clone()), (at, None, None, None));
        assert_eq!(new.bot_goal_at.as_deref(), Some(at), "the goal it opens with is not a goal set again");
        let handover = new.handover.as_ref().expect("the hand-over is kept on the bot");
        assert_eq!((handover.text.as_str(), handover.at.as_str(), handover.from_session.as_str()), ("the suite is green; the flaky test is mine", at, "261221-b014"));
        let opening = opening_message(&old, &new, StaleReason::Threshold { tokens: 87_000, at: 75_000 });
        assert!(opening.starts_with(NOT_A_PERSON), "{opening}");
        assert!(opening.contains("continues session 261221-b014, opened at 2026-12-13T00:00:00Z"), "it says which session it continues and from when: {opening}");
        assert!(opening.contains("closed now because the input of its last model call, 87000 tokens as the provider counted it, is at the 75000 tokens from which a bot's session is reopened."), "{opening}");
        assert!(opening.contains("Your goal carries over unchanged: keep the suite green"), "it carries the goal: {opening}");
        assert!(opening.contains("recorded at 2026-12-14T02:00:00Z, is all this session starts from:\n\nthe suite is green; the flaky test is mine"), "and the hand-over: {opening}");
        let opening = opening_message(&old, &new, StaleReason::Person);
        assert!(opening.contains("closed now because a person reopened it."), "{opening}");
        assert!(opening.contains("Its hand-over, recorded at"), "{opening}");
        let empty = successor(&old, "   ", at);
        let opening = opening_message(&old, &empty, StaleReason::GoalChanged);
        assert_eq!(empty.handover.as_ref().map(|h| h.text.as_str()), Some(""), "a turn without text leaves the hand-over empty");
        assert!(opening.contains("ended without text, so there is no hand-over") && opening.contains("its goal was set again after it opened"), "{opening}");
        let cleared = bot("261221-b015", "2026-12-13T00:00:00Z", None, Some("2026-12-13T01:00:00Z"));
        let opening = opening_message(&cleared, &successor(&cleared, "notes", at), StaleReason::GoalChanged);
        assert!(opening.contains("You have no goal") && opening.contains("its goal was cleared after it opened"), "{opening}");
    }

    #[tokio::test]
    async fn the_last_call_s_input_is_what_the_provider_counted_not_what_the_summary_covers() {
        use serde_json::json;
        use std::path::Path;

        let dir = crate::test_dir("reopen-last-call");
        let store = Store::open(&dir).unwrap();
        let mut session = bot("261221-b016", TWO_DAYS_OLD, Some("watch"), Some(TWO_DAYS_OLD));
        store.insert_session(&session).unwrap();
        assert_eq!(last_call_tokens(&store, &session).await, None, "no transcript and no rows: nothing is measured");
        assert_eq!(stale(&session, &on(), None), None);
        let row = |role: &str, usage: Option<serde_json::Value>| crate::store::SessionMessageRow {
            id: 0,
            session_id: session.id.clone(),
            at: TWO_DAYS_OLD.to_owned(),
            role: role.into(),
            text: "a line".into(),
            source: None,
            model: None,
            status: None,
            usage,
            turns: None,
            context: None,
            meter: None,
            history_cap: None,
            history_dropped: None,
            attachments: None,
            tool_calls: None,
            permission: None,
        };
        store.insert_session_message(&row("user", None)).unwrap();
        store.insert_session_message(&row("assistant", Some(json!({"input": 12_000, "output": 300, "cached": 75_000})))).unwrap();
        assert_eq!(last_call_tokens(&store, &session).await, Some(87_000), "the old rows name input and cache read together");
        assert_eq!(stale(&session, &on(), last_call_tokens(&store, &session).await), Some(StaleReason::Threshold { tokens: 87_000, at: 75_000 }));
        let path = dir.join("sessions").join("bot").join("transcript.jsonl");
        crate::sessions::create_transcript(&path, &session.id, Path::new("/nowhere")).await.unwrap();
        let call = |id: &str, seq: i64, parent: serde_json::Value, at: i64, input: i64, cache_read: i64, cache_write: i64| {
            let mut reply = rpi_ai::types::AssistantMessage::empty(rpi_ai::types::Api::OpenaiCompletions, "sandbar-gateway", "m", at);
            reply.usage = rpi_ai::types::Usage { input, cache_read, cache_write, ..rpi_ai::types::Usage::zero() };
            json!({"kind": "entry", "lane": "main", "type": "message", "id": id, "seq": seq, "parentId": parent, "timestamp": at, "message": serde_json::to_value(rpi_agent::AgentMessage::Assistant(Box::new(reply))).unwrap()})
        };
        let summary = json!({"kind": "entry", "lane": "main", "type": "custom", "id": "history", "seq": 3, "parentId": "a2", "timestamp": 3, "customType": "sandbar.history", "data": {"summary": "what came before", "summarised_tokens": 500_000, "upto": "a1"}});
        let mut text = std::fs::read_to_string(&path).unwrap();
        for line in [call("a1", 1, serde_json::Value::Null, 1, 80_000, 0, 0), call("a2", 2, json!("a1"), 2, 1_000, 2_000, 300), summary] {
            text.push_str(&line.to_string());
            text.push('\n');
        }
        std::fs::write(&path, text).unwrap();
        session.path = Some(path.to_string_lossy().into_owned());
        assert_eq!(last_call_tokens(&store, &session).await, Some(3_300), "the last call's input, cache read and cache write; neither the call before nor the summary");
        assert_eq!(stale(&session, &on(), last_call_tokens(&store, &session).await), None, "3,300 is under the default threshold, however large the conversation");
        let moved = Settings { bot_auto_reopen: true, bot_reopen_at_tokens: 3_300, ..Settings::default() };
        assert_eq!(stale(&session, &moved, last_call_tokens(&store, &session).await), Some(StaleReason::Threshold { tokens: 3_300, at: 3_300 }));
    }
}
