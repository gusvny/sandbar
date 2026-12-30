//! Subscriptions: a session can be woken by a time or by a task event (261204-P9w9).
//!
//! A subscription is a row in the store, not a cron file: `{source, condition, prompt}` on a
//! session, with who created it, when it expires and whether it is one-shot. The scheduler
//! runs in the control plane: at start and on every clock tick it computes the next due
//! subscription and posts one round into the bot's session through the same turn machinery a
//! person's message uses. Between rounds there is no process, only rows and the next due time.
//! An activity row is inserted when its step *starts* and finished in place, so a completion is
//! a change to a row, not a new one: the event source keeps the ids of the rows it read while
//! they were still running and looks at them again, so a verification that turns red after it
//! ran for longer than a tick still wakes the bot it belongs to.
//!
//! The guards are the design's, all of them: a busy session coalesces its fires into one
//! later round that says how many there were; a subscription expires (7 days by default) and
//! a one-shot deletes itself; a session that ends closes its subscriptions; a restart recovers
//! from the store, fires a time subscription missed by less than ten minutes once late, and
//! records older ones as missed; task events that happened while the control plane was down
//! are recorded as missed, never fired. A bot's day has a token ceiling (40M by default): a
//! wake-up that finds it spent writes one line and starts nothing. A bot may have at most
//! three of its tasks running at once; a wake-up that would exceed it waits for the next tick
//! and says so once. A bot may create subscriptions only on its own session and not one that
//! fires more often than the project's floor.
//!
//! A wake-up one of those two guards holds back is *owed*, not gone: the row keeps its past
//! due time and the next tick tries it again, and a marker in the store (see
//! [`Engine::hold`]) keeps the growing lateness from being read as "the control plane was not
//! there" — a held wake-up fires once the guard clears, however long that takes, and a restart
//! finds it still owed. A session that is busy as well does not release the marker or move the
//! due time: the wake-up is still owed to the guard, and its round still says which guard held
//! it and for how long — whatever the lateness, not only once it passes a minute. Fires that
//! coalesced while the session was busy are owed the same way:
//! the row keeps them in `coalesced` and the next tick — or a restart — delivers that one round
//! as soon as the session is free, instead of waiting for the subscription's next occurrence.
//! A row can owe both at once and the two obligations are kept apart: an occurrence that came
//! due while the control plane was down is recorded as missed even when the row also owes a
//! coalesced round, which is delivered late and is not recorded as missed. An occurrence the
//! grace still covers is neither missed nor dropped: it fires late as that same one round — the
//! session takes one round at a time — and the round names it, while the count stays the fires
//! that came while the session was busy. A one-shot is the exception — its `coalesced` fire *is*
//! its only occurrence, so the owed round is that occurrence, delivered late.
#![allow(unreachable_pub)]
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use async_trait::async_trait;
use chrono::{DateTime, Datelike, Duration as ChronoDuration, Local, TimeZone, Utc};
use serde_json::{Value, json};

use crate::project::ProjectFile;
use crate::store::{ActivityRow, SessionRow, Store, SubscriptionLogRow, SubscriptionRow, TaskEventRow};

/// At most this many active subscriptions per session unless the project file says otherwise.
pub const DEFAULT_MAX_SUBSCRIPTIONS: i64 = 8;
/// A subscription lives this many days unless it names an expiry.
pub const DEFAULT_EXPIRY_DAYS: i64 = 7;
/// At most this many of a bot's tasks run at once unless the project file says otherwise.
pub const DEFAULT_MAX_RUNNING_TASKS: i64 = 3;
/// A bot may not create a repeating subscription that fires more often than this.
pub const DEFAULT_MIN_INTERVAL_S: u64 = 300;
/// A time subscription missed by less than this fires once, late; older ones are missed.
pub const MISSED_GRACE_S: i64 = 600;
/// Lateness below this is the ordinary tick granularity, not a late fire — unless a guard held
/// the wake-up, which is named and timed whatever the lateness.
pub const LATE_AFTER_S: i64 = 60;

/// The scheduler limits the project file may set (`[bots]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotConfig {
    pub max_subscriptions: i64,
    pub expiry_days: i64,
    pub max_running_tasks: i64,
    pub min_interval_s: u64,
}

impl Default for BotConfig {
    fn default() -> Self {
        Self {
            max_subscriptions: DEFAULT_MAX_SUBSCRIPTIONS,
            expiry_days: DEFAULT_EXPIRY_DAYS,
            max_running_tasks: DEFAULT_MAX_RUNNING_TASKS,
            min_interval_s: DEFAULT_MIN_INTERVAL_S,
        }
    }
}

impl BotConfig {
    pub fn from_project(p: &ProjectFile) -> BotConfig {
        let d = BotConfig::default();
        let Some(b) = &p.bots else { return d };
        BotConfig {
            max_subscriptions: b.max_subscriptions.map(i64::from).unwrap_or(d.max_subscriptions),
            expiry_days: b.expiry_days.map(i64::from).unwrap_or(d.expiry_days),
            max_running_tasks: b.max_running_tasks.map(i64::from).unwrap_or(d.max_running_tasks),
            min_interval_s: b.min_interval_s.unwrap_or(d.min_interval_s),
        }
    }
}

/// The config of one project, read from its `sandbar.project`; the defaults on any failure
/// (a project that cannot load still gets a working scheduler, never an unlimited one).
pub fn config_for(store: &Store, project: &str) -> BotConfig {
    store
        .project(project)
        .ok()
        .flatten()
        .and_then(|p| crate::project::load_workspace(Path::new(&p.workspace)).ok())
        .map(|l| BotConfig::from_project(&l.project))
        .unwrap_or_default()
}

/// The config of every registered project, for one scheduler tick.
pub fn configs_for(store: &Store) -> BTreeMap<String, BotConfig> {
    let mut out = BTreeMap::new();
    for p in store.projects().unwrap_or_default() {
        out.insert(p.id.clone(), config_for(store, &p.id));
    }
    out
}

pub async fn check_round_slot(store: &Store, configs: &BTreeMap<String, BotConfig>, task: &str, round: i64, sink: &dyn RoundSink) -> anyhow::Result<crate::types::RoundSlotOut> {
    let t = store.blocking().task(task).await?.ok_or_else(|| anyhow::anyhow!("task {task} not found"))?;
    let Some(bot) = t.owner.clone().filter(|o| !o.trim().is_empty()) else {
        let slot = store.blocking().start_round_slot(&t.id, round).await?;
        return Ok(slot);
    };
    let cfg = configs.get(&t.project).cloned().unwrap_or_default();
    let slot = store.blocking().round_slot(&t.id, &t.project, &bot, cfg.max_running_tasks, round).await?;
    if slot.started && slot.waited {
        if let Some(session) = store.blocking().bot_by_name(&t.project, &bot).await? {
            let line = format!("▶ {} starts after waiting for a slot: {} of {}'s tasks were running (at most {} at once)", t.id, slot.running, bot, slot.max);
            if let Err(e) = sink.write_line(&session, line).await {
                eprintln!("[round-slot] task {}: the start line could not be written: {e}", t.id);
            }
        }
    }
    Ok(slot)
}

// ---- sources and conditions ------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeMode {
    Once,
    Interval,
    Daily,
    At,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeSpec {
    pub mode: TimeMode,
    pub seconds: u64,
    pub hour: u32,
    pub minute: u32,
    pub at: Option<DateTime<Utc>>,
}

impl TimeSpec {
    /// The first due time strictly after `now` for a repeating spec (the creation due time
    /// for a one-shot is computed by [`create`], which knows the clock).
    pub fn next_after(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        match self.mode {
            TimeMode::Once | TimeMode::At => None,
            TimeMode::Interval => Some(now + ChronoDuration::seconds(self.seconds as i64)),
            TimeMode::Daily => Some(next_daily(now, self.hour, self.minute)),
        }
    }
}

/// Parse a time condition. Accepted shapes:
/// `{"mode":"delay","seconds":N}`, `{"mode":"once","at":"RFC3339"}`,
/// `{"mode":"interval","seconds":N}`, `{"mode":"daily","hour":3,"minute":0}` (or
/// `{"mode":"daily","time":"03:00"}`).
pub fn parse_time_condition(v: &Value) -> Result<TimeSpec, String> {
    let mode = v.get("mode").and_then(Value::as_str).unwrap_or("");
    let seconds = |v: &Value| v.get("seconds").and_then(Value::as_u64).filter(|s| *s > 0);
    match mode {
        "delay" | "once" => {
            if let Some(at) = v.get("at").and_then(Value::as_str).and_then(parse_at) {
                return Ok(TimeSpec { mode: TimeMode::At, seconds: 0, hour: 0, minute: 0, at: Some(at) });
            }
            let Some(s) = seconds(v) else { return Err("a delay needs seconds > 0".into()) };
            Ok(TimeSpec { mode: TimeMode::Once, seconds: s, hour: 0, minute: 0, at: None })
        }
        "at" => {
            let at = v.get("at").and_then(Value::as_str).and_then(parse_at).ok_or_else(|| "an at condition needs an RFC 3339 `at`".to_owned())?;
            Ok(TimeSpec { mode: TimeMode::At, seconds: 0, hour: 0, minute: 0, at: Some(at) })
        }
        "interval" | "every" => {
            let Some(s) = seconds(v) else { return Err("an interval needs seconds > 0".into()) };
            Ok(TimeSpec { mode: TimeMode::Interval, seconds: s, hour: 0, minute: 0, at: None })
        }
        "daily" => {
            let (hour, minute) = match (v.get("hour").and_then(Value::as_u64), v.get("minute").and_then(Value::as_u64)) {
                (Some(h), Some(m)) if h < 24 && m < 60 => (h as u32, m as u32),
                (Some(_), Some(_)) => return Err("a daily time needs hour < 24 and minute < 60".into()),
                _ => match v.get("time").and_then(Value::as_str).and_then(parse_hhmm) {
                    Some(hm) => hm,
                    None => return Err("a daily time needs `hour` and `minute`, or `time` as \"HH:MM\"".into()),
                },
            };
            Ok(TimeSpec { mode: TimeMode::Daily, seconds: 0, hour, minute, at: None })
        }
        other => Err(format!("time mode {other:?} is not one of delay, once, interval or daily")),
    }
}

fn parse_hhmm(s: &str) -> Option<(u32, u32)> {
    let (h, m) = s.split_once(':')?;
    let h: u32 = h.trim().parse().ok()?;
    let m: u32 = m.trim().parse().ok()?;
    (h < 24 && m < 60).then_some((h, m))
}

/// The next local occurrence of `hour:minute` strictly after `now`.
pub fn next_daily(now: DateTime<Utc>, hour: u32, minute: u32) -> DateTime<Utc> {
    let local = now.with_timezone(&Local);
    let mut day = local.date_naive();
    for _ in 0..3 {
        let naive = match day.and_hms_opt(hour, minute, 0) {
            Some(n) => n,
            None => return now + ChronoDuration::days(1),
        };
        if let Some(candidate) = Local.from_local_datetime(&naive).earliest() {
            if candidate > local {
                return candidate.with_timezone(&Utc);
            }
        }
        day = day.succ_opt().unwrap_or(day);
    }
    now + ChronoDuration::days(1)
}

pub fn parse_at(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s).ok().map(|t| t.with_timezone(&Utc))
}

pub fn fmt_at(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// The name a time subscription is woken by (`⏰ <name>`): the source's `name`, else its prompt
/// cut to a few words.
pub fn alarm_name(sub: &SubscriptionRow) -> String {
    sub.source
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| sub.prompt.lines().next().unwrap_or("alarm").chars().take(40).collect())
}

/// The human summary of a subscription's condition, for the CLI and the view.
pub fn condition_summary(source: &Value, condition: &Value) -> String {
    match source.get("kind").and_then(Value::as_str) {
        Some("time") => match parse_time_condition(condition) {
            Ok(t) => match t.mode {
                TimeMode::Once => format!("once, after {} s", t.seconds),
                TimeMode::At => format!("at {}", t.at.map(fmt_at).unwrap_or_default()),
                TimeMode::Interval => format!("every {} s", t.seconds),
                TimeMode::Daily => format!("daily at {:02}:{:02} local", t.hour, t.minute),
            },
            Err(_) => "time".into(),
        },
        Some("task") => match parse_task_condition(condition) {
            Ok(t) => format!("{}{}", t.event.label(), if t.owned_only { " (my tasks)" } else { " (any task)" }),
            Err(_) => "task event".into(),
        },
        _ => "unknown".into(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskEvent {
    Waiting,
    VerificationRed,
    Landed,
}

impl TaskEvent {
    pub fn label(self) -> &'static str {
        match self {
            TaskEvent::Waiting => "a task stops and waits",
            TaskEvent::VerificationRed => "a verification goes red",
            TaskEvent::Landed => "a landing completes",
        }
    }

    pub fn line(self, task: &str) -> String {
        match self {
            TaskEvent::Waiting => format!("📋 {task} stopped and waits"),
            TaskEvent::VerificationRed => format!("📋 {task} verification red"),
            TaskEvent::Landed => format!("📋 {task} landing completed"),
        }
    }

    fn matches(self, kind: &str, status: Option<&str>) -> bool {
        match self {
            // A task waits on an *open* approval row: `approval_required` inserts it with a
            // NULL status and `approval_decided` finishes that same row with `approved`,
            // `continued` or `rejected`. A decided row is a task that stopped waiting, so the
            // event is the absence of a decision, not the row's existence — a subscription
            // that first sees the row after the decision must not call it a wait. The open
            // approval row is also the one representation every wait kind shares (a person's
            // approval, a stopped round, rework).
            TaskEvent::Waiting => kind == "approval" && status.is_none(),
            TaskEvent::VerificationRed => kind.starts_with("verify:") && status == Some("red"),
            // A landing completes green or failed. Success is `green`, or `already-landed`
            // when the task's commit was already on the branch and nothing moved. Failure is
            // `error`, or `stale-base` when the branch moved under the task and the workflow
            // sends it back to rebase. `started` is not a completion and never wakes.
            TaskEvent::Landed => match kind {
                "land" => matches!(status, Some("green") | Some("already-landed") | Some("error") | Some("stale-base")),
                "merge" => status == Some("green"),
                _ => false,
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskSpec {
    pub event: TaskEvent,
    pub owned_only: bool,
}

/// Parse a task-event condition: `{"event":"waiting"|"verification_red"|"landed",
/// "owned_only": true|false}`. `owned_only` defaults to true: a bot watches its own tasks
/// unless the subscription says otherwise.
pub fn parse_task_condition(v: &Value) -> Result<TaskSpec, String> {
    let event = match v.get("event").and_then(Value::as_str).unwrap_or("") {
        "waiting" | "stop" | "stopped" => TaskEvent::Waiting,
        "verification_red" | "verify_red" | "red" => TaskEvent::VerificationRed,
        "landed" | "landing" | "land" => TaskEvent::Landed,
        other => return Err(format!("task event {other:?} is not one of waiting, verification_red or landed")),
    };
    let owned_only = v.get("owned_only").and_then(Value::as_bool).unwrap_or(true);
    Ok(TaskSpec { event, owned_only })
}

fn source_kind(source: &Value) -> Option<&str> {
    source.get("kind").and_then(Value::as_str)
}

// ---- creating a subscription ----------------------------------------------

/// What a caller asks to create. `created_by` is `host` for a person and the bot's name for a
/// bot; the API fills it from the caller and the session tools fill it from the session.
#[derive(Debug, Clone)]
pub struct CreateRequest {
    pub source: Value,
    pub condition: Value,
    pub prompt: String,
    pub created_by: String,
    pub expires_at: Option<String>,
    pub once: bool,
}

/// Create one subscription, applying the authority, count, lifetime and interval-floor
/// guards. The refusal is a sentence a caller can act on.
pub fn create(store: &Store, session: &SessionRow, cfg: &BotConfig, now: DateTime<Utc>, req: CreateRequest) -> Result<SubscriptionRow, String> {
    if session.ended_at.is_some() {
        return Err(format!("session {} has ended; it cannot be given a subscription", session.id));
    }
    let creator = req.created_by.trim();
    if creator.is_empty() {
        return Err("created_by is required: `host` for a person, the bot's name for a bot".into());
    }
    // A bot may create subscriptions only on its own session and never widen them to a
    // person's or another bot's session. A person (`host`) may subscribe any session.
    if creator != "host" {
        let own = session.bot_name.as_deref();
        if own != Some(creator) {
            return Err(format!(
                "bot {creator} may only create subscriptions on its own session{}",
                own.map(|n| format!(" ({n})")).unwrap_or_else(|| "; this session is not a bot".into())
            ));
        }
    }
    let prompt = req.prompt.trim().to_owned();
    if prompt.is_empty() {
        return Err("a subscription needs a prompt: the one line the round gets".into());
    }
    let kind = source_kind(&req.source).ok_or_else(|| "source needs kind = \"time\" or \"task\"".to_owned())?;
    let mut once = req.once;
    let (next_due_at, last_event_id) = match kind {
        "time" => {
            let spec = parse_time_condition(&req.condition)?;
            // A delay or a stated time is one-shot by nature, whatever the caller said.
            if matches!(spec.mode, TimeMode::Once | TimeMode::At) {
                once = true;
            }
            if creator != "host" {
                if spec.mode == TimeMode::Interval && spec.seconds < cfg.min_interval_s {
                    return Err(format!(
                        "bot {creator} may not create a subscription that fires every {} s; the project's floor is {} s",
                        spec.seconds, cfg.min_interval_s
                    ));
                }
                if spec.mode == TimeMode::Once && spec.seconds > 0 && spec.seconds < 1 {
                    return Err("a one-shot delay must be at least one second".into());
                }
            }
            let due = match spec.mode {
                TimeMode::Once => match spec.at {
                    Some(at) if at <= now => return Err("a one-shot time that is already in the past would never fire".into()),
                    Some(at) => at,
                    None => now + ChronoDuration::seconds(spec.seconds as i64),
                },
                TimeMode::At => match spec.at {
                    Some(at) if at <= now => return Err("an at time that is already in the past would never fire".into()),
                    Some(at) => at,
                    None => return Err("an at condition needs a time".into()),
                },
                TimeMode::Interval => now + ChronoDuration::seconds(spec.seconds as i64),
                TimeMode::Daily => next_daily(now, spec.hour, spec.minute),
            };
            (Some(fmt_at(due)), 0)
        }
        "task" => {
            parse_task_condition(&req.condition)?;
            // Only events after this moment fire: a subscription never wakes for history.
            (None, store.max_activity_id().map_err(|e| e.to_string())?)
        }
        other => return Err(format!("source kind {other:?} is not one of time or task")),
    };
    let active = store.active_subscription_count(&session.id).map_err(|e| e.to_string())?;
    if active >= cfg.max_subscriptions {
        return Err(format!(
            "session {} already has {} active subscription(s); the limit is {} (a project may set it in [bots] max_subscriptions)",
            session.id, active, cfg.max_subscriptions
        ));
    }
    let expires_at = match req.expires_at.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => {
            let at = parse_at(s).ok_or_else(|| format!("expires_at {s:?} is not an RFC 3339 time"))?;
            if at <= now {
                return Err("expires_at is already in the past".into());
            }
            fmt_at(at)
        }
        None => fmt_at(now + ChronoDuration::days(cfg.expiry_days.max(1))),
    };
    let mut last_err = None;
    for _ in 0..8 {
        let id = crate::ids::new_task_id();
        let row = SubscriptionRow {
            id: id.clone(),
            session_id: session.id.clone(),
            source: req.source.clone(),
            condition: req.condition.clone(),
            prompt: prompt.clone(),
            created_by: creator.to_owned(),
            created_at: fmt_at(now),
            expires_at: Some(expires_at.clone()),
            once,
            active: true,
            next_due_at: next_due_at.clone(),
            last_event_id,
            open_event_ids: Vec::new(),
            coalesced: 0,
            coalesced_text: None,
            state: "active".into(),
            last_fired_at: None,
            looked_at: None,
        };
        match store.insert_subscription(&row) {
            Ok(()) => return Ok(row),
            Err(e) => {
                last_err = Some(e.to_string());
                if !e.to_string().contains("UNIQUE") {
                    break;
                }
            }
        }
    }
    Err(format!("could not draw a free subscription id: {}", last_err.unwrap_or_default()))
}

/// A person sets a bot's one-line goal, or clears it with an empty line: `Ok(None)` when it
/// is now none. A bot can never call this, the way it can never raise its own budget: the
/// refusal is by name, because "only a person changes a goal" is the rule (261205-1EkY).
pub fn set_goal(store: &Store, session: &SessionRow, goal: &str, by: &str) -> Result<Option<String>, String> {
    if by != "host" {
        return Err(format!("bot {by} cannot change its own goal; a person does that by talking to it or through the API"));
    }
    let goal = goal.trim();
    let goal = (!goal.is_empty()).then(|| goal.to_owned());
    store.set_bot_goal(&session.id, goal.as_deref()).map_err(|e| e.to_string())?;
    Ok(goal)
}


// ---- the scheduler ---------------------------------------------------------

/// What one round of the scheduler delivers through. Production posts the round into the
/// session with the same turn machinery a person's message uses; a test records it.
#[async_trait]
pub trait RoundSink: Send + Sync {
    /// Whether a turn is already running in this session.
    async fn is_busy(&self, session_id: &str) -> bool;
    /// Start one round in the session. It returns once the round has been started, not when
    /// it ends.
    async fn deliver(&self, session: &SessionRow, text: String) -> Result<(), String>;
    async fn deliver_wake(&self, session: &SessionRow, text: String, source: Value) -> Result<(), String> {
        let _ = source;
        self.deliver(session, text).await
    }
    /// Write one line into the session (a budget or concurrency notice), visible in its
    /// transcript and not a chat turn.
    async fn write_line(&self, session: &SessionRow, text: String) -> Result<(), String>;
    async fn hand_over(&self, session: &SessionRow, message: &str) -> Result<String, String> {
        let _ = (session, message);
        Err("this sink cannot run a hand-over turn".into())
    }
    async fn open_with(&self, session: &SessionRow, opening: &str) -> Result<(), String> {
        let _ = (session, opening);
        Err("this sink cannot open a session's conversation".into())
    }
    async fn reopen(&self, store: &Store, session: &SessionRow, wake: String, source: Value, reason: crate::reopen::StaleReason, now: DateTime<Utc>) -> Result<(), String> {
        crate::reopen::run(store, self, session, Some((wake, source)), reason, now).await.map(|_| ())
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TickReport {
    pub fired: usize,
    pub late: usize,
    pub coalesced: usize,
    pub missed: usize,
    pub expired: usize,
    pub closed: usize,
    pub blocked: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attempt {
    Fired,
    Late,
    Expired,
    Busy,
}

struct Engine<'a> {
    store: &'a Store,
    sink: &'a dyn RoundSink,
    now: DateTime<Utc>,
    settings: crate::settings::Settings,
    /// Sessions a round was started in during this tick: a second subscription of the same
    /// session coalesces rather than racing the first round's claim.
    delivered: BTreeSet<String>,
}

/// The local calendar day a bot's budget is counted on.
pub fn day_of(now: DateTime<Utc>) -> String {
    let local = now.with_timezone(&Local);
    format!("{:04}-{:02}-{:02}", local.year(), local.month(), local.day())
}

impl<'a> Engine<'a> {
    async fn current(&self, sub: &mut SubscriptionRow) -> anyhow::Result<Option<SessionRow>> {
        for _ in 0..4 {
            let Some(session) = self.store.blocking().session(&sub.session_id).await? else { return Ok(None) };
            if session.ended_at.is_none() {
                return Ok(Some(session));
            }
            let fresh = self.store.blocking().subscription(&sub.id).await?;
            match fresh {
                Some(fresh) if fresh.active && fresh.session_id != sub.session_id => *sub = fresh,
                _ => return Ok(Some(session)),
            }
        }
        self.store.blocking().session(&sub.session_id).await
    }

    async fn log(&self, sub: &SubscriptionRow, outcome: &str, detail: Option<String>) {
        let row = SubscriptionLogRow { id: 0, subscription_id: Some(sub.id.clone()), session_id: sub.session_id.clone(), at: fmt_at(self.now), outcome: outcome.to_owned(), detail };
        let _ = self.store.blocking().insert_subscription_log(&row).await;
    }

    fn expired(&self, sub: &SubscriptionRow) -> bool {
        sub.expires_at.as_deref().and_then(parse_at).is_some_and(|at| at <= self.now)
    }

    async fn close(&self, sub: &mut SubscriptionRow, state: &str, outcome: &str) {
        sub.active = false;
        sub.state = state.to_owned();
        let _ = self.store.blocking().update_subscription(sub).await;
        self.release(sub).await;
        self.log(sub, outcome, None).await;
    }

    // ---- a wake-up a guard holds back ------------------------------------------
    //
    // A spent day and the bot's running-task limit do not pass a due wake-up by: the row
    // keeps its past due time and the next tick tries it again. That makes its lateness grow
    // past `MISSED_GRACE_S`, which is the restart rule's mark for "the control plane was not
    // there". These two guards therefore leave a marker in the store saying the wake-up is
    // *owed*, so no later tick (and no restart) mistakes the wait for a missed occurrence.
    // The marker is what differs between "nobody was looking" and "it was held back".

    fn hold_key(sub: &SubscriptionRow) -> String {
        format!("held:{}", sub.id)
    }

    /// Why a guard holds this subscription's due wake-up, if it does: `budget` or
    /// `concurrency`. `None` means the wake-up is not held, so a long lateness is a miss.
    async fn held(&self, sub: &SubscriptionRow) -> Option<String> {
        self.store.blocking().scheduler_meta(&Self::hold_key(sub)).await.ok().flatten()
    }

    /// The wake-up is no longer waiting (it ran, it was closed, or nobody is looking any
    /// more): the next long lateness is a genuine miss.
    async fn release(&self, sub: &SubscriptionRow) {
        let _ = self.store.blocking().set_scheduler_meta(&Self::hold_key(sub), None).await;
    }

    fn coalesce(&self, sub: &mut SubscriptionRow, lines: &str, count: i64) {
        sub.coalesced = if sub.once { 1 } else { count.max(sub.coalesced) };
        if !lines.trim().is_empty() {
            let mut text = sub.coalesced_text.clone().unwrap_or_default();
            for line in lines.lines().filter(|l| !l.trim().is_empty()) {
                if !text.lines().any(|existing| existing == line) {
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    text.push_str(line);
                }
            }
            sub.coalesced_text = Some(text);
        }
    }

    async fn attempt(&mut self, sub: &mut SubscriptionRow, session: &SessionRow, lines: &str, count: i64, late: Option<String>) -> anyhow::Result<Attempt> {
        if self.expired(sub) {
            self.close(sub, "expired", "expired").await;
            return Ok(Attempt::Expired);
        }
        let busy = self.delivered.contains(&session.id) || self.sink.is_busy(&session.id).await;
        if busy {
            return Ok(Attempt::Busy);
        }
        let source_lines = if lines.trim().is_empty() { source_lines(sub) } else { lines.to_owned() };
        let mut text = source_lines.clone();
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&sub.prompt);
        if let Some(note) = late.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            text.push('\n');
            text.push_str(note);
        }
        if count > 1 {
            text.push_str(&format!("\n(this subscription fired {count} times while the session was busy; this is one round)"));
        }
        let is_late = late.is_some();
        let source = wake_source(sub, count);
        let delivered = match crate::reopen::at_wake(self.store, session, &self.settings).await {
            Some(reason) => self.sink.reopen(self.store, session, text, source, reason, self.now).await,
            None => self.sink.deliver_wake(session, text, source).await,
        };
        match delivered {
            Ok(()) => {
                self.delivered.insert(session.id.clone());
                // The round ran: this wake-up is no longer owed from an earlier due time, so
                // the next long lateness is a genuine miss. The marker is cleared here and
                // not before the delivery starts, because a delivery that never starts a
                // round must keep it (a held wake-up stays held, and its round still says
                // which guard held it).
                self.release(sub).await;
                self.log(sub, if is_late { "late" } else { "fired" }, Some(format!("{count} fire(s)"))).await;
                sub.last_fired_at = Some(fmt_at(self.now));
                sub.coalesced = 0;
                sub.coalesced_text = None;
                if sub.once {
                    self.store.blocking().delete_subscription(&sub.id).await?;
                } else {
                    sub.next_due_at = next_due(sub, self.now).map(fmt_at);
                    self.store.blocking().update_subscription(sub).await?;
                }
                Ok(if is_late { Attempt::Late } else { Attempt::Fired })
            }
            Err(e) => {
                // No round started. `attempt` counts no fire here: its caller owns the count,
                // because only the caller knows whether this fire is new (a scheduled
                // occurrence that came due, the events it matched) or one already waiting
                // (the restart's owed round). Writing the count here as well counted one
                // fire twice: the caller adds its occurrence on top of it.
                self.log(sub, "coalesced", Some(format!("delivery failed: {e}"))).await;
                self.store.blocking().update_subscription(sub).await?;
                Ok(Attempt::Busy)
            }
        }
    }

    async fn rewind(&self, sub: &mut SubscriptionRow) -> anyhow::Result<bool> {
        let (oldest, newest) = self.store.blocking().activity_id_range().await?;
        if sub.last_event_id <= newest {
            return Ok(false);
        }
        self.log(
            sub,
            "rewound",
            Some(format!("last event {} is no longer in the store, which keeps {}..{}; the next look starts again from the oldest event there is", sub.last_event_id, oldest, newest)),
        ).await;
        sub.last_event_id = oldest.saturating_sub(1);
        Ok(true)
    }

    async fn task_source(&mut self, sub: &mut SubscriptionRow, session: &SessionRow, spec: TaskSpec, downtime: bool, report: &mut TickReport) -> anyhow::Result<()> {
        let owned = spec.owned_only.then(|| session.bot_name.clone()).flatten();
        let rewound = self.rewind(sub).await?;
        let first_look = sub.looked_at.is_none();
        if first_look {
            sub.looked_at = Some(fmt_at(self.now));
        }
        let catches_up = rewound && spec.event == TaskEvent::Waiting && session.bot_name.is_some();
        let caught_up = match (spec.event, session.bot_name.as_deref()) {
            (TaskEvent::Waiting, Some(bot)) if catches_up => waiting_lines(self.store, &session.project, bot, None).await?,
            (TaskEvent::Waiting, Some(bot)) if first_look => waiting_lines(self.store, &session.project, bot, Some(sub.last_event_id)).await?,
            _ => Vec::new(),
        };
        let announced: BTreeSet<String> = caught_up.iter().map(|(task, _)| task.clone()).collect();
        let gathered = gather_events(self.store, sub, &session.project, owned.as_deref(), spec).await?;
        sub.last_event_id = gathered.watermark;
        sub.open_event_ids = gathered.still_open;
        let mut lines: Vec<String> = Vec::new();
        let mut missed = 0usize;
        for (task, event) in &gathered.matched {
            if downtime || rewound {
                if announced.contains(task) {
                    continue;
                }
                missed += 1;
                continue;
            }
            lines.push(event.line(task));
        }
        let fires = lines.len() as i64;
        if missed > 0 {
            let detail = if downtime {
                format!("{missed} task event(s) happened while the control plane was down")
            } else {
                format!("{missed} task event(s) re-read from the oldest event after the watermark was stale; history is not fired")
            };
            self.log(sub, "missed", Some(detail)).await;
            report.missed += 1;
        }
        let mut named_already: BTreeSet<String> = BTreeSet::new();
        if !caught_up.is_empty() && sub.coalesced > 0 {
            let mut owed = sub.coalesced_text.clone().unwrap_or_default();
            for (task, line) in &caught_up {
                if replace_line(&mut owed, &TaskEvent::Waiting.line(task), line) {
                    named_already.insert(task.clone());
                }
            }
            sub.coalesced_text = Some(owed);
        }
        if !caught_up.is_empty() {
            let bot = session.bot_name.as_deref().unwrap_or("the bot");
            lines.extend(caught_up.iter().filter(|(task, _)| !named_already.contains(task)).map(|(_, line)| line.clone()));
            lines.push(if catches_up {
                format!("(caught up: {} of {bot}'s tasks were waiting while this subscription's memory was stale; they are not new events)", caught_up.len())
            } else {
                format!("(first look: {} of {bot}'s tasks were already waiting when this subscription was made; they are not new events)", caught_up.len())
            });
        }
        if !lines.is_empty() {
            let text = lines.join("\n");
            let add = fires + i64::from(named_already.len() < caught_up.len());
            if sub.coalesced > 0 {
                let total = sub.coalesced + add;
                self.coalesce(sub, &text, total);
            } else {
                sub.coalesced = add;
                sub.coalesced_text = Some(text);
            }
        }
        self.store.blocking().update_subscription(sub).await?;
        if sub.coalesced > 0 {
            let lines = sub.coalesced_text.clone().unwrap_or_default();
            let count = sub.coalesced;
            let late = (downtime || rewound).then(|| TASK_COALESCED_NOTE.to_owned());
            let attempt = self.attempt(sub, session, &lines, count, late).await?;
            if attempt == Attempt::Busy {
                self.log(sub, "coalesced", Some(format!("{count} task event(s) while the session was busy"))).await;
                self.store.blocking().update_subscription(sub).await?;
            }
            record_attempt(report, attempt);
        }
        Ok(())
    }
}

/// The next due time of a time subscription after `now` (none for a one-shot that has fired).
fn next_due(sub: &SubscriptionRow, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let spec = parse_time_condition(&sub.condition).ok()?;
    match spec.mode {
        TimeMode::Once | TimeMode::At => None,
        TimeMode::Interval => Some(now + ChronoDuration::seconds(spec.seconds.max(1) as i64)),
        TimeMode::Daily => Some(next_daily(now, spec.hour, spec.minute)),
    }
}

/// The source line a time subscription's round opens with.
fn source_lines(sub: &SubscriptionRow) -> String {
    format!("⏰ {}", alarm_name(sub))
}

pub fn fired_condition(sub: &SubscriptionRow) -> String {
    match source_kind(&sub.source) {
        Some("time") => {
            let raw = sub.condition.get("mode").and_then(Value::as_str).unwrap_or("");
            match parse_time_condition(&sub.condition) {
                Ok(t) => match t.mode {
                    TimeMode::Once if raw == "delay" => "delay".to_owned(),
                    TimeMode::Once => "once".to_owned(),
                    TimeMode::At => "at".to_owned(),
                    TimeMode::Interval => "interval".to_owned(),
                    TimeMode::Daily => "daily".to_owned(),
                },
                Err(_) => "time".to_owned(),
            }
        }
        Some("task") => match parse_task_condition(&sub.condition) {
            Ok(t) => match t.event {
                TaskEvent::Waiting => "waiting".to_owned(),
                TaskEvent::VerificationRed => "verification_red".to_owned(),
                TaskEvent::Landed => "landed".to_owned(),
            },
            Err(_) => "task".to_owned(),
        },
        Some(other) => other.to_owned(),
        None => "unknown".to_owned(),
    }
}

pub fn wake_source(sub: &SubscriptionRow, count: i64) -> Value {
    json!({
        "kind": source_kind(&sub.source).unwrap_or("unknown"),
        "subscription": sub.id,
        "condition": fired_condition(sub),
        "coalesced": count.max(1),
    })
}

/// The round's note when a due time went by while the control plane was not running.
const MISSED_PLANE_NOTE: &str = "(this alarm fired late: the control plane missed its due time)";

/// The round's note when the wake-up was owed because its fires arrived while the session was
/// busy and a restart found it still waiting. It is not downtime: the control plane was there
/// and coalesced the fires. The round itself says how many fires it stands for.
const COALESCED_NOTE: &str = "(this alarm fired late: its fires arrived while the session was busy, so this round stood for them)";
const TASK_COALESCED_NOTE: &str = "(this wake-up is late: its events arrived before this round could start, so this round stands for them)";
const HELD_BY_THE_RETIRED_DAILY_BUDGET: &str = "budget";

/// The round's note when the wake-up itself was on time but a guard (a spent day, or the
/// bot's running-task limit) held it back: not the same thing as downtime, and the round says
/// which it was, when the wake-up was due and how long the guard kept it waiting.
fn held_note(why: &str, due: DateTime<Utc>, lateness: ChronoDuration) -> String {
    let guard = match why {
        HELD_BY_THE_RETIRED_DAILY_BUDGET => "the bot's day had no budget left",
        other => other,
    };
    format!(
        "(this alarm fired late: {guard} when it was due at {}, so this wake-up waited {})",
        fmt_at(due),
        waited_for(lateness)
    )
}

/// How long a guard kept a wake-up waiting, in the round's words: seconds, then minutes, then
/// hours — the tick that releases a hold is the one that says so, and a hold can be as short as
/// one tick or as long as a raised budget takes.
fn waited_for(lateness: ChronoDuration) -> String {
    let secs = lateness.num_seconds().max(0);
    match secs {
        0..=59 => format!("{secs} s"),
        60..=3599 => format!("{} min", secs / 60),
        3600..=86_399 => format!("{} h", secs / 3600),
        _ => format!("{} days", secs / 86_400),
    }
}

/// What a missed occurrence leaves behind. A repeating subscription takes its next future
/// occurrence and stays active. A one-shot has no next occurrence: it is recorded as missed
/// and closed, rather than left active with no due time for a later tick to re-materialize
/// and fire.
fn after_missed(sub: &mut SubscriptionRow, spec: Option<&TimeSpec>, now: DateTime<Utc>) {
    match spec.and_then(|s| s.next_after(now)) {
        Some(next) => sub.next_due_at = Some(fmt_at(next)),
        None => {
            sub.active = false;
            sub.state = "missed".into();
            sub.next_due_at = None;
        }
    }
}

/// The round's sentence for the other obligation a late round can carry: an occurrence that is
/// due now and still inside the grace. That occurrence is not a second round (the session takes
/// one at a time) and not a miss (nobody dropped it), so it fires late as *this* round — and the
/// round names it. The count stays the design's ("it rang three times while busy, mark three
/// times": the fires that coalesced), so without this sentence the occurrence would be counted
/// nowhere and named nowhere, which is how it used to disappear.
fn occurrence_note(due: DateTime<Utc>, lateness: ChronoDuration) -> String {
    let secs = lateness.num_seconds().max(0);
    let late = if secs >= 120 { format!("{} min late", secs / 60) } else { format!("{secs} s late") };
    format!("(the occurrence due at {} is {late}: this round is its own late firing)", fmt_at(due))
}

fn record_attempt(report: &mut TickReport, attempt: Attempt) {
    match attempt {
        Attempt::Fired => report.fired += 1,
        Attempt::Late => report.late += 1,
        Attempt::Expired => report.expired += 1,
        Attempt::Busy => report.coalesced += 1,
    }
}

/// What a restart finds. A time subscription due within the grace fires once, late; an older
/// one is recorded as missed, not fired, and a repeating one takes its next future
/// occurrence. A one-shot whose only occurrence went by is closed as missed — an active
/// one-shot with no due time would otherwise be re-materialized and fired by a later tick.
/// A wake-up a guard was holding back when the control plane stopped is still owed: it fires
/// once, late, however old, because it was never dropped. A round that had already coalesced
/// while the session was busy is owed the same way: it is delivered late and is not recorded
/// as missed. An occurrence of a repeating subscription that came due while the plane was down
/// is missed even when the row also owes such a round — the two are separate obligations and
/// both are accounted for, so no wake-up disappears. An occurrence less than the grace late
/// is neither missed nor swallowed by the owed round: it fires late as that same round, which
/// names it. A task event that happened while
/// the control plane was down is recorded as missed, not fired. Ended sessions close their
/// subscriptions and expired ones expire. Run this once at serve start, before the tick loop.
pub async fn recover(store: &Store, now: DateTime<Utc>, configs: &BTreeMap<String, BotConfig>, sink: &dyn RoundSink) -> anyhow::Result<TickReport> {
    let mut report = TickReport::default();
    let _ = configs;
    let settings = crate::settings::Settings::load_async(store).await;
    let mut engine = Engine { store, sink, now, settings, delivered: BTreeSet::new() };
    for mut sub in store.blocking().active_subscriptions().await? {
        let Some(session) = engine.current(&mut sub).await? else { continue };
        if session.ended_at.is_some() {
            engine.close(&mut sub, "closed", "closed").await;
            report.closed += 1;
            continue;
        }
        if engine.expired(&sub) {
            engine.close(&mut sub, "expired", "expired").await;
            report.expired += 1;
            continue;
        }
        match source_kind(&sub.source) {
            Some("time") => {
                let due = sub.next_due_at.as_deref().and_then(parse_at);
                let Some(due) = due else { continue };
                // A coalesced round is owed whether or not the subscription's next
                // occurrence has arrived: the wait was the session being busy, not the
                // clock. Only a row with nothing owed waits for `due`.
                let occurrence_due = due <= now;
                if !occurrence_due && sub.coalesced == 0 {
                    continue;
                }
                let lateness = now - due;
                let held_guard = engine.held(&sub).await;
                // Two obligations can meet on one row here and neither may swallow the other.
                //
                // The first is the occurrence at `due`: it came due while the control plane
                // was not running, so — older than the grace, and held by no guard — it is
                // recorded as missed and the schedule moves to its next future occurrence. A
                // wake-up a guard was holding back is not missed: it fires late even past the
                // grace, because nobody dropped it.
                //
                // The second is a round that had already coalesced before the stop: its fires
                // arrived while the session was busy and its due time moved on to the next
                // occurrence, so the restart delivers that one round late, and does not
                // record it as missed.
                //
                // A row can owe both at once — fires at 03:00 and 04:00 coalesced while the
                // session was busy leave `coalesced = 2` with the schedule at 05:00, and the
                // control plane then stays down through 05:00 — and the 05:00 occurrence is
                // missed *as well as* the owed round being delivered. Guarding the miss on
                // `coalesced == 0` dropped that occurrence without a trace, a whole wake-up
                // for a daily watch. A one-shot is the exception: it has a single occurrence
                // and `coalesced` holds that very fire, so nothing is left for a miss to
                // bury and the owed round is delivered late.
                //
                // A restart before the grace has run out instead delivers one late round for
                // both: the coalesced fires ride in it, and the occurrence that is due now
                // fires as *this* round — not as a second round (the session takes one at a
                // time) and not as a miss (nobody dropped it). The round names it
                // (`occurrence_note`), so the restart at 05:05 in the example above runs one
                // round that says its fires and that the 05:00 occurrence is its own late
                // firing, moves the schedule on, and records no miss. The count stays the
                // design's "rang three times while busy, marked three times": the fires that
                // coalesced.
                let missed_occurrence =
                    occurrence_due && lateness.num_seconds() > MISSED_GRACE_S && held_guard.is_none() && !(sub.coalesced > 0 && sub.once);
                if missed_occurrence {
                    engine.log(&sub, "missed", Some(format!("due {}; more than {} s late at start", fmt_at(due), MISSED_GRACE_S))).await;
                    let spec = parse_time_condition(&sub.condition).ok();
                    after_missed(&mut sub, spec.as_ref(), now);
                    engine.release(&sub).await;
                    report.missed += 1;
                    // Nothing is owed on top of the miss, or the miss closed the row (a
                    // one-shot has no occurrence left): the miss is the whole story.
                    if sub.coalesced == 0 || !sub.active {
                        store.blocking().update_subscription(&sub).await?;
                        continue;
                    }
                }
                // What the round stands for: the fires that coalesced before the stop, or this
                // occurrence if none did.
                let count = sub.coalesced.max(1);
                let mut note = match &held_guard {
                    Some(why) => held_note(why, due, lateness),
                    None if sub.coalesced > 0 => COALESCED_NOTE.to_owned(),
                    None => MISSED_PLANE_NOTE.to_owned(),
                };
                // A due occurrence the grace still covers meets the owed round instead of a
                // round of its own: it is this round's late firing, and the round says so.
                if occurrence_due && !missed_occurrence && sub.coalesced > 0 && !sub.once {
                    note.push('\n');
                    note.push_str(&occurrence_note(due, lateness));
                }
                let attempt = engine.attempt(&mut sub, &session, "", count, Some(note)).await?;
                // A wake-up a guard was holding is owed to that guard, not to the busy
                // session: the restart leaves the marker, the due time and the count as
                // they are, so the round that finally runs still says which guard held
                // it. Any other busy fire joins the fires already waiting, exactly as in
                // `tick`: a due occurrence inside the grace that could not start a round is
                // one more fire (nothing else will account for it), a retry of the owed round
                // adds none, and a one-shot's single fire stays one however many restarts
                // retry it.
                if attempt == Attempt::Busy && held_guard.is_none() {
                    if sub.once {
                        sub.coalesced = 1;
                    } else if occurrence_due && !missed_occurrence {
                        sub.coalesced += 1;
                    }
                    engine.release(&sub).await;
                    // Only a newly due occurrence moves the schedule on. A retry of a
                    // coalesced round keeps its next due time, so the tick (or restart)
                    // that finds the session free delivers it without waiting for that
                    // time to come round again. A missed occurrence has already moved it.
                    if !missed_occurrence && !sub.once && occurrence_due {
                        if let Ok(spec) = parse_time_condition(&sub.condition) {
                            sub.next_due_at = spec.next_after(now).map(fmt_at);
                        }
                    }
                    store.blocking().update_subscription(&sub).await?;
                }
                record_attempt(&mut report, attempt);
            }
            Some("task") => {
                if let Ok(spec) = parse_task_condition(&sub.condition) {
                    engine.task_source(&mut sub, &session, spec, true, &mut report).await?;
                }
            }
            _ => {}
        }
    }
    Ok(report)
}

/// One clock tick: deliver every due subscription, coalescing what cannot run now. The clock
/// is the caller's, so tests need no sleeping.
pub async fn tick(store: &Store, now: DateTime<Utc>, configs: &BTreeMap<String, BotConfig>, sink: &dyn RoundSink) -> anyhow::Result<TickReport> {
    let mut report = TickReport::default();
    let _ = configs;
    let settings = crate::settings::Settings::load_async(store).await;
    let mut engine = Engine { store, sink, now, settings, delivered: BTreeSet::new() };
    for mut sub in store.blocking().active_subscriptions().await? {
        let Some(session) = engine.current(&mut sub).await? else { continue };
        if session.ended_at.is_some() {
            engine.close(&mut sub, "closed", "closed").await;
            report.closed += 1;
            continue;
        }
        if engine.expired(&sub) {
            engine.close(&mut sub, "expired", "expired").await;
            report.expired += 1;
            continue;
        }
        match source_kind(&sub.source) {
            Some("time") => {
                let Ok(spec) = parse_time_condition(&sub.condition) else { continue };
                let due = match sub.next_due_at.as_deref().and_then(parse_at) {
                    Some(d) => d,
                    None => {
                        // An active time subscription with no due time is never fired by
                        // re-materializing "now": that would be a round nobody scheduled.
                        match spec.next_after(now) {
                            // A repeating row whose next time was never written: schedule it.
                            Some(next) => {
                                sub.next_due_at = Some(fmt_at(next));
                                store.blocking().update_subscription(&sub).await?;
                            }
                            // A one-shot has no occurrence left. It is recorded as missed and
                            // closed: its one fire went by and nothing will bring it back.
                            None => {
                                engine.log(&sub, "missed", Some("no due time left for a one-shot; it is not fired".into())).await;
                                after_missed(&mut sub, Some(&spec), now);
                                engine.release(&sub).await;
                                store.blocking().update_subscription(&sub).await?;
                                report.missed += 1;
                            }
                        }
                        continue;
                    }
                };
                // A coalesced round is owed even when the next occurrence is still ahead:
                // the session was busy, not the clock. Only a row with nothing owed waits.
                let occurrence_due = due <= now;
                if !occurrence_due && sub.coalesced == 0 {
                    continue;
                }
                let lateness = now - due;
                // A wake-up a guard (a spent day, the running-task limit) is holding back is
                // owed, not missed: its due time stays in the past and the next tick retries
                // it, however long the wait. Only a lateness nobody is waiting on is a miss.
                let held = engine.held(&sub).await;
                // The same two obligations as in `recover`, kept apart: the occurrence at `due`
                // — missed when no tick ran for longer than the grace and no guard is holding
                // it — and a round that already coalesced while the session was busy, which is
                // still delivered late. A one-shot's single fire *is* the occurrence standing
                // in `coalesced`; a repeating row's fires have moved the due time on, so what
                // is due now is a later occurrence that nobody fired.
                let missed_occurrence = lateness.num_seconds() > MISSED_GRACE_S && held.is_none() && !(sub.coalesced > 0 && sub.once);
                if missed_occurrence {
                    engine.log(&sub, "missed", Some(format!("due {}; more than {} s late", fmt_at(due), MISSED_GRACE_S))).await;
                    after_missed(&mut sub, Some(&spec), now);
                    engine.release(&sub).await;
                    report.missed += 1;
                    if sub.coalesced == 0 || !sub.active {
                        store.blocking().update_subscription(&sub).await?;
                        continue;
                    }
                }
                // What the round stands for: the fires that coalesced while the session was
                // busy, or this occurrence if none did. An occurrence that is due now and still
                // inside the grace is this round's own late firing, and the round names it below
                // instead of counting it as one more busy fire.
                let count = sub.coalesced.max(1);
                // A guard's hold is named whatever the lateness: a wake-up the budget or the
                // running-task limit held back and that clears by the next tick waited for that
                // guard, and the round says which one and for how long (261204-MSQo). Downtime
                // and a coalesced round are named only once the lateness passes the tick
                // granularity, where they are the explanation rather than the ordinary clock.
                let mut late = match held.as_deref() {
                    Some(why) => Some(held_note(why, due, lateness)),
                    None if lateness.num_seconds() > LATE_AFTER_S && sub.coalesced > 0 => Some(COALESCED_NOTE.to_owned()),
                    None if lateness.num_seconds() > LATE_AFTER_S => Some(MISSED_PLANE_NOTE.to_owned()),
                    None => None,
                };
                // A due occurrence the grace still covers meets the owed round instead of a
                // round of its own: it fires as this round, and the round says so.
                if let (Some(note), true) = (late.as_mut(), occurrence_due && !missed_occurrence && sub.coalesced > 0 && !sub.once) {
                    note.push('\n');
                    note.push_str(&occurrence_note(due, lateness));
                }
                let pending = sub.coalesced;
                let attempt = engine.attempt(&mut sub, &session, "", count, late).await?;
                // A wake-up a guard is holding is owed to that guard, not to the busy session.
                // The session being busy as well must not release the marker, count a fire of
                // its own, or move the due time on: the round that finally runs still says
                // which guard held it and when it was due. Any other busy fire coalesces and
                // moves on to the next occurrence.
                if attempt == Attempt::Busy && held.is_none() {
                    // This scheduled occurrence did not start a round: the session was already
                    // busy, or the round's claim lost the race to a person's message. It joins
                    // the fires already waiting as exactly one more (`pending + 1`), never as
                    // an addition to whatever `attempt` may have left in the row: one fire is
                    // counted once however it failed to run. A one-shot's single fire stays
                    // one, however many ticks retry it. A retry of a round that was already
                    // owed (its occurrence is not due again) adds no fire and does not move
                    // the schedule: the round must run as soon as the session is free. An
                    // occurrence already recorded as missed adds no fire either.
                    if sub.once {
                        sub.coalesced = 1;
                    } else if occurrence_due && !missed_occurrence {
                        sub.coalesced = pending + 1;
                    }
                    engine.release(&sub).await;
                    if !missed_occurrence && !sub.once && occurrence_due {
                        sub.next_due_at = spec.next_after(now).map(fmt_at);
                    }
                    store.blocking().update_subscription(&sub).await?;
                }
                record_attempt(&mut report, attempt);
            }
            Some("task") => {
                let Ok(spec) = parse_task_condition(&sub.condition) else { continue };
                engine.task_source(&mut sub, &session, spec, false, &mut report).await?;
            }
            _ => {}
        }
    }
    Ok(report)
}

/// The first matching event of each `(task, event)` pair, in activity order. A red
/// verification is one wake per task however many red rows it wrote.
fn matched_events(events: &[TaskEventRow], spec: TaskSpec) -> Vec<(String, TaskEvent)> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for e in events {
        if spec.event.matches(&e.kind, e.status.as_deref()) && seen.insert(e.task_id.clone()) {
            out.push((e.task_id.clone(), spec.event));
        }
    }
    out
}

/// Whether a row of `kind` that has not finished yet can still become `event`. A verification
/// that is still running can turn red and a running landing can complete, so a subscription
/// keeps those ids and looks at them again; a wait *is* the open approval row, so it is never
/// held over (`start_activity` inserts the row, `finish_activity` finishes it in place).
fn can_complete(event: TaskEvent, kind: &str) -> bool {
    match event {
        TaskEvent::Waiting => false,
        TaskEvent::VerificationRed => kind.starts_with("verify:"),
        TaskEvent::Landed => matches!(kind, "land" | "merge"),
    }
}

/// At most this many unfinished rows one subscription carries between ticks. A row that never
/// finishes (a process killed mid-step leaves its row open) can never become an event; the cap
/// only bounds how much state such a row leaves behind.
const MAX_OPEN_EVENTS: usize = 256;

/// What a subscription's task-event source found: the events it has not consumed, the rows it
/// must look at again, and the watermark to write back.
struct Gathered {
    matched: Vec<(String, TaskEvent)>,
    still_open: Vec<i64>,
    watermark: i64,
}

/// The events this subscription has not consumed yet, from the store.
///
/// `activity` rows are inserted when a step *starts* and finished in place, so a completion is
/// a change to a row that already exists and not a new row at all: an id-only watermark steps
/// over a verification that is still running on the tick that reads it and never sees it turn
/// red. So a row that is still running and can still become this subscription's event is kept
/// in `open_event_ids` and read again on every tick instead of being stepped over.
async fn gather_events(store: &Store, sub: &SubscriptionRow, project: &str, bot: Option<&str>, spec: TaskSpec) -> anyhow::Result<Gathered> {
    let mut rows = store.blocking().task_events_after(project, sub.last_event_id, bot).await?;
    let watermark = rows.iter().map(|e| e.id).max().unwrap_or(0).max(sub.last_event_id);
    rows.extend(store.blocking().task_events_by_ids(&sub.open_event_ids, project, bot).await?);
    let matched = matched_events(&rows, spec);
    let mut still_open: Vec<i64> = rows.iter().filter(|e| e.status.is_none() && can_complete(spec.event, &e.kind)).map(|e| e.id).collect();
    still_open.sort_unstable();
    still_open.dedup();
    if still_open.len() > MAX_OPEN_EVENTS {
        still_open.drain(..still_open.len() - MAX_OPEN_EVENTS);
    }
    Ok(Gathered { matched, still_open, watermark })
}

fn replace_line(text: &mut String, from: &str, to: &str) -> bool {
    let mut replaced = false;
    let lines: Vec<String> = text
        .lines()
        .map(|line| {
            if !replaced && line == from {
                replaced = true;
                to.to_owned()
            } else {
                line.to_owned()
            }
        })
        .collect();
    if replaced {
        *text = lines.join("\n");
    }
    replaced
}

async fn waiting_lines(store: &Store, project: &str, bot: &str, before: Option<i64>) -> anyhow::Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    let waits: Vec<_> = store.blocking().open_waits_of(project, bot).await?.into_iter().filter(|w| before.is_none_or(|b| w.id <= b)).collect();
    let ids: Vec<String> = waits.iter().map(|w| w.task_id.clone()).collect();
    let mut acts_by_task = store.blocking().activities_of_tasks(&ids).await?;
    for wait in waits {
        let acts = acts_by_task.remove(&wait.task_id).unwrap_or_default();
        if let Some((_, state)) = waited(&acts) {
            out.push((wait.task_id.clone(), format!("{}: {state}", TaskEvent::Waiting.line(&wait.task_id))));
        }
    }
    Ok(out)
}

pub fn waited(acts: &[ActivityRow]) -> Option<(crate::types::WaitKind, &'static str)> {
    use crate::types::WaitKind;
    let first = crate::api::waiting_for(acts, None)?;
    let stretch = acts.iter().rposition(|a| a.kind == "approval").map(|at| acts[..at].iter().rposition(|a| a.kind == "approval").map_or(0, |p| p + 1)..at);
    let conflict = stretch.is_some_and(|r| acts[r].iter().any(|a| a.kind == "rebase" && a.status.as_deref() == Some("conflict")));
    Some(if conflict {
        (WaitKind::Rebase, "its landing hit a rebase conflict; continue starts the resolution round")
    } else if crate::api::red_after_landing(acts) {
        (WaitKind::Rework, "a verification is still red after the landing; continue runs one more round from the worktree as it is kept")
    } else {
        match first {
            WaitKind::Round => (WaitKind::Round, "its round stopped; continue runs the next round"),
            WaitKind::Rework => (WaitKind::Rework, "at the rework limit; continue runs one more rework round"),
            WaitKind::Rebase => (WaitKind::Rebase, "its landing hit a rebase conflict; continue starts the resolution round"),
            WaitKind::Approval => (WaitKind::Approval, "awaiting ruling; approve lands it"),
        }
    })
}

// ---- views ----------------------------------------------------------------

/// A subscription as the API returns it: the declared row plus its derived condition and
/// whether it is still active.
pub fn view(sub: &SubscriptionRow) -> Value {
    json!({
        "id": sub.id,
        "session": sub.session_id,
        "source": sub.source,
        "condition": sub.condition,
        "condition_summary": condition_summary(&sub.source, &sub.condition),
        "prompt": sub.prompt,
        "created_by": sub.created_by,
        "created_at": sub.created_at,
        "expires_at": sub.expires_at,
        "once": sub.once,
        "active": sub.active,
        "state": sub.state,
        "next_due_at": sub.next_due_at,
        "coalesced": sub.coalesced,
        "last_fired_at": sub.last_fired_at,
        "looked_at": sub.looked_at,
    })
}

// ---------------------------------------------------------------------------
// Tests: the store's subscription rows and the scheduler's guards, with a fake clock and a
// recording sink. No sleeping: every tick is handed the time it should see.
// ---------------------------------------------------------------------------
mod defaults;
pub use defaults::{DEFAULT_LANDED_PROMPT, DEFAULT_VERIFICATION_RED_PROMPT, backfill_default_task_subscriptions, ensure_default_task_subscriptions};

#[cfg(test)]
mod tests;
